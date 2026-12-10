//! C-INPUT-BLUR: field-entered INPUT returns to NORMAL on blur / cross-document navigation, while
//! explicit `i` stays sticky passthrough, Tab / Shift-Tab across non-editable form controls stays
//! in INPUT (`FormTab`), and `Esc Esc` returns to NORMAL without blurring the field.

use std::time::{Duration, Instant};

use smithay::input::keyboard::Keysym;

use crate::buffers::TabCreated;
use crate::config::{BLUR_RETURN_MS, CLICK_FOCUS_MS, TAB_FOCUS_MS};
use crate::keys::*;
use crate::protocol::{Command, FieldWhich};

fn ms(t0: Instant, n: u64) -> Instant {
    t0 + Duration::from_millis(n)
}

/// Buffer 1 on page 1, NORMAL, no effects.
fn keys() -> Keys {
    let mut k = Keys::new(None, String::new(), None);
    assert_eq!(k.buffers.tab_created(1, None), TabCreated::Buffer(1));
    assert_eq!(k.key_mode, KeyMode::Normal);
    k
}

fn tap(k: &mut Keys, key: KeyInput, t: Instant) -> (bool, bool) {
    (k.key(key.sym.raw(), true, &key, t), k.key(key.sym.raw(), false, &key, t))
}

fn effects(k: &mut Keys) -> Vec<Effect> {
    std::mem::take(&mut k.effects)
}

fn esc_esc(k: &mut Keys, t: Instant) {
    tap(k, KeyInput::sym(Keysym::Escape), t);
    tap(k, KeyInput::sym(Keysym::Escape), t);
    assert_eq!(k.key_mode, KeyMode::Normal);
}

#[test]
fn blur_after_click_returns_field_input_to_normal_immediately() {
    let t0 = Instant::now();
    let mut k = keys();
    assert_eq!(k.editable_focused(1, true, ms(t0, 10)), FocusOutcome::Input);
    assert_eq!((k.key_mode, k.input_state), (KeyMode::Input, InputState::Field));
    assert!(k.buffers.current().editable);

    // Clicking outside while in Field records input_click_at; the blur returns to NORMAL at once.
    assert!(!k.page_clicked(ms(t0, 100)));
    assert_eq!(k.editable_blurred(1, ms(t0, 105)), BlurOutcome::Normal);
    assert_eq!(k.key_mode, KeyMode::Normal);
    assert!(!k.buffers.current().editable);
    assert_eq!(k.map_wait(ms(t0, 105)), None, "no debounce timer on click blur");
}

#[test]
fn non_click_blur_debounces_then_returns_to_normal() {
    let t0 = Instant::now();
    let mut k = keys();
    assert_eq!(k.editable_focused(1, true, ms(t0, 10)), FocusOutcome::Input);

    // SPA submit / JS blur (no click, no Tab): enters BlurWait for BLUR_RETURN_MS.
    assert_eq!(k.editable_blurred(1, ms(t0, 50)), BlurOutcome::BlurWait);
    assert_eq!(k.key_mode, KeyMode::Input);
    assert_eq!(k.map_wait(ms(t0, 50)), Some(Duration::from_millis(BLUR_RETURN_MS)));

    // Just before deadline: still INPUT.
    assert_eq!(k.map_tick(ms(t0, 50 + BLUR_RETURN_MS - 1)), Some(Duration::from_millis(1)));
    assert_eq!(k.key_mode, KeyMode::Input);

    // At deadline: returns to NORMAL.
    assert_eq!(k.map_tick(ms(t0, 50 + BLUR_RETURN_MS)), None);
    assert_eq!(k.key_mode, KeyMode::Normal);
}

