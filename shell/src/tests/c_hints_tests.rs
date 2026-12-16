//! C-HINTS (`web.overlay`, `web.page`, and `plugins/hints.js`): lightweight compositor badge
//! overlay, page target querying, coordinate-targeted context menu, synthetic clicks, and the
//! end-to-end JS hints plugin.

use std::time::Duration;

use smithay::input::keyboard::Keysym;

use crate::config::OVERLAY_MAX_BADGES;
use crate::keys::{Effect, KeyInput, Keys, VimMode};
use crate::overlay::{paint_badges, Badge};
use crate::protocol::{Command, ContextMenuItem, ContextMenuItemKind, Event, PageTarget, Viewport};
use crate::statusbar::Painter;

use super::c_script_tests::{press, type_line};

fn shell_with_tab(src: &str, tab: u64) -> Keys {
    let mut k = Keys::new(None, "file:///help.html".into(), None);
    let _ = k.buffers.tab_created(tab, None);
    k.load_script_source("init.js", src, Duration::from_secs(2));
    k.script_ready();
    k.effects.clear();
    k
}

fn targets_sent(k: &mut Keys) -> Vec<(Option<u64>, Command)> {
    k.effects
        .drain(..)
        .filter_map(|e| match e {
            Effect::Send(c) => Some((None, c)),
            Effect::SendTo(t, c) => Some((Some(t), c)),
            _ => None,
        })
        .collect()
}

struct TargetReq {
    req: u64,
    selector: String,
    min_size: Option<u32>,
}

fn target_reqs(k: &mut Keys) -> Vec<TargetReq> {
    let mut out = Vec::new();
    for e in k.effects.drain(..) {
        if let Effect::SendTo(_, Command::QueryTargets { req, selector, min_size }) = e {
            out.push(TargetReq { req, selector, min_size });
        }
    }
    out
}

fn sample_img(x: i32, y: i32, cx: i32, cy: i32) -> PageTarget {
    PageTarget {
        x,
        y,
        width: 200,
        height: 150,
        cx,
        cy,
        tag: "img".into(),
    }
}

// ---------- web.overlay ----------

#[test]
fn overlay_set_clear_validation_and_source_reset() {
    let mut k = shell_with_tab(
        r##"
        web.command("Set", () => {
            web.overlay.set([
                { x: 0.1, y: 0.2, text: "ab\nc", matched: 1, bg: "#ffdd55", fg: [10, 20, 30], matchFg: "#888888", border: "#000000" },
                { x: 0.5, y: 0.5, text: "s" },
            ]);
        });
        web.command("Clear", () => web.overlay.clear());
        web.command("BadType", () => web.overlay.set("nope"));
        web.command("BadX", () => web.overlay.set([{ x: 1.5, y: 0.2, text: "a" }]));
        web.command("BadKey", () => web.overlay.set([{ x: 0.1, y: 0.2, text: "a", bogus: 1 }]));
        web.command("TooMany", () => {
            const arr = [];
            for (let i = 0; i < 600; i++) arr.push({ x: 0.1, y: 0.1, text: "a" });
            web.overlay.set(arr);
        });
        "##,
        1,
    );
    assert!(k.overlay.borrow().is_empty());
    let v0 = k.overlay.borrow().version();

    type_line(&mut k, "Set");
    {
        let ov = k.overlay.borrow();
        assert_eq!(ov.badges().len(), 2);
        assert!(ov.version() > v0);
        assert_eq!(ov.badges()[0].text, "ab c");
        assert_eq!(ov.badges()[0].matched, 1);
        assert_eq!(ov.badges()[0].bg, Some((0xff, 0xdd, 0x55)));
        assert_eq!(ov.badges()[0].fg, Some((10, 20, 30)));
        assert_eq!(ov.badges()[1].text, "s");
        assert_eq!(ov.badges()[1].bg, None);
    }

    type_line(&mut k, "Clear");
    assert!(k.overlay.borrow().is_empty());

    // Errors leave overlay untouched and report in status bar.
    type_line(&mut k, "Set");
    type_line(&mut k, "BadType");
    assert!(k.message.contains("badges must be an array"), "{}", k.message);
    assert_eq!(k.overlay.borrow().badges().len(), 2);

    type_line(&mut k, "BadX");
    assert!(k.message.contains("x must be a number from 0 to 1"), "{}", k.message);

    type_line(&mut k, "BadKey");
    assert!(k.message.contains("unknown option"), "{}", k.message);

    type_line(&mut k, "TooMany");
    assert!(
        k.message.contains(&format!("OVERLAY_MAX_BADGES ({OVERLAY_MAX_BADGES})")),
        "{}",
        k.message
    );

    // `:source` clears any script badges.
    type_line(&mut k, "source");
    assert!(k.overlay.borrow().is_empty());
}

