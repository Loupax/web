//! `web.page` (SCRIPTING.md "Page targets and actions"): scriptable primitives for querying
//! visible page targets (`queryTargets`), opening the engine's context menu (`contextMenu`),
//! clicking a viewport point (`click`), and native selection/copy operations (`selectAll`,
//! `copy`, `clearSelection`).
//!
//! Re-entrancy follows `bufsearch.rs` / `script.rs`: JS calls push `PageAction` items into an
//! outbox without borrowing `Keys`; after the call returns, `Keys::page_api_flush` turns them into
//! host protocol commands and timeouts. Replies (`Event::Targets`, Wayland clipboard writes, or
//! timeouts) settle pending promises in a budgeted JS call.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};

use rquickjs::function::Opt;
use rquickjs::{Array, Ctx, Exception, Function, Object, Persistent, Promise, Value};

use crate::config::{COPY_TIMEOUT_MS, TARGETS_TIMEOUT_MS};
use crate::keys::{Effect, Keys};
use crate::protocol::{Command, PageTarget, Viewport};

static NEXT_PAGE_REQ: AtomicU64 = AtomicU64::new(1);

/// Actions queued by `web.page.*` during a JS call, drained in `Keys::page_api_flush`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PageAction {
    QueryTargets { req: u64, selector: String, min_size: Option<u32> },
    ContextMenu { point: Option<(i32, i32)>, filter: String },
    Click { x: i32, y: i32, middle: bool },
    SelectAll,
    Copy { req: u64 },
    ClearSelection,
}

/// Per-runtime state for `web.page.*` (owned by `Scripts`; cleared on `Drop` / `:source`).
#[derive(Default)]
pub struct PageApi {
    pending: HashMap<u64, Persistent<Function<'static>>>,
    pending_copy: HashMap<u64, Persistent<Function<'static>>>,
    /// Currently active native copy request `(req, tab)` awaiting a clipboard write on the seat.
    active_copy: Option<(u64, u64)>,
    outbox: Vec<PageAction>,
}

impl PageApi {
    pub fn clear(&mut self) {
        self.pending.clear();
        self.pending_copy.clear();
        self.active_copy = None;
        self.outbox.clear();
    }

    pub fn take_outbox(&mut self) -> Vec<PageAction> {
        std::mem::take(&mut self.outbox)
    }

    pub fn take_pending(&mut self, req: u64) -> Option<Persistent<Function<'static>>> {
        self.pending.remove(&req)
    }

    pub fn has_pending(&self, req: u64) -> bool {
        self.pending.contains_key(&req)
    }

    pub fn take_pending_copy(&mut self, req: u64) -> Option<Persistent<Function<'static>>> {
        self.pending_copy.remove(&req)
    }
}

pub type SharedPageApi = Rc<RefCell<PageApi>>;

// ---------- script side ----------

fn type_error(ctx: &Ctx<'_>, msg: &str) -> rquickjs::Error {
    Exception::throw_type(ctx, msg)
}

fn plain_opts<'js>(ctx: &Ctx<'js>, v: Option<Value<'js>>, what: &str) -> rquickjs::Result<Option<Object<'js>>> {
    match v {
        None => Ok(None),
        Some(v) if v.is_undefined() => Ok(None),
        Some(v) if v.is_object() && !v.is_array() && !v.is_function() => Ok(v.as_object().cloned()),
        Some(v) => Err(type_error(
            ctx,
            &format!("{what}: options must be an object, not {}", v.type_name()),
        )),
    }
}

fn parse_coord(ctx: &Ctx<'_>, v: &Value<'_>, what: &str, name: &str) -> rquickjs::Result<i32> {
    v.as_number()
        .filter(|n| n.is_finite() && n.fract() == 0.0 && (-1_000_000.0..=1_000_000.0).contains(n))
        .map(|n| n as i32)
        .ok_or_else(|| type_error(ctx, &format!("{what}: {name} must be an integer")))
}