#[test]
fn blur_wait_cancelled_by_refocus_within_debounce() {
    let t0 = Instant::now();
    let mut k = keys();
    assert_eq!(k.editable_focused(1, true, ms(t0, 10)), FocusOutcome::Input);
    assert_eq!(k.editable_blurred(1, ms(t0, 50)), BlurOutcome::BlurWait);
    assert!(matches!(k.input_state, InputState::BlurWait(_)));

    // SPA remounts and refocuses the input before BLUR_RETURN_MS expires.
    assert_eq!(
        k.editable_focused(1, false, ms(t0, 50 + BLUR_RETURN_MS / 2)),
        FocusOutcome::AlreadyInput
    );
    assert_eq!((k.key_mode, k.input_state), (KeyMode::Input, InputState::Field));
    assert_eq!(k.map_wait(ms(t0, 50 + BLUR_RETURN_MS / 2)), None);

    // Later timer tick does not drop INPUT.
    assert_eq!(k.map_tick(ms(t0, 500)), None);
    assert_eq!(k.key_mode, KeyMode::Input);
}

#[test]
fn blur_wait_expired_flushes_on_key_press_without_timer_tick() {
    let t0 = Instant::now();
    let mut k = keys();
    assert_eq!(k.editable_focused(1, true, ms(t0, 10)), FocusOutcome::Input);
    assert_eq!(k.editable_blurred(1, ms(t0, 50)), BlurOutcome::BlurWait);
    effects(&mut k);

    // Pressing `j` after the deadline flushes BlurWait to NORMAL and scrolls instead of forwarding `j`.
    let (to_page, _) = tap(&mut k, KeyInput::ch('j'), ms(t0, 50 + BLUR_RETURN_MS));
    assert!(!to_page, "j is handled in NORMAL, not forwarded to the page");
    assert_eq!(k.key_mode, KeyMode::Normal);
    assert!(matches!(effects(&mut k).as_slice(), [Effect::KeyDown(_), Effect::KeyUp(_)]));
}

#[test]
fn tab_and_shift_tab_to_non_editable_keeps_input_in_form_tab() {
    let t0 = Instant::now();
    for tab_key in [
        KeyInput::sym(Keysym::Tab),
        KeyInput {
            shift: true,
            ..KeyInput::sym(Keysym::ISO_Left_Tab)
        },
    ] {
        let mut k = keys();
        assert_eq!(k.editable_focused(1, true, ms(t0, 10)), FocusOutcome::Input);
        // Tab moves focus to a checkbox / select / button.
        assert_eq!(tap(&mut k, tab_key, ms(t0, 20)), (true, true));
        assert_eq!(k.editable_blurred(1, ms(t0, 20 + TAB_FOCUS_MS)), BlurOutcome::FormTab);
        assert_eq!((k.key_mode, k.input_state), (KeyMode::Input, InputState::FormTab));
        assert_eq!(k.map_wait(ms(t0, 20 + TAB_FOCUS_MS)), None);

        // Space toggles the checkbox and stays in FormTab.
        assert_eq!(tap(&mut k, KeyInput::ch(' '), ms(t0, 400)), (true, true));
        assert_eq!((k.key_mode, k.input_state), (KeyMode::Input, InputState::FormTab));

        // Tabbing onto the next <input> returns to Field.
        assert_eq!(tap(&mut k, KeyInput::sym(Keysym::Tab), ms(t0, 450)), (true, true));
        assert_eq!(k.editable_focused(1, false, ms(t0, 460)), FocusOutcome::AlreadyInput);
        assert_eq!((k.key_mode, k.input_state), (KeyMode::Input, InputState::Field));
    }
}