#[test]
fn overlay_paint_badges_draws_transparent_layer_with_clamped_pills() {
    let mut painter = Painter::new();
    let badges = vec![
        Badge {
            x: 0.0,
            y: 0.0,
            text: "a".into(),
            matched: 0,
            fg: None,
            bg: Some((255, 220, 80)),
            match_fg: None,
            border: Some((0, 0, 0)),
        },
        Badge {
            x: 1.0,
            y: 1.0,
            text: "ab".into(),
            matched: 1,
            fg: None,
            bg: Some((120, 200, 255)),
            match_fg: None,
            border: Some((0, 0, 0)),
        },
    ];
    let pm = paint_badges(&mut painter, &badges, 400, 300, 1.0).unwrap();
    let px = |x: u32, y: u32| {
        let i = ((y * pm.width() + x) * 4) as usize;
        &pm.data()[i..i + 4]
    };
    // Top-left corner is inside badge 1's border (opaque).
    assert_eq!(px(0, 0)[3], 255);
    // Center of canvas is transparent (page shows through).
    assert_eq!(px(200, 150)[3], 0);
    // Bottom-right corner has badge 2 clamped inside bounds (opaque).
    assert_eq!(px(399, 299)[3], 255);
}

// ---------- web.page ----------

#[test]
fn page_query_targets_resolves_and_handles_timeout_and_no_page() {
    let mut k = shell_with_tab(
        r#"
        web.command("Q", async () => {
            const r = await web.page.queryTargets("img, canvas", { minSize: 24 });
            web.cmd("echo " + r.viewport.width + "x" + r.viewport.height + ":" + r.targets.length + ":" + (r.error || "ok") + ":" + Object.isFrozen(r));
        });
        web.command("QSel", async () => {
            const r = await web.page.queryTargets("img.hero");
            web.cmd("echo sel:" + r.targets.length);
        });
        "#,
        7,
    );

    type_line(&mut k, "Q");
    let effs = std::mem::take(&mut k.effects);
    let mut got_req = None;
    let mut got_timeout = false;
    for e in effs {
        match e {
            Effect::SendTo(
                7,
                Command::QueryTargets {
                    req,
                    selector,
                    min_size: Some(24),
                },
            ) if selector == "img, canvas" => got_req = Some(req),
            Effect::TargetsTimeout { req, ms } if Some(req) == got_req && ms > 0 => got_timeout = true,
            _ => {}
        }
    }
    let req = got_req.expect("QueryTargets command sent");
    assert!(got_timeout, "TargetsTimeout armed");

    k.targets_result(
        7,
        req,
        Viewport { width: 1280, height: 720 },
        vec![sample_img(10, 20, 110, 95), sample_img(300, 40, 400, 115)],
        None,
    );
    assert_eq!(k.message, "1280x720:2:ok:true");

    // Timeout path: unanswered query resolves cleanly with error "timed out".
    type_line(&mut k, "Q");
    let reqs = target_reqs(&mut k);
    assert_eq!(reqs.len(), 1);
    k.targets_timeout(reqs[0].req);
    assert_eq!(k.message, "0x0:0:timed out:true");

    // Custom selector passes through with no min_size.
    type_line(&mut k, "QSel");
    let reqs = target_reqs(&mut k);
    assert_eq!(reqs.len(), 1);
    assert_eq!(reqs[0].selector, "img.hero");
    assert_eq!(reqs[0].min_size, None);

    // No page: settles immediately with "no page".
    let mut k0 = Keys::new(None, String::new(), None);
    k0.load_script_source(
        "init.js",
        r#"
        web.command("Q", async () => {
            const r = await web.page.queryTargets("img");
            web.cmd("echo " + r.error);
        });
        "#,
        Duration::from_secs(2),
    );
    k0.script_ready();
    type_line(&mut k0, "Q");
    assert_eq!(k0.message, "no page");
}

