//! C-CTXMENU (`:contextMenu`): triggering the engine's context menu on the current selection /
//! caret and picking or cancelling in the shell's picker.

use std::time::Instant;

use smithay::input::keyboard::Keysym;

use crate::keys::{Effect, KeyInput, KeyMode, Keys, VimMode, COMMAND_NAMES};
use crate::protocol::{Command, ContextMenuItem, Event};

fn keys_with_tab(tab: u64) -> Keys {
    let mut k = Keys::new(None, "file:///help.html".into(), None);
    let _ = k.buffers.tab_created(tab, None);
    k.effects.clear();
    k
}

fn press(k: &mut Keys, ki: KeyInput) {
    let t = Instant::now();
    k.key(1, true, &ki, t);
    k.key(1, false, &ki, t);
}

fn type_line(k: &mut Keys, cmd: &str) {
    k.run_command_line(cmd);
}

fn sent(k: &mut Keys) -> Vec<(Option<u64>, Command)> {
    k.effects
        .drain(..)
        .filter_map(|e| match e {
            Effect::Send(c) => Some((None, c)),
            Effect::SendTo(t, c) => Some((Some(t), c)),
            _ => None,
        })
        .collect()
}

fn sample_items() -> Vec<ContextMenuItem> {
    vec![
        ContextMenuItem {
            id: 113,
            label: "Copy".into(),
        },
        ContextMenuItem {
            id: 50191,
            label: "Search Google for \"hunter2\"".into(),
        },
        ContextMenuItem {
            id: 117,
            label: "Select all".into(),
        },
    ]
}

#[test]
fn context_menu_command_is_completed_and_sends_request() {
    assert!(COMMAND_NAMES.contains(&"contextMenu"));
    let mut k = keys_with_tab(3);
    type_line(&mut k, "contextMenu");
    assert_eq!(sent(&mut k), vec![(Some(3), Command::ContextMenu { req: 1 })]);
    assert!(k.picker.is_none());
}

#[test]
fn context_menu_with_no_page_fails() {
    let mut k = Keys::new(None, "file:///help.html".into(), None);
    type_line(&mut k, "contextMenu");
    assert_eq!(k.message, "web: no page");
    assert!(sent(&mut k).is_empty());
}

#[test]
fn enter_picks_selected_item_without_cancelling() {
    let mut k = keys_with_tab(1);
    type_line(&mut k, "contextMenu");
    assert_eq!(sent(&mut k), vec![(Some(1), Command::ContextMenu { req: 1 })]);

    k.context_menu_result(1, 1, 7, sample_items());
    assert_eq!(k.vim_mode, VimMode::Pick);
    assert_eq!(k.ctxmenu.map(|m| (m.tab, m.id)), Some((1, 7)));
    assert!(
        k.pick_log().contains("pick context menu [1/3 of 3] item 113 Copy"),
        "{}",
        k.pick_log()
    );

    // Move to the third item and pick it.
    press(&mut k, KeyInput::sym(Keysym::Down));
    press(&mut k, KeyInput::sym(Keysym::Down));
    press(&mut k, KeyInput::sym(Keysym::Return));
    assert_eq!(k.vim_mode, VimMode::Normal);
    assert!(k.picker.is_none());
    assert!(k.ctxmenu.is_none());
    assert_eq!(
        sent(&mut k),
        vec![(None, Command::ContextMenuPick { id: 7, item: 117 })],
        "Enter must send pick only, never cancel"
    );
}

#[test]
fn initial_filter_filters_items_before_enter() {
    let mut k = keys_with_tab(1);
    type_line(&mut k, "contextMenu select");
    sent(&mut k);
    k.context_menu_result(1, 1, 9, sample_items());
    assert_eq!(k.vim_mode, VimMode::Pick);
    assert!(k.pick_log().contains("item 117 Select all"), "{}", k.pick_log());
    press(&mut k, KeyInput::sym(Keysym::Return));
    assert_eq!(sent(&mut k), vec![(None, Command::ContextMenuPick { id: 9, item: 117 })]);
}

#[test]
fn esc_and_click_cancel_the_open_menu_once() {
    let mut k = keys_with_tab(1);
    type_line(&mut k, "contextMenu");
    sent(&mut k);
    k.context_menu_result(1, 1, 4, sample_items());
    sent(&mut k);

    press(&mut k, KeyInput::sym(Keysym::Escape));
    assert_eq!(k.vim_mode, VimMode::Normal);
    assert!(k.ctxmenu.is_none());
    assert_eq!(sent(&mut k), vec![(None, Command::ContextMenuCancel { id: 4 })]);

    // Click outside also cancels.
    type_line(&mut k, "contextMenu");
    sent(&mut k);
    k.context_menu_result(1, 2, 5, sample_items());
    sent(&mut k);
    assert!(!k.pick_click(false));
    assert!(k.ctxmenu.is_none());
    assert_eq!(sent(&mut k), vec![(None, Command::ContextMenuCancel { id: 5 })]);
}