/// Converts a `targets` response into a frozen JS object `{ viewport, targets, error }`.
pub fn targets_object<'js>(
    ctx: &Ctx<'js>,
    viewport: Viewport,
    targets: Vec<PageTarget>,
    error: Option<String>,
) -> rquickjs::Result<Object<'js>> {
    let freeze: Function = ctx.globals().get::<_, Object>("Object")?.get("freeze")?;
    let vp = Object::new(ctx.clone())?;
    vp.set("width", viewport.width)?;
    vp.set("height", viewport.height)?;
    freeze.call::<_, Value>((vp.clone(),))?;

    let arr = Array::new(ctx.clone())?;
    for (i, t) in targets.into_iter().enumerate() {
        let o = Object::new(ctx.clone())?;
        o.set("x", t.x)?;
        o.set("y", t.y)?;
        o.set("width", t.width)?;
        o.set("height", t.height)?;
        o.set("cx", t.cx)?;
        o.set("cy", t.cy)?;
        o.set("tag", t.tag)?;
        freeze.call::<_, Value>((o.clone(),))?;
        arr.set(i, o)?;
    }
    freeze.call::<_, Value>((arr.clone(),))?;

    let res = Object::new(ctx.clone())?;
    res.set("viewport", vp)?;
    res.set("targets", arr)?;
    match error {
        Some(e) => res.set("error", e)?,
        None => res.set("error", Value::new_null(ctx.clone()))?,
    }
    freeze.call::<_, Value>((res.clone(),))?;
    Ok(res)
}

/// Builds a frozen `{ ok, error }` result object for `web.page.copy()`.
pub fn copy_result_object<'js>(ctx: &Ctx<'js>, ok: bool, error: Option<String>) -> rquickjs::Result<Object<'js>> {
    let freeze: Function = ctx.globals().get::<_, Object>("Object")?.get("freeze")?;
    let res = Object::new(ctx.clone())?;
    res.set("ok", ok)?;
    match error {
        Some(e) => res.set("error", e)?,
        None => res.set("error", Value::new_null(ctx.clone()))?,
    }
    freeze.call::<_, Value>((res.clone(),))?;
    Ok(res)
}