#[test]
fn page_api_validates_options_and_dispatches_context_menu_and_click() {
    let mut k = shell_with_tab(
        r#"
        web.command("CmPt", () => web.page.contextMenu({ x: 150, y: 90, filter: "copy image" }));
        web.command("CmDef", () => web.page.contextMenu());
        web.command("Clk", () => web.page.click(42, 84));
        web.command("Mid", () => web.page.click(42, 84, { middle: true }));
        web.command("MissingSel", () => web.page.queryTargets());
        web.command("EmptySel", () => web.page.queryTargets("   "));
        web.command("BadOpt", () => web.page.queryTargets("img", { kind: "images" }));
        web.command("BadMin", () => web.page.queryTargets("img", { minSize: -1 }));
        web.command("BadHalf", () => web.page.contextMenu({ x: 10 }));
        web.command("BadClick", () => web.page.click(10, 20, { bogus: true }));
        "#,
        4,
    );

    type_line(&mut k, "CmPt");
    assert_eq!(
        targets_sent(&mut k),
        vec![(
            Some(4),
            Command::ContextMenu {
                req: 1,
                x: Some(150),
                y: Some(90),
            }
        )]
    );
    k.context_menu_result(
        4,
        1,
        11,
        vec![
            ContextMenuItem {
                id: 1,
                label: "Back".into(),
                kind: ContextMenuItemKind::Command,
                checked: false,
            },
            ContextMenuItem {
                id: 2,
                label: "Copy image".into(),
                kind: ContextMenuItemKind::Command,
                checked: false,
            },
        ],
    );
    assert_eq!(k.vim_mode, VimMode::Pick);
    assert!(
        k.pick_log().contains("Copy image"),
        "expected filter 'copy image' to match: {}",
        k.pick_log()
    );
    // Cancel open menu via Esc.
    press(&mut k, KeyInput::sym(Keysym::Escape));
    k.effects.clear();

    type_line(&mut k, "CmDef");
    assert_eq!(
        targets_sent(&mut k),
        vec![(Some(4), Command::ContextMenu { req: 2, x: None, y: None })]
    );

    type_line(&mut k, "Clk");
    assert_eq!(
        targets_sent(&mut k),
        vec![(
            Some(4),
            Command::ClickAt {
                x: 42,
                y: 84,
                middle: false,
            }
        )]
    );

    type_line(&mut k, "Mid");
    assert_eq!(
        targets_sent(&mut k),
        vec![(
            Some(4),
            Command::ClickAt {
                x: 42,
                y: 84,
                middle: true,
            }
        )]
    );

    type_line(&mut k, "MissingSel");
    assert!(k.message.contains("selector must be a non-empty string"), "{}", k.message);
    type_line(&mut k, "EmptySel");
    assert!(k.message.contains("selector must not be empty"), "{}", k.message);
    type_line(&mut k, "BadOpt");
    assert!(k.message.contains("unknown option"), "{}", k.message);
    type_line(&mut k, "BadMin");
    assert!(k.message.contains("minSize must be an integer"), "{}", k.message);
    type_line(&mut k, "BadHalf");
    assert!(k.message.contains("x and y must both be given"), "{}", k.message);
    type_line(&mut k, "BadClick");
    assert!(k.message.contains("unknown option"), "{}", k.message);
}