#[test]
fn page_click_in_form_tab_returns_to_normal_and_reenters_on_field_or_popup() {
    let t0 = Instant::now();
    let mut k = keys();
    assert_eq!(k.editable_focused(1, true, ms(t0, 10)), FocusOutcome::Input);
    tap(&mut k, KeyInput::sym(Keysym::Tab), ms(t0, 20));
    assert_eq!(k.editable_blurred(1, ms(t0, 25)), BlurOutcome::FormTab);

    // Clicking empty page space leaves FormTab immediately.
    assert!(k.page_clicked(ms(t0, 100)));
    assert_eq!(k.key_mode, KeyMode::Normal);

    // Clicking into another <input> from FormTab: page_clicked drops to NORMAL, then T29 enters Field.
    assert_eq!(k.editable_focused(1, true, ms(t0, 105)), FocusOutcome::Input);
    assert_eq!((k.key_mode, k.input_state), (KeyMode::Input, InputState::Field));

    // Clicking a <select> from FormTab: page_clicked drops to NORMAL, popup_opened enters Popup.
    tap(&mut k, KeyInput::sym(Keysym::Tab), ms(t0, 120));
    assert_eq!(k.editable_blurred(1, ms(t0, 125)), BlurOutcome::FormTab);
    assert!(k.page_clicked(ms(t0, 200)));
    assert_eq!(k.key_mode, KeyMode::Normal);
    k.popup_opened(true);
    assert_eq!((k.key_mode, k.input_state), (KeyMode::Input, InputState::Popup));
    k.popup_closed();
    assert_eq!(k.key_mode, KeyMode::Normal);
}

#[test]
fn cross_document_load_returns_field_form_tab_and_blur_wait_to_normal_but_keeps_sticky() {
    let t0 = Instant::now();

    // Field -> NORMAL.
    let mut k = keys();
    assert_eq!(k.editable_focused(1, true, ms(t0, 10)), FocusOutcome::Input);
    k.navigated();
    assert_eq!(k.key_mode, KeyMode::Normal);
    assert!(!k.buffers.current().editable);

    // BlurWait -> NORMAL (timer cleared).
    let mut k = keys();
    assert_eq!(k.editable_focused(1, true, ms(t0, 10)), FocusOutcome::Input);
    assert_eq!(k.editable_blurred(1, ms(t0, 20)), BlurOutcome::BlurWait);
    k.navigated();
    assert_eq!(k.key_mode, KeyMode::Normal);
    assert_eq!(k.map_wait(ms(t0, 25)), None);

    // FormTab -> NORMAL.
    let mut k = keys();
    assert_eq!(k.editable_focused(1, true, ms(t0, 10)), FocusOutcome::Input);
    tap(&mut k, KeyInput::sym(Keysym::Tab), ms(t0, 20));
    assert_eq!(k.editable_blurred(1, ms(t0, 25)), BlurOutcome::FormTab);
    k.navigated();
    assert_eq!(k.key_mode, KeyMode::Normal);

    // Explicit `i` (Sticky) stays INPUT across navigation.
    let mut k = keys();
    tap(&mut k, KeyInput::ch('i'), ms(t0, 10));
    assert_eq!((k.key_mode, k.input_state), (KeyMode::Input, InputState::Sticky));
    k.navigated();
    assert_eq!((k.key_mode, k.input_state), (KeyMode::Input, InputState::Sticky));
}

#[test]
fn explicit_i_without_field_stays_sticky_through_focus_blur_and_click() {
    let t0 = Instant::now();
    let mut k = keys();
    tap(&mut k, KeyInput::ch('i'), ms(t0, 10));
    assert_eq!((k.key_mode, k.input_state), (KeyMode::Input, InputState::Sticky));

    // Clicking a field and blurring it never downgrades Sticky to Field.
    assert_eq!(k.editable_focused(1, true, ms(t0, 20)), FocusOutcome::AlreadyInput);
    assert_eq!(k.input_state, InputState::Sticky);
    assert!(!k.page_clicked(ms(t0, 50)));
    assert_eq!(k.editable_blurred(1, ms(t0, 55)), BlurOutcome::Unchanged);
    assert_eq!((k.key_mode, k.input_state), (KeyMode::Input, InputState::Sticky));

    // Only Esc Esc leaves Sticky.
    esc_esc(&mut k, ms(t0, 100));
    assert_eq!(k.key_mode, KeyMode::Normal);
}