/// Installs frozen `web.page` (`queryTargets`, `contextMenu`, `click`, `selectAll`, `copy`,
/// `clearSelection`) on `web`.
pub fn install<'js>(ctx: &Ctx<'js>, web: &Object<'js>, api: &SharedPageApi) -> rquickjs::Result<()> {
    let obj = Object::new(ctx.clone())?;

    // web.page.queryTargets(selector, opts?) -> Promise<{ viewport, targets, error }>
    let p = api.clone();
    obj.set(
        "queryTargets",
        Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>, selector: Opt<Value<'js>>, opts: Opt<Value<'js>>| -> rquickjs::Result<Promise<'js>> {
                const WHAT: &str = "web.page.queryTargets";
                let selector_val = selector.0.unwrap_or_else(|| Value::new_undefined(ctx.clone()));
                let Some(s) = selector_val.as_string() else {
                    return Err(type_error(
                        &ctx,
                        &format!("{WHAT}: selector must be a non-empty string, not {}", selector_val.type_name()),
                    ));
                };
                let selector = s.to_string()?;
                if selector.trim().is_empty() {
                    return Err(type_error(&ctx, &format!("{WHAT}: selector must not be empty")));
                }
                let o = plain_opts(&ctx, opts.0, WHAT)?;
                let mut min_size: Option<u32> = None;
                if let Some(o) = &o {
                    for key in o.keys::<String>() {
                        let key = key?;
                        if key != "minSize" {
                            return Err(type_error(&ctx, &format!("{WHAT}: unknown option {key:?} (known: minSize)")));
                        }
                    }
                    let mv: Value = o.get("minSize")?;
                    if !mv.is_undefined() {
                        let n = mv
                            .as_number()
                            .filter(|n| n.is_finite() && n.fract() == 0.0 && (0.0..=10_000.0).contains(n))
                            .ok_or_else(|| type_error(&ctx, &format!("{WHAT}: minSize must be an integer from 0 to 10000")))?;
                        min_size = Some(n as u32);
                    }
                }
                let req = NEXT_PAGE_REQ.fetch_add(1, Ordering::Relaxed);
                let (promise, resolve, _reject) = ctx.promise()?;
                let mut guard = p.borrow_mut();
                guard.pending.insert(req, Persistent::save(&ctx, resolve));
                guard.outbox.push(PageAction::QueryTargets { req, selector, min_size });
                Ok(promise)
            },
        )?,
    )?;

    // web.page.contextMenu(opts?)
    let p = api.clone();
    obj.set(
        "contextMenu",
        Function::new(ctx.clone(), move |ctx: Ctx<'js>, opts: Opt<Value<'js>>| -> rquickjs::Result<()> {
            const WHAT: &str = "web.page.contextMenu";
            let o = plain_opts(&ctx, opts.0, WHAT)?;
            let mut point = None;
            let mut filter = String::new();
            if let Some(o) = &o {
                for key in o.keys::<String>() {
                    let key = key?;
                    if !matches!(key.as_str(), "x" | "y" | "filter") {
                        return Err(type_error(&ctx, &format!("{WHAT}: unknown option {key:?} (known: x, y, filter)")));
                    }
                }
                let xv: Value = o.get("x")?;
                let yv: Value = o.get("y")?;
                match (!xv.is_undefined(), !yv.is_undefined()) {
                    (true, true) => {
                        let x = parse_coord(&ctx, &xv, WHAT, "x")?;
                        let y = parse_coord(&ctx, &yv, WHAT, "y")?;
                        point = Some((x, y));
                    }
                    (false, false) => {}
                    _ => return Err(type_error(&ctx, &format!("{WHAT}: x and y must both be given or both omitted"))),
                }
                let fv: Value = o.get("filter")?;
                if !fv.is_undefined() {
                    let Some(s) = fv.as_string() else {
                        return Err(type_error(&ctx, &format!("{WHAT}: filter must be a string")));
                    };
                    filter = s.to_string()?;
                }
            }
            p.borrow_mut().outbox.push(PageAction::ContextMenu { point, filter });
            Ok(())
        })?,
    )?;

    // web.page.click(x, y, opts?)
    let p = api.clone();
    obj.set(
        "click",
        Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>, x: Value<'js>, y: Value<'js>, opts: Opt<Value<'js>>| -> rquickjs::Result<()> {
                const WHAT: &str = "web.page.click";
                let x = parse_coord(&ctx, &x, WHAT, "x")?;
                let y = parse_coord(&ctx, &y, WHAT, "y")?;
                let o = plain_opts(&ctx, opts.0, WHAT)?;
                let mut middle = false;
                if let Some(o) = &o {
                    for key in o.keys::<String>() {
                        let key = key?;
                        if key != "middle" {
                            return Err(type_error(&ctx, &format!("{WHAT}: unknown option {key:?} (known: middle)")));
                        }
                    }
                    let mv: Value = o.get("middle")?;
                    if !mv.is_undefined() {
                        middle = mv
                            .as_bool()
                            .ok_or_else(|| type_error(&ctx, &format!("{WHAT}: middle must be true or false")))?;
                    }
                }
                p.borrow_mut().outbox.push(PageAction::Click { x, y, middle });
                Ok(())
            },
        )?,
    )?;

    // web.page.selectAll()
    let p = api.clone();
    obj.set(
        "selectAll",
        Function::new(ctx.clone(), move || {
            p.borrow_mut().outbox.push(PageAction::SelectAll);
        })?,
    )?;

    // web.page.copy() -> Promise<{ ok, error }>
    let p = api.clone();
    obj.set(
        "copy",
        Function::new(ctx.clone(), move |ctx: Ctx<'js>| -> rquickjs::Result<Promise<'js>> {
            let req = NEXT_PAGE_REQ.fetch_add(1, Ordering::Relaxed);
            let (promise, resolve, _reject) = ctx.promise()?;
            let mut guard = p.borrow_mut();
            guard.pending_copy.insert(req, Persistent::save(&ctx, resolve));
            guard.outbox.push(PageAction::Copy { req });
            Ok(promise)
        })?,
    )?;

    // web.page.clearSelection()
    let p = api.clone();
    obj.set(
        "clearSelection",
        Function::new(ctx.clone(), move || {
            p.borrow_mut().outbox.push(PageAction::ClearSelection);
        })?,
    )?;

    let freeze: Function = ctx.globals().get::<_, Object>("Object")?.get("freeze")?;
    freeze.call::<_, Value>((obj.clone(),))?;
    web.set("page", obj)
}

// ---------- shell side ----------

