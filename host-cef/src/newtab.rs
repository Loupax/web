//! Popups and new-tab requests (C-NOTAB, C-POPUPS; PROTOCOL.md "Popups"). The decisions, as pure
//! functions (unit-tested without CEF):
//!
//! - `popup_action`: what `OnBeforePopup` does with a popup (`window.open`, `target=_blank`), by
//!   disposition and user gesture. The host is the popup blocker (it runs Chromium with
//!   `--disable-popup-blocking`, so every popup reaches it, C4-SPIKE).
//! - `open_url_action`: what `OnOpenURLFromTab` does (a navigation the engine wants in another tab
//!   outside the popup path: real Ctrl/Shift clicks on links; a middle-click never gets here, `MIDDLE_JS` cancels it first).
//! - `BLANK_JS` (C-FOCUSEXISTING): a real plain left-click on a `target=_blank` link never reaches
//!   `OnBeforePopup` either: the renderer cancels it and the shell opens it (`blank-link`).
//! - `focus_existing_popup` (C-FOCUSEXISTING-POPUP): with `set-focus-existing` on, a click's
//!   `window.open` new tab to a URL a page already shows is cancelled and becomes `blank-link` too.
//!
//! The context menu is gone altogether since C-NOMENU: see `HostContextMenuHandler`.

use cef::sys::cef_window_open_disposition_t as D;

/// What the host does with a popup (`OnBeforePopup`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PopupAction {
    /// Let it through: a new page (`tab-created` with `opener`), `window.opener` kept.
    Open,
    /// Cancel it (`window.open` returns null) and report it: `popup-blocked`.
    Block,
    /// Cancel it and load its URL in the page that asked (dispositions that mean "this tab").
    LoadInPlace,
    /// Cancel it and do nothing: no new page, and this page is not navigated either.
    Drop,
    /// C-FOCUSEXISTING-POPUP: cancel it and hand its URL to the shell as `blank-link` (a page
    /// already shows it: `focus_existing_popup`). Never returned by `popup_action`.
    BlankLink,
}

/// What to do with a popup, by disposition (Chromium's) and whether the page had a user gesture
/// (`allowed`: the host's one-shot allow from `popup-open` matches it):
///
/// - NEW_FOREGROUND_TAB (window.open() without features, target=_blank links and forms) and
///   NEW_POPUP (window.open() with window features): a new page with a gesture (or the allow),
///   else blocked. Chromium gives a Ctrl+Shift+click the same disposition and no modifiers, so the
///   host cannot tell it from a target=_blank click here: `CTRL_SHIFT_JS` in the renderer cancels
///   that click before it becomes a navigation.
/// - CURRENT_TAB, UNKNOWN, SINGLETON_TAB: load here.
/// - NEW_BACKGROUND_TAB (Ctrl+click, middle-click), NEW_WINDOW (Shift+click), OFF_THE_RECORD,
///   SAVE_TO_DISK, SWITCH_TO_TAB, IGNORE_ACTION, picture-in-picture, split view: drop (C-NOTAB,
///   DECISIONS.md: "Ctrl/middle-click on links still open nothing").
pub fn popup_action(disposition: D, user_gesture: bool, allowed: bool) -> PopupAction {
    match disposition {
        D::CEF_WOD_NEW_POPUP | D::CEF_WOD_NEW_FOREGROUND_TAB => {
            if user_gesture || allowed {
                PopupAction::Open
            } else {
                PopupAction::Block
            }
        }
        D::CEF_WOD_UNKNOWN | D::CEF_WOD_CURRENT_TAB | D::CEF_WOD_SINGLETON_TAB => PopupAction::LoadInPlace,
        _ => PopupAction::Drop,
    }
}

/// C-FOCUSEXISTING-POPUP (DECISIONS.md 2026-12-04): whether a popup `popup_action` lets through
/// (`Open`) goes to the shell as `blank-link` instead, so `web.buffers.focusExisting` switches to the
/// buffer already showing it. Only with the setting on (`set-focus-existing`), a user gesture, the
/// NEW_FOREGROUND_TAB disposition (`window.open(url)` without window features: Slack's link clicks;
/// NEW_POPUP windows, OAuth and payment, keep their opener), a web or file URL, and a page whose URL
/// or original URL (before redirects) is `url` byte for byte: `open` gives every page's
/// `(url, original)`, called only when the rest holds. Anything else opens as before (`window.opener`
/// and `Referer` kept). CEF always reports `no_javascript_access` 0, so it plays no part.
pub fn focus_existing_popup<I>(disposition: D, user_gesture: bool, focus_existing: bool, url: &str, open: impl FnOnce() -> I) -> bool
where
    I: IntoIterator<Item = (String, Option<String>)>,
{
    focus_existing
        && user_gesture
        && matches!(disposition, D::CEF_WOD_NEW_FOREGROUND_TAB)
        && link_click_url(url).is_some()
        && open().into_iter().any(|(u, o)| u == url || o.as_deref() == Some(url))
}