#[test]
fn i_restoring_parked_field_is_field_entered() {
    let t0 = Instant::now();
    let mut k = keys();
    assert_eq!(k.editable_focused(1, false, t0), FocusOutcome::Parked);
    effects(&mut k);

    tap(&mut k, KeyInput::ch('i'), ms(t0, 50));
    assert_eq!((k.key_mode, k.input_state), (KeyMode::Input, InputState::Field));
    assert_eq!(effects(&mut k), vec![Effect::Send(Command::FocusField { which: FieldWhich::Last })]);
    assert_eq!(k.editable_focused(1, false, ms(t0, 60)), FocusOutcome::AlreadyInput);

    // Clicking outside or navigating returns to NORMAL.
    assert!(!k.page_clicked(ms(t0, 100)));
    assert_eq!(k.editable_blurred(1, ms(t0, 105)), BlurOutcome::Normal);
    assert_eq!(k.key_mode, KeyMode::Normal);
}

#[test]
fn i_reentering_still_focused_field_after_esc_esc_is_field_entered() {
    let t0 = Instant::now();
    let mut k = keys();
    assert_eq!(k.editable_focused(1, true, ms(t0, 10)), FocusOutcome::Input);
    effects(&mut k);

    // Esc Esc returns to NORMAL without blurring the field.
    esc_esc(&mut k, ms(t0, 50));
    assert!(effects(&mut k).is_empty(), "Esc Esc must not send BlurField");
    assert!(k.buffers.current().editable, "field is still focused");

    // `i` re-enters Field (not Sticky), so later blur returns to NORMAL.
    tap(&mut k, KeyInput::ch('i'), ms(t0, 100));
    assert_eq!((k.key_mode, k.input_state), (KeyMode::Input, InputState::Field));
    assert!(effects(&mut k).is_empty(), "field already focused: no FocusField");

    assert!(!k.page_clicked(ms(t0, 150)));
    assert_eq!(k.editable_blurred(1, ms(t0, 155)), BlurOutcome::Normal);
    assert_eq!(k.key_mode, KeyMode::Normal);
    assert!(!k.buffers.current().editable);
}

#[test]
fn reclicking_already_focused_field_after_esc_esc_enters_field_input() {
    let t0 = Instant::now();
    let mut k = keys();
    assert_eq!(k.editable_focused(1, true, ms(t0, 10)), FocusOutcome::Input);
    esc_esc(&mut k, ms(t0, 50));
    assert!(k.buffers.current().editable);

    // Re-clicking the same field (host-cef field.js mousedown emits editable-focused true).
    assert_eq!(k.editable_focused(1, true, ms(t0, 100)), FocusOutcome::Input);
    assert_eq!((k.key_mode, k.input_state), (KeyMode::Input, InputState::Field));
}

#[test]
fn gi_enters_field_input_and_returns_on_blur() {
    let t0 = Instant::now();
    let mut k = keys();
    tap(&mut k, KeyInput::ch('g'), t0);
    tap(&mut k, KeyInput::ch('i'), t0);
    effects(&mut k);
    // Field already had focus: no `editable-focused true`, only `field-result last true`.
    k.field_result(1, "last", true);
    assert_eq!((k.key_mode, k.input_state), (KeyMode::Input, InputState::Field));
    assert!(k.buffers.current().editable);

    assert!(!k.page_clicked(ms(t0, 100)));
    assert_eq!(k.editable_blurred(1, ms(t0, 105)), BlurOutcome::Normal);
    assert_eq!(k.key_mode, KeyMode::Normal);
}