impl Keys {
    /// Drains actions queued by `web.page.*` during the last JS call.
    pub(crate) fn page_api_flush(&mut self) {
        let actions = match self.scripts.as_ref() {
            Some(s) => s.page_api().borrow_mut().take_outbox(),
            None => return,
        };
        for action in actions {
            match action {
                PageAction::QueryTargets { req, selector, min_size } => {
                    let Some(tab) = self.buffers.current_tab() else {
                        self.targets_result(0, req, Viewport::default(), Vec::new(), Some("no page".to_string()));
                        continue;
                    };
                    self.effects
                        .push(Effect::SendTo(tab, Command::QueryTargets { req, selector, min_size }));
                    self.effects.push(Effect::TargetsTimeout {
                        req,
                        ms: TARGETS_TIMEOUT_MS,
                    });
                }
                PageAction::ContextMenu { point, filter } => {
                    self.context_menu_at(&filter, point);
                }
                PageAction::Click { x, y, middle } => {
                    if let Some(tab) = self.buffers.current_tab() {
                        self.effects.push(Effect::SendTo(tab, Command::ClickAt { x, y, middle }));
                    }
                }
                PageAction::SelectAll => {
                    if let Some(tab) = self.buffers.current_tab() {
                        self.effects.push(Effect::SendTo(tab, Command::SelectAll));
                    }
                }
                PageAction::Copy { req } => {
                    let Some(tab) = self.buffers.current_tab() else {
                        self.copy_settle(req, false, Some("no page".to_string()));
                        continue;
                    };
                    let superseded = self
                        .scripts
                        .as_ref()
                        .and_then(|s| s.page_api().borrow_mut().active_copy.replace((req, tab)))
                        .map(|(old_req, _)| old_req);
                    if let Some(old_req) = superseded {
                        self.copy_settle(old_req, false, Some("superseded".to_string()));
                    }
                    self.effects.push(Effect::SendTo(tab, Command::Copy));
                    self.effects.push(Effect::CopyTimeout { req, ms: COPY_TIMEOUT_MS });
                }
                PageAction::ClearSelection => {
                    if let Some(tab) = self.buffers.current_tab() {
                        self.effects.push(Effect::SendTo(tab, Command::ClearSelection));
                    }
                }
            }
        }
    }

    fn copy_settle(&mut self, req: u64, ok: bool, error: Option<String>) {
        self.script_sync();
        let Some(s) = self.scripts.as_mut() else { return };
        let Some(resolve) = s.page_api().borrow_mut().take_pending_copy(req) else {
            return;
        };
        let r = s.copy_deliver(resolve, ok, error);
        self.finish_script_call(r);
    }

    /// The page just set a non-empty clipboard selection on the shell's Wayland seat.
    /// Settles a pending `web.page.copy()` promise (returns true when one was settled).
    pub fn page_copied_clipboard(&mut self) -> bool {
        let matched = self.scripts.as_ref().and_then(|s| {
            let mut api = s.page_api().borrow_mut();
            let (req, tab) = api.active_copy?;
            if self.buffers.current_tab() == Some(tab) {
                api.active_copy = None;
                Some(req)
            } else {
                None
            }
        });
        let Some(req) = matched else {
            return false;
        };
        self.copy_settle(req, true, None);
        true
    }

    /// Timeout for an unanswered `web.page.copy()` request (returns true when one was settled).
    pub fn copy_timeout(&mut self, req: u64) -> bool {
        let timed_out = self.scripts.as_ref().and_then(|s| {
            let mut api = s.page_api().borrow_mut();
            let (active_req, tab) = api.active_copy?;
            if active_req == req {
                api.active_copy = None;
                Some(self.buffers.current_tab() == Some(tab))
            } else {
                None
            }
        });
        match timed_out {
            Some(true) => {
                self.copy_settle(req, false, Some("nothing selected".to_string()));
                true
            }
            Some(false) => {
                self.copy_settle(req, false, Some("cancelled".to_string()));
                true
            }
            None => false,
        }
    }

    /// Cancels any in-flight `web.page.copy()` on navigation (drops its pending resolver without
    /// running script continuations against the new document).
    pub(crate) fn page_copy_cancel(&mut self) {
        if let Some(s) = self.scripts.as_ref() {
            let mut api = s.page_api().borrow_mut();
            if let Some((req, _)) = api.active_copy.take() {
                api.pending_copy.remove(&req);
            }
        }
    }

    /// Host's `targets` event: settles the waiting `web.page.queryTargets` promise.
    pub fn targets_result(&mut self, _tab: u64, req: u64, viewport: Viewport, targets: Vec<PageTarget>, error: Option<String>) {
        if !self.scripts.as_ref().is_some_and(|s| s.page_api().borrow().has_pending(req)) {
            return;
        }
        self.script_sync();
        let Some(s) = self.scripts.as_mut() else { return };
        let Some(resolve) = s.page_api().borrow_mut().take_pending(req) else {
            return;
        };
        let r = s.targets_deliver(resolve, viewport, targets, error);
        self.finish_script_call(r);
    }

    /// Timeout for an unanswered `query-targets` request.
    pub fn targets_timeout(&mut self, req: u64) {
        self.targets_result(0, req, Viewport::default(), Vec::new(), Some("timed out".to_string()));
    }
}