#[test]
fn targets_event_protocol_parses_and_logs_cleanly() {
    let line = r#"{"event":"targets","tab":2,"req":9,"viewport":{"width":1024,"height":768},"targets":[{"x":5,"y":10,"width":80,"height":60,"cx":45,"cy":40,"tag":"img"}]}"#;
    let ev = Event::parse(line).unwrap();
    assert_eq!(ev.log_text().as_deref(), Some("targets 2 9 1 targets"));
    match ev {
        Event::Targets {
            tab: 2,
            req: 9,
            viewport,
            targets,
            error: None,
        } => {
            assert_eq!(viewport, Viewport { width: 1024, height: 768 });
            assert_eq!(targets.len(), 1);
            assert_eq!(targets[0].tag, "img");
        }
        other => panic!("unexpected event: {other:?}"),
    }
    assert_eq!(
        Command::QueryTargets {
            req: 3,
            selector: "img, canvas".into(),
            min_size: Some(16),
        }
        .line_for(2),
        "{\"cmd\":\"query-targets\",\"min_size\":16,\"req\":3,\"selector\":\"img, canvas\",\"tab\":2}\n"
    );
    assert_eq!(
        Command::ClickAt {
            x: 10,
            y: 20,
            middle: false,
        }
        .line_for(2),
        "{\"cmd\":\"click-at\",\"tab\":2,\"x\":10,\"y\":20}\n"
    );
}

// ---------- plugins/hints.js end-to-end ----------