/// C-FOCUSEXISTING-POPUP step 1: the one log line per popup, written before the host decides:
/// `popup from <tab>: url=<url> gesture=<0|1> noopener=<0|1> disposition=<name> action=<action>`.
/// `url` is what CEF gave (possibly empty or `about:blank`); `noopener` is `no_javascript_access`.
pub fn popup_log_line(tab: i32, url: &str, gesture: bool, noopener: bool, disposition: D, action: PopupAction) -> String {
    format!(
        "popup from {tab}: url={url} gesture={} noopener={} disposition={disposition:?} action={action:?}",
        gesture as u8, noopener as u8
    )
}

/// What `OnOpenURLFromTab` does (always cancelled there): load in this page for "this tab" and
/// foreground-tab dispositions, drop the rest (Ctrl/middle/Shift click: C-NOTAB). Only
/// `LoadInPlace` or `Drop`.
pub fn open_url_action(disposition: D) -> PopupAction {
    match disposition {
        D::CEF_WOD_UNKNOWN | D::CEF_WOD_CURRENT_TAB | D::CEF_WOD_SINGLETON_TAB | D::CEF_WOD_NEW_POPUP | D::CEF_WOD_NEW_FOREGROUND_TAB => {
            PopupAction::LoadInPlace
        }
        _ => PopupAction::Drop,
    }
}

/// The window features of a popup as `window.open` takes them (for `popup-blocked` and the re-run
/// of `popup-open`): `popup` when the page asked for a popup window, then the size and position
/// it gave. Sizes are ignored when the popup opens (the shell sizes every page), but the re-run
/// passes them so `window.open` sees the same kind of request.
pub fn features_text(is_popup: bool, x: Option<i32>, y: Option<i32>, width: Option<i32>, height: Option<i32>) -> String {
    let mut parts = Vec::new();
    if is_popup {
        parts.push("popup".to_string());
    }
    for (name, v) in [("left", x), ("top", y), ("width", width), ("height", height)] {
        if let Some(v) = v {
            parts.push(format!("{name}={v}"));
        }
    }
    parts.join(",")
}

/// The script `popup-open` runs in the frame that asked: the page's own `window.open` with the
/// recorded URL, name and features (JSON strings, so any text is safe in a script).
pub fn reopen_js(url: &str, name: &str, features: &str) -> String {
    let s = |t: &str| {
        serde_json::to_string(t)
            .expect("a string serializes")
            .replace('\u{2028}', "\\u2028")
            .replace('\u{2029}', "\\u2029")
    };
    format!("window.open({}, {}, {});", s(url), s(name), s(features))
}

/// Whether the URL of a popup matches the one recorded for the one-shot allow: equal, or both
/// "no URL" (`window.open()` reaches the host as `""` or `about:blank`).
pub fn same_popup_url(recorded: &str, now: &str) -> bool {
    let blank = |u: &str| u.is_empty() || u == "about:blank";
    recorded == now || (blank(recorded) && blank(now))
}

/// Run in every page's main world by the renderer (renderer.rs): a click with Ctrl and
/// Shift held on a link is cancelled (default action only; the page's handlers still
/// run), since Chromium would open it in a new foreground tab, which the host cannot
/// tell from a target=_blank click.
pub const CTRL_SHIFT_JS: &str = "addEventListener('click',function(e){if(e.ctrlKey&&e.shiftKey&&e.target&&e.target.closest&&e.target.closest('a[href],area[href]'))e.preventDefault();},true);";

/// C-MIDCLICK: the name of the function the renderer hands the script below (set on `window`, taken
/// into the script's closure and deleted before any page script runs, so pages never see it).
pub const MIDDLE_FN: &str = "__webHostMiddleClick";

