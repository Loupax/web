//! C-CTXMENU (`:contextMenu`): triggers the engine's context menu on the current selection (or
//! caret / focused element) and shows all items the engine provides in the shell's picker.
//!
//! One open menu at a time (`Keys::ctxmenu`): whatever ends the picker answers the host once
//! (`context-menu-pick` on Enter, `context-menu-cancel` on Esc / click / mode leave; a navigation
//! or closed page is already cancelled by the host).

use crate::keys::{Effect, KeyMode, Keys, VimMode};
use crate::picker::{PickAction, Row};
use crate::protocol::{Command, ContextMenuItem, ContextMenuItemKind};

/// The open context menu (`Keys::ctxmenu`), while its picker is shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CtxMenu {
    /// The page whose menu is open.
    pub tab: u64,
    /// The host's menu handle (`context-menu-pick` / `context-menu-cancel`'s `id`).
    pub id: u64,
    /// The key mode the user invoked `:contextMenu` from (restored on pick or Esc when INPUT).
    pub return_mode: KeyMode,
}

/// An in-flight `:contextMenu` request waiting for the host's `context-menu` event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CtxMenuWait {
    pub tab: u64,
    pub req: u64,
    pub filter: String,
    pub return_mode: KeyMode,
}

pub const EMPTY_MSG: &str = "web: no context menu";

/// Plain-text prefix showing checkbox (`[x]` / `[ ]`) and radio (`(*)` / `( )`) state.
pub fn indicator(kind: ContextMenuItemKind, checked: bool) -> &'static str {
    match (kind, checked) {
        (ContextMenuItemKind::Command, _) => "",
        (ContextMenuItemKind::Check, true) => "[x] ",
        (ContextMenuItemKind::Check, false) => "[ ] ",
        (ContextMenuItemKind::Radio, true) => "(*) ",
        (ContextMenuItemKind::Radio, false) => "( ) ",
    }
}

/// Formats a menu item's display label with its check/radio indicator (if any).
pub fn display_label(item: &ContextMenuItem) -> String {
    let prefix = indicator(item.kind, item.checked);
    if prefix.is_empty() {
        item.label.clone()
    } else {
        format!("{prefix}{}", item.label)
    }
}

/// Converts the host's `context-menu` items into picker rows, preserving the engine's order.
pub fn rows(id: u64, items: Vec<ContextMenuItem>) -> Vec<Row> {
    items
        .into_iter()
        .map(|it| Row {
            label: display_label(&it),
            detail: String::new(),
            fields: vec![it.label.clone()],
            action: PickAction::ContextMenu {
                id,
                item: it.id,
                label: it.label,
            },
        })
        .collect()
}

impl Keys {
    /// `:contextMenu [filter]`: asks the current page for its context menu at the current
    /// selection (or caret / focused element).
    pub fn context_menu(&mut self, filter: &str) {
        self.context_menu_at(filter, None);
    }

    /// Asks the current page for its context menu, either at the current selection/caret (`None`)
    /// or directly at viewport `(x, y)` (`Some((x, y))`).
    pub fn context_menu_at(&mut self, filter: &str, point: Option<(i32, i32)>) {
        let Some(tab) = self.buffers.current_tab() else {
            self.fail("web: no page".to_string());
            return;
        };
        if self.ctxmenu.is_some() {
            self.context_menu_cancelled();
        }
        self.ctxmenu_req += 1;
        let req = self.ctxmenu_req;
        self.ctxmenu_waiting = Some(CtxMenuWait {
            tab,
            req,
            filter: filter.to_string(),
            return_mode: self.key_mode,
        });
        let (x, y) = match point {
            Some((x, y)) => (Some(x), Some(y)),
            None => (None, None),
        };
        self.effects.push(Effect::SendTo(tab, Command::ContextMenu { req, x, y }));
    }

    /// The host's `context-menu` event: opens the picker over the engine's items, or cancels at
    /// once when the answer is stale, for another page, or empty.
    pub fn context_menu_result(&mut self, tab: u64, req: u64, id: u64, items: Vec<ContextMenuItem>) {
        let matches =
            self.ctxmenu_waiting.as_ref().is_some_and(|w| w.tab == tab && w.req == req) && self.buffers.current_tab() == Some(tab);
        if !matches {
            if id != 0 {
                self.effects.push(Effect::Send(Command::ContextMenuCancel { id }));
            }
            return;
        }
        let wait = self.ctxmenu_waiting.take().unwrap();
        if id == 0 || items.is_empty() {
            if id != 0 {
                self.effects.push(Effect::Send(Command::ContextMenuCancel { id }));
            }
            self.fail(EMPTY_MSG.to_string());
            return;
        }
        let rows = rows(id, items);
        self.set_key_mode(KeyMode::Normal);
        self.close_line();
        self.ctxmenu = Some(CtxMenu {
            tab,
            id,
            return_mode: wait.return_mode,
        });
        self.open_picker("context menu", rows, &wait.filter, EMPTY_MSG);
        self.effects.push(Effect::Log(format!("context-menu {id}: open, tab {tab}")));
    }

    /// Runs a picked item (`PickAction::ContextMenu`). `ctxmenu` was already taken before
    /// `close_line()` so no cancel was sent.
    pub(crate) fn context_menu_pick(&mut self, id: u64, item: i32, return_mode: Option<KeyMode>) {
        self.effects.push(Effect::Send(Command::ContextMenuPick { id, item }));
        if return_mode == Some(KeyMode::Input) {
            self.set_key_mode(KeyMode::Input);
        }
    }

    /// Called from `Keys::close_line()`: if a context menu picker was still open without a pick,
    /// cancel it at the host.
    pub(crate) fn context_menu_cancelled(&mut self) {
        if let Some(m) = self.ctxmenu.take() {
            self.effects.push(Effect::Send(Command::ContextMenuCancel { id: m.id }));
        }
    }

    /// The page closed: the host already cancelled its menu, so clear local state without sending
    /// a cancel command.
    pub fn context_menu_tab_closed(&mut self, tab: u64) {
        if self.ctxmenu_waiting.as_ref().is_some_and(|w| w.tab == tab) {
            self.ctxmenu_waiting = None;
        }
        if self.ctxmenu.as_ref().is_some_and(|m| m.tab == tab) {
            self.ctxmenu = None;
            if self.vim_mode == VimMode::Pick {
                self.close_line();
            }
        }
    }

    /// The current page navigated to a new document: the host already cancelled its menu.
    pub(crate) fn context_menu_navigated(&mut self) {
        let current = self.buffers.current_tab();
        if self.ctxmenu_waiting.as_ref().is_some_and(|w| Some(w.tab) == current) {
            self.ctxmenu_waiting = None;
        }
        if self.ctxmenu.as_ref().is_some_and(|m| Some(m.tab) == current) {
            self.ctxmenu = None;
            if self.vim_mode == VimMode::Pick {
                self.close_line();
            }
        }
    }
}
