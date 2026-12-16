//! C-CLIPTYPES: every clipboard type between the desktop and the page on Wayland
//! (`desktop_selection.rs`): the marker type and the types each side is offered, and the shell's
//! own reads of `+` while the desktop holds the page's selection. `shell/test/c6_live.py` checks
//! the bridge itself in the nested desktop.

use crate::clipboard::{Desktop, SystemClipboard, Which};
use crate::desktop_selection::{
    is_marker, is_own, is_own_marker, mimes_for_desktop, mimes_for_desktop_with, mimes_for_page, own_marker, summary, MARKER_PREFIX,
};

fn v(s: &[&str]) -> Vec<String> {
    s.iter().map(|m| m.to_string()).collect()
}

#[test]
fn is_own_finds_only_this_instances_marker() {
    let m = own_marker();
    assert!(m.starts_with(MARKER_PREFIX));
    assert!(is_marker(m));
    assert!(is_marker("application/x-web-shell-own"));
    assert!(is_marker("application/x-web-shell-own-999-deadbeef"));
    assert!(!is_marker("image/png"));

    assert!(is_own(&v(&["text/plain", m])));
    assert!(is_own(&v(&[m])));
    assert!(!is_own(&v(&["text/plain", "image/png"])));
    assert!(!is_own(&[]));
    // Another web instance's marker (or the legacy static one) must NOT be treated as our own.
    assert!(!is_own(&v(&["image/png", "application/x-web-shell-own-other"])));
    assert!(!is_own(&v(&["image/png", "application/x-web-shell-own"])));
}

#[test]
fn mimes_for_desktop_adds_the_marker_once_keeps_order_dedups() {
    let m = own_marker();
    assert_eq!(
        mimes_for_desktop(&v(&["text/html", "text/plain", "text/html"])),
        v(&["text/html", "text/plain", m])
    );
    assert_eq!(mimes_for_desktop(&v(&["image/png", m])), v(&["image/png", m]));
    assert_eq!(mimes_for_desktop(&[]), v(&[m]));
}

#[test]
fn mimes_for_page_removes_any_web_instance_marker() {
    let m = own_marker();
    assert_eq!(
        mimes_for_page(&v(&[
            "image/png",
            m,
            "application/x-web-shell-own-other",
            "application/x-web-shell-own",
            "text/plain",
            "image/png",
        ])),
        v(&["image/png", "text/plain"])
    );
    assert_eq!(mimes_for_page(&v(&[m])), Vec::<String>::new());
}

#[test]
fn round_trip_and_cross_instance_clipboard() {
    let page = v(&["image/png", "text/html"]);
    let desktop = mimes_for_desktop(&page);
    assert!(is_own(&desktop));
    assert_eq!(mimes_for_page(&desktop), page);

    // Instance A copies an image; Instance B must accept it and strip A's marker for its page.
    let marker_a = "application/x-web-shell-own-100-aaaa";
    let marker_b = "application/x-web-shell-own-200-bbbb";
    let desktop_from_a = mimes_for_desktop_with(&v(&["image/png"]), marker_a);
    assert!(is_own_marker(&desktop_from_a, marker_a));
    assert!(!is_own_marker(&desktop_from_a, marker_b));
    assert_eq!(mimes_for_page(&desktop_from_a), v(&["image/png"]));
}

#[test]
fn summary_lists_the_first_few() {
    assert_eq!(summary(&[]), "0 types");
    assert_eq!(summary(&v(&["image/png"])), "1 types: image/png");
    assert_eq!(summary(&v(&["a", "b", "c", "d", "e"])), "5 types: a, b, c, d, ...");
}

/// A Desktop whose clipboard thread is gone: any read that reaches it fails.
#[test]
fn own_selection_is_read_from_memory_without_asking_the_desktop() {
    let mut d = Desktop::unconnected();
    assert!(d.read(Which::Clipboard).is_err(), "not own: the desktop is asked (and is gone)");
    d.set_own(Which::Clipboard, Some("page text".into()));
    assert_eq!(d.read(Which::Clipboard), Ok("page text".into()));
    // The other selection still asks the desktop.
    assert!(d.read(Which::Primary).is_err());
    // A page copy without text: the `:` line gets nothing, not a wait for the desktop.
    d.set_own(Which::Primary, Some(String::new()));
    assert_eq!(d.read(Which::Primary), Ok(String::new()));
    // Clones share it (Keys holds one, the bridge another).
    let c = d.clone();
    c.set_own(Which::Clipboard, None);
    assert!(d.read(Which::Clipboard).is_err());
}

#[test]
fn a_write_ends_the_own_selection() {
    let mut d = Desktop::unconnected();
    d.set_own(Which::Clipboard, Some("page text".into()));
    // `:let @+ = @%`: smithay-clipboard's source replaces the page's on the desktop.
    let _ = d.write(Which::Clipboard, "https://example.org/");
    assert_eq!(d.own(Which::Clipboard), None);
}