/// Run in every page's main world by the renderer, after it has put the function `MIDDLE_FN` on
/// `window`: a middle-click (an `auxclick` with `button` 1: Ctrl+click is a `click` with button 0,
/// so the DOM tells the two apart where Chromium's NEW_BACKGROUND_TAB disposition cannot) with no
/// modifier on a link (`a[href]`, `area[href]`, SVG `a` too) cancels the click's own navigation and
/// hands the link's absolute URL to the host, which tells the shell (`open-link`; never `blank-link`:
/// a middle-click ignores `web.buffers.focusExisting`). Middle-clicks on
/// anything else are untouched; `javascript:` links are left to Chromium (which drops them).
pub const MIDDLE_JS: &str = "(function(f){delete window.__webHostMiddleClick;addEventListener('auxclick',function(e){if(e.button!==1||e.ctrlKey||e.shiftKey||e.altKey||e.metaKey||!e.target||!e.target.closest)return;var a=e.target.closest('a[href],area[href]');if(!a)return;var u;try{u=new URL(a.getAttribute('href'),document.baseURI).href}catch(x){return}if(/^javascript:/i.test(u))return;e.preventDefault();f(u);},true);})(window.__webHostMiddleClick);";

/// C-FOCUSEXISTING: the name of the function the renderer hands `BLANK_JS` (as `MIDDLE_FN`).
pub const BLANK_FN: &str = "__webHostBlankClick";

/// C-FOCUSEXISTING: run in every page's main world by the renderer, after it has put the function
/// `BLANK_FN` on `window`. A real (`isTrusted`) left-click (`button` 0, no Ctrl/Shift/Alt/Meta) on a
/// link (`a[href]`, `area[href]`, SVG `a` too) whose effective target is `_blank` (its own `target`
/// attribute, else `<base target>`; any case) cancels the click's popup and hands the link's absolute
/// URL to the host, which tells the shell (`blank-link`): the shell opens it in a new buffer or, with
/// `web.buffers.focusExisting`, switches to a buffer already showing it. Enter on a focused link is a
/// trusted `click` too. The listener is on `window` in the bubble phase, so a page handler that called
/// `preventDefault()` wins (one that stopped the event leaves it to Chromium's popup path). Left to
/// Chromium (the popup path, as before): named targets, `download` links, `rel` with the token
/// `opener` (the page wants `window.opener`), and URLs that are not `http:`/`https:`/`file:`.
pub const BLANK_JS: &str = "(function(f){delete window.__webHostBlankClick;addEventListener('click',function(e){if(e.defaultPrevented||!e.isTrusted||e.button!==0||e.ctrlKey||e.shiftKey||e.altKey||e.metaKey||!e.target||!e.target.closest)return;var a=e.target.closest('a[href],area[href]');if(!a)return;var t;if(a.hasAttribute('target'))t=a.getAttribute('target');else{var b=document.querySelector('base[target]');t=b?b.getAttribute('target'):''}if(t.toLowerCase()!=='_blank')return;if(a.hasAttribute('download'))return;if((a.getAttribute('rel')||'').toLowerCase().split(/\\s+/).indexOf('opener')>=0)return;var u;try{u=new URL(a.getAttribute('href'),document.baseURI).href}catch(x){return}if(!/^(https?|file):/i.test(u))return;e.preventDefault();f(u);},false);})(window.__webHostBlankClick);";