#[test]
fn typing_clears_input_click_so_later_spa_blur_uses_debounce() {
    let t0 = Instant::now();
    let mut k = keys();
    assert_eq!(k.editable_focused(1, true, ms(t0, 10)), FocusOutcome::Input);
    // Click inside the field to place the caret, then type a letter.
    assert!(!k.page_clicked(ms(t0, 50)));
    tap(&mut k, KeyInput::ch('a'), ms(t0, 60));

    // A quick SPA blur+refocus within CLICK_FOCUS_MS of the click is debounced, not instant NORMAL.
    assert_eq!(k.editable_blurred(1, ms(t0, 70)), BlurOutcome::BlurWait);
    assert_eq!(k.key_mode, KeyMode::Input);
    assert_eq!(k.editable_focused(1, false, ms(t0, 90)), FocusOutcome::AlreadyInput);
    assert_eq!((k.key_mode, k.input_state), (KeyMode::Input, InputState::Field));
}

#[test]
fn background_buffer_blur_clears_its_editable_without_changing_mode() {
    let t0 = Instant::now();
    let mut k = keys();
    assert_eq!(k.editable_focused(1, true, ms(t0, 10)), FocusOutcome::Input);
    assert!(k.buffers.get(1).unwrap().editable);

    k.open_buffer("https://b.test/");
    assert_eq!(k.buffers.tab_created(2, Some(1)), TabCreated::Buffer(2));
    k.set_key_mode(KeyMode::Normal);
    assert_eq!(k.editable_focused(2, true, ms(t0, 100)), FocusOutcome::Input);

    // Buffer 1 blurs in the background: clears buffer 1's flag, leaves buffer 2 in Field INPUT.
    assert_eq!(k.editable_blurred(1, ms(t0, 150)), BlurOutcome::Unchanged);
    assert!(!k.buffers.get(1).unwrap().editable);
    assert_eq!((k.key_mode, k.input_state), (KeyMode::Input, InputState::Field));
    assert_eq!(k.editable_blurred(99, ms(t0, 160)), BlurOutcome::Ignored);
}

#[test]
fn popup_upgraded_to_field_returns_to_normal_on_later_blur() {
    let t0 = Instant::now();
    let mut k = keys();
    k.popup_opened(true);
    assert_eq!((k.key_mode, k.input_state), (KeyMode::Input, InputState::Popup));
    assert_eq!(k.editable_focused(1, true, ms(t0, 10)), FocusOutcome::AlreadyInput);
    assert_eq!(k.input_state, InputState::Field);
    k.popup_closed();
    assert_eq!((k.key_mode, k.input_state), (KeyMode::Input, InputState::Field));

    assert!(!k.page_clicked(ms(t0, 50)));
    assert_eq!(k.editable_blurred(1, ms(t0, 55)), BlurOutcome::Normal);
    assert_eq!(k.key_mode, KeyMode::Normal);
}

#[test]
fn blur_in_normal_clears_editable_and_tab_window_expires() {
    let t0 = Instant::now();
    let mut k = keys();
    assert_eq!(k.editable_focused(1, true, ms(t0, 10)), FocusOutcome::Input);
    esc_esc(&mut k, ms(t0, 20));
    assert!(k.buffers.current().editable);
    assert_eq!(k.editable_blurred(1, ms(t0, 30)), BlurOutcome::Unchanged);
    assert!(!k.buffers.current().editable);
    assert_eq!(k.key_mode, KeyMode::Normal);

    // Tab pressed longer than TAB_FOCUS_MS ago does not enter FormTab on a later blur.
    assert_eq!(k.editable_focused(1, true, ms(t0, 100)), FocusOutcome::Input);
    tap(&mut k, KeyInput::sym(Keysym::Tab), ms(t0, 110));
    assert_eq!(k.editable_blurred(1, ms(t0, 110 + TAB_FOCUS_MS + 1)), BlurOutcome::BlurWait);
    // And CLICK_FOCUS_MS expired click does not trigger immediate blur.
    let mut k = keys();
    assert_eq!(k.editable_focused(1, true, ms(t0, 10)), FocusOutcome::Input);
    k.page_clicked(ms(t0, 20));
    assert_eq!(k.editable_blurred(1, ms(t0, 20 + CLICK_FOCUS_MS + 1)), BlurOutcome::BlurWait);
}