#[test]
fn invoking_from_input_mode_restores_input_on_pick_and_esc() {
    let mut k = keys_with_tab(1);
    k.set_key_mode(KeyMode::Input);
    k.context_menu("");
    sent(&mut k);
    k.context_menu_result(1, 1, 10, sample_items());
    assert_eq!(k.key_mode, KeyMode::Normal);
    assert_eq!(k.vim_mode, VimMode::Pick);

    press(&mut k, KeyInput::sym(Keysym::Return));
    assert_eq!(k.key_mode, KeyMode::Input);
    assert_eq!(sent(&mut k), vec![(None, Command::ContextMenuPick { id: 10, item: 113 })]);

    // Same on Esc.
    k.context_menu("");
    sent(&mut k);
    k.context_menu_result(1, 2, 11, sample_items());
    assert_eq!(k.key_mode, KeyMode::Normal);
    press(&mut k, KeyInput::sym(Keysym::Escape));
    assert_eq!(k.key_mode, KeyMode::Input);
    assert_eq!(sent(&mut k), vec![(None, Command::ContextMenuCancel { id: 11 })]);
}

#[test]
fn stale_or_wrong_tab_results_are_cancelled_and_ignored() {
    let mut k = keys_with_tab(1);
    type_line(&mut k, "contextMenu");
    type_line(&mut k, "contextMenu");
    sent(&mut k);

    // Answer to req 1 arrives after req 2 superseded it: must cancel id 30.
    k.context_menu_result(1, 1, 30, sample_items());
    assert!(k.picker.is_none());
    assert_eq!(sent(&mut k), vec![(None, Command::ContextMenuCancel { id: 30 })]);

    // Wrong tab: also cancelled.
    k.context_menu_result(99, 2, 31, sample_items());
    assert!(k.picker.is_none());
    assert_eq!(sent(&mut k), vec![(None, Command::ContextMenuCancel { id: 31 })]);

    // Matching req 2 still opens normally.
    k.context_menu_result(1, 2, 32, sample_items());
    assert_eq!(k.vim_mode, VimMode::Pick);
    assert_eq!(k.ctxmenu.map(|m| m.id), Some(32));
}

#[test]
fn empty_menu_reports_message_and_stays_in_normal() {
    let mut k = keys_with_tab(1);
    type_line(&mut k, "contextMenu");
    sent(&mut k);
    k.context_menu_result(1, 1, 0, vec![]);
    assert_eq!(k.vim_mode, VimMode::Normal);
    assert!(k.picker.is_none());
    assert_eq!(k.message, "web: no context menu");
    assert!(sent(&mut k).is_empty());
}

#[test]
fn navigation_and_tab_close_close_picker_without_sending_cancel() {
    let mut k = keys_with_tab(1);
    type_line(&mut k, "contextMenu");
    sent(&mut k);
    k.context_menu_result(1, 1, 20, sample_items());
    sent(&mut k);

    k.navigated();
    assert_eq!(k.vim_mode, VimMode::Normal);
    assert!(k.picker.is_none());
    assert!(k.ctxmenu.is_none());
    assert!(sent(&mut k).is_empty(), "host already cancelled on navigation");

    type_line(&mut k, "contextMenu");
    sent(&mut k);
    k.context_menu_result(1, 2, 21, sample_items());
    sent(&mut k);
    k.context_menu_tab_closed(1);
    assert_eq!(k.vim_mode, VimMode::Normal);
    assert!(k.picker.is_none());
    assert!(k.ctxmenu.is_none());
    assert!(sent(&mut k).is_empty(), "host already cancelled on tab close");
}

#[test]
fn protocol_parses_event_serializes_commands_and_hides_labels_from_logs() {
    let line = r#"{"event":"context-menu","tab":2,"req":5,"id":9,"items":[{"id":113,"label":"Copy"},{"id":50191,"label":"Search Google for \"hunter2\""}]}"#;
    let ev = Event::parse(line).unwrap();
    assert_eq!(
        ev,
        Event::ContextMenu {
            tab: 2,
            req: 5,
            id: 9,
            items: vec![
                ContextMenuItem {
                    id: 113,
                    label: "Copy".into(),
                },
                ContextMenuItem {
                    id: 50191,
                    label: "Search Google for \"hunter2\"".into(),
                },
            ],
        }
    );
    let logged = ev.log_text().unwrap();
    assert_eq!(logged, "context-menu 2 5 id=9 2 items");
    assert!(!logged.contains("hunter2"));
    assert_eq!(
        Command::ContextMenu { req: 5 }.line_for(2),
        "{\"cmd\":\"context-menu\",\"req\":5,\"tab\":2}\n"
    );
    assert_eq!(
        Command::ContextMenuPick { id: 9, item: 113 }.line(),
        "{\"cmd\":\"context-menu-pick\",\"id\":9,\"item\":113}\n"
    );
    assert_eq!(
        Command::ContextMenuCancel { id: 9 }.line(),
        "{\"cmd\":\"context-menu-cancel\",\"id\":9}\n"
    );
}