/// What the host accepts from the renderer's middle-click and `_blank` click messages (a compromised
/// renderer could send anything): the URL when it is `http:`, `https:` or `file:`, else None.
pub fn link_click_url(url: &str) -> Option<String> {
    let l = url.to_ascii_lowercase();
    ["http://", "https://", "file://"]
        .iter()
        .any(|p| l.starts_with(p))
        .then(|| url.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn popup_log_line_format() {
        assert_eq!(
            popup_log_line(
                8,
                "https://a.slack.com/x",
                true,
                false,
                D::CEF_WOD_NEW_FOREGROUND_TAB,
                PopupAction::Open
            ),
            "popup from 8: url=https://a.slack.com/x gesture=1 noopener=0 disposition=CEF_WOD_NEW_FOREGROUND_TAB action=Open"
        );
        assert_eq!(
            popup_log_line(3, "", false, true, D::CEF_WOD_NEW_POPUP, PopupAction::Block),
            "popup from 3: url= gesture=0 noopener=1 disposition=CEF_WOD_NEW_POPUP action=Block"
        );
    }

    #[test]
    fn middle_js_takes_only_an_unmodified_middle_button_on_a_link() {
        assert!(MIDDLE_JS.contains("'auxclick'"));
        assert!(MIDDLE_JS.contains("e.button!==1"));
        for m in ["ctrlKey", "shiftKey", "altKey", "metaKey"] {
            assert!(MIDDLE_JS.contains(&format!("e.{m}")), "{m}");
        }
        assert!(MIDDLE_JS.contains("closest('a[href],area[href]')"));
        assert!(MIDDLE_JS.contains("preventDefault"));
        assert!(!MIDDLE_JS.contains("stopPropagation"));
        // The function is taken into the closure and removed from window up front.
        assert!(MIDDLE_JS.starts_with("(function(f){delete window.__webHostMiddleClick;"));
        assert!(MIDDLE_JS.contains(MIDDLE_FN));
        // Ctrl+click stays a `click`: nothing here listens to it.
        assert!(!MIDDLE_JS.contains("'click'"));
    }

    #[test]
    fn blank_js_takes_only_a_trusted_unmodified_left_click_on_a_blank_link() {
        // One listener, `click` in the bubble phase (so a page's preventDefault wins).
        assert!(BLANK_JS.contains("addEventListener('click',function(e){"));
        assert!(BLANK_JS.contains("},false);"));
        assert!(!BLANK_JS.contains("'auxclick'"));
        assert!(BLANK_JS.contains("if(e.defaultPrevented||!e.isTrusted||e.button!==0||"));
        for m in ["ctrlKey", "shiftKey", "altKey", "metaKey"] {
            assert!(BLANK_JS.contains(&format!("||e.{m}||")), "{m}");
        }
        assert!(BLANK_JS.contains("closest('a[href],area[href]')"));
        // The effective target: the link's own attribute (even empty), else <base target>; `_blank` in any case.
        assert!(BLANK_JS.contains("if(a.hasAttribute('target'))t=a.getAttribute('target');"));
        assert!(BLANK_JS.contains("document.querySelector('base[target]')"));
        assert!(BLANK_JS.contains("if(t.toLowerCase()!=='_blank')return;"));
        // Left to Chromium: download links and a rel with the token `opener`.
        assert!(BLANK_JS.contains("if(a.hasAttribute('download'))return;"));
        assert!(BLANK_JS.contains("(a.getAttribute('rel')||'').toLowerCase().split(/\\s+/).indexOf('opener')>=0)return;"));
        // The absolute URL, web or file schemes only; only then is the popup cancelled and the host told.
        assert!(BLANK_JS.contains("u=new URL(a.getAttribute('href'),document.baseURI).href"));
        assert!(BLANK_JS.contains("if(!/^(https?|file):/i.test(u))return;e.preventDefault();f(u);"));
        assert!(!BLANK_JS.contains("stopPropagation"));
        // The function is taken into the closure and removed from window up front.
        assert!(BLANK_JS.starts_with("(function(f){delete window.__webHostBlankClick;"));
        assert!(BLANK_JS.ends_with(&format!("(window.{BLANK_FN});")));
    }

    #[test]
    fn link_click_urls_are_web_or_file() {
        assert_eq!(link_click_url("https://a.test/x?y#z").as_deref(), Some("https://a.test/x?y#z"));
        assert_eq!(link_click_url("HTTP://a.test/").as_deref(), Some("HTTP://a.test/"));
        assert_eq!(link_click_url("file:///tmp/a.html").as_deref(), Some("file:///tmp/a.html"));
        for bad in [
            "",
            "javascript:alert(1)",
            "data:text/html,x",
            "about:blank",
            "chrome://gpu",
            "/relative",
            "mailto:a@b.test",
        ] {
            assert_eq!(link_click_url(bad), None, "{bad}");
        }
    }

    fn pages() -> Vec<(String, Option<String>)> {
        vec![
            ("https://a.test/one".into(), None),
            ("https://b.test/final".into(), Some("https://b.test/redirect".into())),
        ]
    }

    const ALL: [D; 13] = [
        D::CEF_WOD_UNKNOWN,
        D::CEF_WOD_CURRENT_TAB,
        D::CEF_WOD_SINGLETON_TAB,
        D::CEF_WOD_NEW_FOREGROUND_TAB,
        D::CEF_WOD_NEW_BACKGROUND_TAB,
        D::CEF_WOD_NEW_POPUP,
        D::CEF_WOD_NEW_WINDOW,
        D::CEF_WOD_SAVE_TO_DISK,
        D::CEF_WOD_OFF_THE_RECORD,
        D::CEF_WOD_IGNORE_ACTION,
        D::CEF_WOD_SWITCH_TO_TAB,
        D::CEF_WOD_NEW_PICTURE_IN_PICTURE,
        D::CEF_WOD_NEW_SPLIT_VIEW,
    ];

    #[test]
    fn focus_existing_takes_a_gesture_new_tab_to_an_open_url() {
        let fg = D::CEF_WOD_NEW_FOREGROUND_TAB;
        // The URL a page shows, and the URL a page was requested as before a redirect.
        assert!(focus_existing_popup(fg, true, true, "https://a.test/one", pages));
        assert!(focus_existing_popup(fg, true, true, "https://b.test/redirect", pages));
        assert!(focus_existing_popup(fg, true, true, "https://b.test/final", pages));
        // No page has it (exact match only: a fragment, a trailing slash, another case differ).
        for u in [
            "https://a.test/one#x",
            "https://a.test/one/",
            "https://A.test/one",
            "https://c.test/",
            "",
        ] {
            assert!(!focus_existing_popup(fg, true, true, u, pages), "{u}");
        }
        // Only web and file URLs, even when a page shows it.
        let blank = || vec![("about:blank".to_string(), None)];
        assert!(!focus_existing_popup(fg, true, true, "about:blank", blank));
        let js = || vec![("javascript:alert(1)".to_string(), None)];
        assert!(!focus_existing_popup(fg, true, true, "javascript:alert(1)", js));
        let file = || vec![("file:///tmp/a.html".to_string(), None)];
        assert!(focus_existing_popup(fg, true, true, "file:///tmp/a.html", file));
    }

    #[test]
    fn focus_existing_leaves_everything_else_alone() {
        let url = "https://a.test/one";
        for d in ALL {
            for gesture in [false, true] {
                for on in [false, true] {
                    let want = on && gesture && d == D::CEF_WOD_NEW_FOREGROUND_TAB;
                    assert_eq!(
                        focus_existing_popup(d, gesture, on, url, pages),
                        want,
                        "{d:?} gesture {gesture} setting {on}"
                    );
                    // No match: never.
                    assert!(!focus_existing_popup(d, gesture, on, "https://c.test/", pages), "{d:?}");
                }
            }
        }
        // NEW_POPUP (window.open with features: OAuth, payment) keeps its opener even on a match.
        assert!(!focus_existing_popup(D::CEF_WOD_NEW_POPUP, true, true, url, pages));
    }

    #[test]
    fn focus_existing_lists_the_pages_only_when_it_has_to() {
        let called = std::cell::Cell::new(0);
        let open = || {
            called.set(called.get() + 1);
            pages()
        };
        assert!(!focus_existing_popup(
            D::CEF_WOD_NEW_FOREGROUND_TAB,
            true,
            false,
            "https://a.test/one",
            open
        ));
        assert!(!focus_existing_popup(D::CEF_WOD_NEW_POPUP, true, true, "https://a.test/one", open));
        assert!(!focus_existing_popup(
            D::CEF_WOD_NEW_FOREGROUND_TAB,
            false,
            true,
            "https://a.test/one",
            open
        ));
        assert_eq!(called.get(), 0);
        assert!(focus_existing_popup(
            D::CEF_WOD_NEW_FOREGROUND_TAB,
            true,
            true,
            "https://a.test/one",
            open
        ));
        assert_eq!(called.get(), 1);
    }

    #[test]
    fn popup_log_line_names_the_blank_link_action() {
        assert!(popup_log_line(
            8,
            "https://a.test/one",
            true,
            false,
            D::CEF_WOD_NEW_FOREGROUND_TAB,
            PopupAction::BlankLink
        )
        .ends_with("disposition=CEF_WOD_NEW_FOREGROUND_TAB action=BlankLink"));
    }

    #[test]
    fn middle_and_ctrl_click_dispositions_stay_dropped() {
        // Chromium reports both as NEW_BACKGROUND_TAB; the host cannot tell them apart there, so a middle-click
        // is cancelled in the renderer (MIDDLE_JS) and this path keeps dropping what is left.
        assert_eq!(open_url_action(D::CEF_WOD_NEW_BACKGROUND_TAB), PopupAction::Drop);
        assert_eq!(popup_action(D::CEF_WOD_NEW_BACKGROUND_TAB, true, false), PopupAction::Drop);
    }

    #[test]
    fn script_popups_with_a_gesture_open_a_page() {
        for d in [D::CEF_WOD_NEW_POPUP, D::CEF_WOD_NEW_FOREGROUND_TAB] {
            assert_eq!(popup_action(d, true, false), PopupAction::Open, "{d:?}");
        }
    }

    #[test]
    fn script_popups_without_a_gesture_are_blocked_unless_allowed() {
        for d in [D::CEF_WOD_NEW_POPUP, D::CEF_WOD_NEW_FOREGROUND_TAB] {
            assert_eq!(popup_action(d, false, false), PopupAction::Block, "{d:?}");
            assert_eq!(popup_action(d, false, true), PopupAction::Open, "{d:?} with popup-open's allow");
        }
    }

    #[test]
    fn this_tab_loads_in_place() {
        for d in [D::CEF_WOD_UNKNOWN, D::CEF_WOD_CURRENT_TAB, D::CEF_WOD_SINGLETON_TAB] {
            assert_eq!(popup_action(d, true, false), PopupAction::LoadInPlace, "{d:?}");
            assert_eq!(popup_action(d, false, false), PopupAction::LoadInPlace, "{d:?}");
        }
    }

    #[test]
    fn user_new_tab_gestures_drop() {
        // Ctrl+click, middle-click: background tab. Shift+click: new window. With a gesture too.
        for g in [true, false] {
            assert_eq!(popup_action(D::CEF_WOD_NEW_BACKGROUND_TAB, g, false), PopupAction::Drop);
            assert_eq!(popup_action(D::CEF_WOD_NEW_WINDOW, g, true), PopupAction::Drop);
            assert_eq!(open_url_action(D::CEF_WOD_NEW_BACKGROUND_TAB), PopupAction::Drop);
            assert_eq!(open_url_action(D::CEF_WOD_NEW_WINDOW), PopupAction::Drop);
        }
    }

    #[test]
    fn everything_else_drops() {
        for d in [
            D::CEF_WOD_OFF_THE_RECORD,
            D::CEF_WOD_SAVE_TO_DISK,
            D::CEF_WOD_SWITCH_TO_TAB,
            D::CEF_WOD_IGNORE_ACTION,
            D::CEF_WOD_NEW_PICTURE_IN_PICTURE,
            D::CEF_WOD_NEW_SPLIT_VIEW,
        ] {
            assert_eq!(popup_action(d, true, true), PopupAction::Drop, "{d:?}");
            assert_eq!(open_url_action(d), PopupAction::Drop, "{d:?}");
        }
    }

    #[test]
    fn open_url_from_tab_keeps_loading_in_place() {
        for d in [
            D::CEF_WOD_UNKNOWN,
            D::CEF_WOD_CURRENT_TAB,
            D::CEF_WOD_SINGLETON_TAB,
            D::CEF_WOD_NEW_POPUP,
            D::CEF_WOD_NEW_FOREGROUND_TAB,
        ] {
            assert_eq!(open_url_action(d), PopupAction::LoadInPlace, "{d:?}");
        }
    }

    #[test]
    fn features_are_rebuilt() {
        assert_eq!(features_text(false, None, None, None, None), "");
        assert_eq!(features_text(true, None, None, Some(400), Some(300)), "popup,width=400,height=300");
        assert_eq!(features_text(false, Some(5), Some(6), None, None), "left=5,top=6");
    }

    #[test]
    fn reopen_js_quotes_everything() {
        assert_eq!(
            reopen_js("https://a.test/x?\"y", "kid", "popup"),
            r#"window.open("https://a.test/x?\"y", "kid", "popup");"#
        );
        let js = reopen_js("a\u{2028}b", "</script>", "");
        assert!(!js.contains('\u{2028}'));
        assert!(js.contains(r#""</script>""#));
    }

    #[test]
    fn no_url_matches_about_blank() {
        assert!(same_popup_url("https://a.test/", "https://a.test/"));
        assert!(same_popup_url("", "about:blank"));
        assert!(same_popup_url("about:blank", ""));
        assert!(!same_popup_url("https://a.test/", "https://b.test/"));
        assert!(!same_popup_url("", "https://b.test/"));
    }

    #[test]
    fn ctrl_shift_js_is_one_listener() {
        assert!(CTRL_SHIFT_JS.contains("ctrlKey&&e.shiftKey"));
        assert!(CTRL_SHIFT_JS.contains("preventDefault"));
        assert!(!CTRL_SHIFT_JS.contains("stopPropagation"));
    }
}