#[test]
fn hints_plugin_image_copy_and_multichar_links_end_to_end() {
    let dir = std::env::temp_dir().join(format!("web-hints-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let lib = dir.join("lib");
    let prof = dir.join("profiles").join("default");
    std::fs::create_dir_all(&lib).unwrap();
    std::fs::create_dir_all(&prof).unwrap();
    std::fs::write(lib.join("hints.js"), include_str!("../../../plugins/hints.js")).unwrap();
    std::fs::write(
        prof.join("init.js"),
        r#"
        import { makeLabels, setupHints } from "../../lib/hints.js";
        setupHints();
        web.command("CheckLabels", () => {
            for (const n of [1, 26, 27, 100]) {
                const labels = makeLabels(n);
                if (labels.length !== n) throw new Error("len " + n);
                const set = new Set(labels);
                if (set.size !== n) throw new Error("dup " + n);
                for (let i = 0; i < labels.length; i++) {
                    for (let j = 0; j < labels.length; j++) {
                        if (i !== j && labels[j].startsWith(labels[i])) {
                            throw new Error("prefix collision: " + labels[i] + " vs " + labels[j]);
                        }
                    }
                }
            }
            web.cmd("echo labels-ok");
        });
        "#,
    )
    .unwrap();

    let mut k = Keys::new(None, "file:///help.html".into(), None);
    let _ = k.buffers.tab_created(5, None);
    let file = crate::script::ScriptFile {
        path: prof.join("init.js"),
        label: "init.js".into(),
        root: dir.clone(),
    };
    let (ran, failed) = k.load_scripts_with(&[file], Duration::from_secs(2));
    assert_eq!((ran, failed), (1, 0), "init error: {}", k.message);
    k.script_ready();
    k.effects.clear();

    // 1. Prefix-free label generation invariant.
    type_line(&mut k, "CheckLabels");
    assert_eq!(k.message, "labels-ok");

    // 2. :HintImages -> 3 images -> pressing 's' (2nd label in "asdf...") closes overlay & triggers contextMenu at image #2.
    type_line(&mut k, "HintImages");
    let reqs = target_reqs(&mut k);
    assert_eq!(reqs.len(), 1);
    assert_eq!(reqs[0].selector, "img, canvas");
    assert_eq!(reqs[0].min_size, Some(16));
    k.targets_result(
        5,
        reqs[0].req,
        Viewport { width: 1000, height: 800 },
        vec![
            sample_img(10, 10, 110, 85),
            sample_img(300, 10, 400, 85),
            sample_img(600, 10, 700, 85),
        ],
        None,
    );
    assert_eq!(k.overlay.borrow().badges().len(), 3);
    assert_eq!(k.overlay.borrow().badges()[1].text, "s");
    assert!(k.floats.borrow().focused().is_some());

    press(&mut k, KeyInput::ch('s'));
    assert!(k.overlay.borrow().is_empty(), "overlay cleared on pick");
    assert!(k.floats.borrow().focused().is_none(), "hint pill closed on pick");
    assert_eq!(
        targets_sent(&mut k),
        vec![(
            Some(5),
            Command::ContextMenu {
                req: 1,
                x: Some(400),
                y: Some(85),
            }
        )]
    );

    // 3. :HintLinks with 30 targets -> multi-char labels, prefix filtering, backspace, then click!
    type_line(&mut k, "HintLinks");
    let reqs = target_reqs(&mut k);
    assert_eq!(reqs.len(), 1);
    assert!(reqs[0].selector.contains("a[href]"), "{}", reqs[0].selector);
    assert_eq!(reqs[0].min_size, None);
    let many: Vec<PageTarget> = (0..30)
        .map(|i| PageTarget {
            x: (i % 5) * 150,
            y: (i / 5) * 80,
            width: 100,
            height: 30,
            cx: (i % 5) * 150 + 50,
            cy: (i / 5) * 80 + 15,
            tag: "a".into(),
        })
        .collect();
    k.targets_result(5, reqs[0].req, Viewport { width: 1000, height: 800 }, many, None);
    assert_eq!(k.overlay.borrow().badges().len(), 30);
    // Find a 2-char badge to test prefix filtering and backspace.
    let two_char = k
        .overlay
        .borrow()
        .badges()
        .iter()
        .find(|b| b.text.len() == 2)
        .expect("30 targets require at least one 2-char label")
        .text
        .clone();
    let mut chs = two_char.chars();
    let c1 = chs.next().unwrap();
    let c2 = chs.next().unwrap();

    press(&mut k, KeyInput::ch(c1));
    assert!(k.overlay.borrow().badges().len() < 30);
    assert!(k.overlay.borrow().badges().iter().all(|b| b.matched == 1));

    // Backspace restores all 30 badges.
    press(&mut k, KeyInput::sym(Keysym::BackSpace));
    assert_eq!(k.overlay.borrow().badges().len(), 30);
    assert!(k.overlay.borrow().badges().iter().all(|b| b.matched == 0));

    // Completing the 2-char label clicks that target.
    press(&mut k, KeyInput::ch(c1));
    press(&mut k, KeyInput::ch(c2));
    assert!(k.overlay.borrow().is_empty());
    let cmds = targets_sent(&mut k);
    assert!(
        matches!(cmds.as_slice(), [(Some(5), Command::ClickAt { middle: false, .. })]),
        "expected ClickAt on tab 5, got {cmds:?}"
    );

    // 4. Esc cancels hints cleanly.
    type_line(&mut k, "HintImages");
    let reqs = target_reqs(&mut k);
    k.targets_result(
        5,
        reqs[0].req,
        Viewport { width: 1000, height: 800 },
        vec![sample_img(10, 10, 110, 85)],
        None,
    );
    assert_eq!(k.overlay.borrow().badges().len(), 1);
    press(&mut k, KeyInput::sym(Keysym::Escape));
    assert!(k.overlay.borrow().is_empty());
    assert!(k.floats.borrow().focused().is_none());
    assert!(targets_sent(&mut k).is_empty());

    let _ = std::fs::remove_dir_all(&dir);
}
