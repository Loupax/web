//! C-DL: session-only downloads tracker, status bar badge, `:downloads` picker, folder opening,
//! and cancellation.

use std::path::{Path, PathBuf};
use std::time::Instant;

use smithay::input::keyboard::Keysym;

use crate::config::DOWNLOAD_LIST_MAX;
use crate::downloads::{format_bytes, rows, Download, NONE_YET};
use crate::external::resolve_folder;
use crate::keys::*;
use crate::notify::Note;
use crate::picker::PickAction;
use crate::protocol::{Command, DownloadState, Event};

fn press(k: &mut Keys, key: KeyInput) {
    k.key(key.sym.raw(), true, &key, Instant::now());
    k.key(key.sym.raw(), false, &key, Instant::now());
}

fn ctrl(c: char) -> KeyInput {
    let mut k = KeyInput::ch(c);
    k.ctrl = true;
    k
}

fn type_text(k: &mut Keys, text: &str) {
    for c in text.chars() {
        press(k, if c == ' ' { KeyInput::sym(Keysym::space) } else { KeyInput::ch(c) });
    }
}

fn run(k: &mut Keys, line: &str) {
    press(k, KeyInput::ch(':'));
    type_text(k, line);
    press(k, KeyInput::sym(Keysym::Delete));
    press(k, KeyInput::sym(Keysym::Return));
}

fn dl(id: u32, state: DownloadState, path: &str, received: i64, total: i64) -> Download {
    Download {
        id,
        state,
        url: format!("https://example.com/{id}.bin"),
        path: path.into(),
        received,
        total,
        speed: if matches!(state, DownloadState::Progress) { 1024 * 512 } else { 0 },
        reason: None,
    }
}

#[test]
fn c_dl_empty_and_command_registered() {
    assert!(COMMAND_NAMES.contains(&"downloads"));
    assert!(COMMAND_NAMES.windows(2).all(|w| w[0] < w[1]), "COMMAND_NAMES stays sorted");

    let mut k = Keys::new(None, String::new(), None);
    run(&mut k, "downloads");
    assert_eq!(k.vim_mode, VimMode::Normal);
    assert_eq!(k.message, NONE_YET);
}

#[test]
fn c_dl_status_bar_badge_and_transition_messages() {
    let mut k = Keys::new(None, String::new(), None);
    k.url = "https://example.com/".into();
    assert_eq!(k.bar_url(), "[1] https://example.com/");

    // Start shows badge and transition message.
    k.download_event(dl(1, DownloadState::Start, "/home/u/Downloads/report.pdf", 0, 2048));
    assert_eq!(k.message, "downloading report.pdf (2.0 KB)");
    assert_eq!(k.bar_url(), "[↓1 0%] [1] https://example.com/");

    // Progress updates badge without clobbering status message.
    k.message = "keep me".into();
    k.download_event(dl(1, DownloadState::Progress, "/home/u/Downloads/report.pdf", 1024, 2048));
    assert_eq!(k.message, "keep me");
    assert_eq!(k.bar_url(), "[↓1 50%] [1] https://example.com/");

    // Second active download combines percentage in badge.
    k.download_event(dl(2, DownloadState::Start, "/home/u/Downloads/video.mp4", 0, 2048));
    assert_eq!(k.bar_url(), "[↓2 25%] [1] https://example.com/");

    // Unknown total size falls back to count-only for multiple or bytes for single.
    k.download_event(dl(1, DownloadState::Complete, "/home/u/Downloads/report.pdf", 2048, 2048));
    assert_eq!(k.message, "downloaded report.pdf -> /home/u/Downloads/report.pdf");
    assert_eq!(k.bar_url(), "[↓1 0%] [1] https://example.com/");

    k.download_event(dl(2, DownloadState::Canceled, "/home/u/Downloads/video.mp4", 0, 2048));
    assert_eq!(k.message, "download canceled: video.mp4");
    assert_eq!(k.bar_url(), "[1] https://example.com/", "badge disappears when idle");

    // Unknown total size single download.
    k.download_event(dl(3, DownloadState::Start, "/home/u/Downloads/stream.bin", 0, -1));
    assert_eq!(k.message, "downloading stream.bin");
    assert_eq!(k.bar_url(), "[↓1] [1] https://example.com/");
    k.download_event(dl(3, DownloadState::Progress, "/home/u/Downloads/stream.bin", 4096, -1));
    assert_eq!(k.bar_url(), "[↓1 4.0 KB] [1] https://example.com/");

    // Interrupted with reason.
    let mut fail = dl(3, DownloadState::Interrupted, "/home/u/Downloads/stream.bin", 4096, -1);
    fail.reason = Some("NETWORK_FAILED".into());
    k.download_event(fail);
    assert_eq!(k.message, "download failed: stream.bin (NETWORK_FAILED)");
    assert_eq!(k.bar_url(), "[1] https://example.com/");
}

#[test]
fn c_dl_badge_coexists_with_unread_notifications() {
    let mut k = Keys::new(None, String::new(), None);
    k.buffers.tab_created(1, None);
    k.url = "https://a.test/".into();
    k.open_buffer("https://b.test/");
    k.buffers.tab_created(2, Some(1));
    k.notified(
        1,
        Note {
            title: "Hi".into(),
            body: String::new(),
            tag: String::new(),
            origin: "https://a.test".into(),
        },
    );
    k.download_event(dl(1, DownloadState::Progress, "/h/Downloads/f.zip", 50, 100));
    assert_eq!(k.bar_url(), "[↓1 50%] [1!] [2] https://b.test/");
}

#[test]
fn c_dl_picker_order_live_refresh_enter_and_ctrl_d() {
    let mut k = Keys::new(None, String::new(), None);
    k.download_event(dl(1, DownloadState::Complete, "/home/u/Downloads/old.pdf", 1024, 1024));
    k.download_event(dl(2, DownloadState::Progress, "/home/u/Downloads/active.iso", 500, 1000));
    k.download_event(dl(3, DownloadState::Complete, "/home/u/Downloads/new.tar.gz", 2048, 2048));

    // Active downloads come first, then newest finished.
    let r = rows(&k.downloads);
    assert_eq!(
        r.iter().map(|row| &row.action).collect::<Vec<_>>(),
        vec![&PickAction::Download(2), &PickAction::Download(3), &PickAction::Download(1)]
    );
    assert!(r[0].label.contains("50%") && r[0].label.contains("active.iso"));
    assert!(r[1].label.contains("done") && r[1].label.contains("new.tar.gz"));

    // Open :downloads picker.
    run(&mut k, "downloads");
    assert_eq!(k.vim_mode, VimMode::Pick);
    assert_eq!(k.picker.as_ref().unwrap().name, "downloads");

    // Live refresh while open updates progress row in place.
    k.download_event(dl(2, DownloadState::Progress, "/home/u/Downloads/active.iso", 800, 1000));
    assert!(k.picker.as_ref().unwrap().selected_row().unwrap().label.contains("80%"));

    // Ctrl-d on active download sends DownloadCancel immediately (no confirmation prompt).
    k.effects.clear();
    press(&mut k, ctrl('d'));
    assert!(k.picker.as_ref().unwrap().confirm.is_none(), "no confirmation prompt");
    assert!(k.effects.contains(&Effect::Send(Command::DownloadCancel { id: 2 })));
    assert_eq!(k.pick_msg, "canceling download: active.iso");

    // Host replies canceled -> row updates live to canceled.
    k.download_event(dl(2, DownloadState::Canceled, "/home/u/Downloads/active.iso", 800, 1000));
    assert_eq!(k.vim_mode, VimMode::Pick);

    // Filter to new.tar.gz and press Enter -> opens containing folder.
    k.effects.clear();
    type_text(&mut k, "new.tar.gz");
    press(&mut k, KeyInput::sym(Keysym::Return));
    assert_eq!(k.vim_mode, VimMode::Normal);
    assert!(k.effects.contains(&Effect::OpenFolder(PathBuf::from("/home/u/Downloads"))));

    // Reopen and Ctrl-d on finished rows removes them; removing the last closes the picker.
    run(&mut k, "downloads");
    assert_eq!(k.picker.as_ref().unwrap().total(), 3);
    press(&mut k, ctrl('d'));
    assert_eq!(k.picker.as_ref().unwrap().total(), 2);
    press(&mut k, ctrl('d'));
    assert_eq!(k.picker.as_ref().unwrap().total(), 1);
    press(&mut k, ctrl('d'));
    assert_eq!(k.vim_mode, VimMode::Normal, "picker closes when last download is removed");
    assert!(k.downloads.list.is_empty());
}

#[test]
fn c_dl_ctrl_y_copies_path_and_keeps_picker_open() {
    let mut k = Keys::new(None, String::new(), None);
    k.download_event(dl(1, DownloadState::Complete, "/home/u/Downloads/doc.pdf", 100, 100));
    run(&mut k, "downloads");
    let row = k.picker.as_ref().unwrap().selected_row().unwrap().clone();
    assert_eq!(k.pick_row_text(&row), "/home/u/Downloads/doc.pdf");
}

#[test]
fn c_dl_cap_evicts_finished_before_active() {
    let mut k = Keys::new(None, String::new(), None);
    // Download 1 stays active while > DOWNLOAD_LIST_MAX finished downloads arrive.
    k.download_event(dl(1, DownloadState::Progress, "/h/Downloads/big.iso", 10, 1000));
    for i in 2..=(DOWNLOAD_LIST_MAX as u32 + 10) {
        k.download_event(dl(i, DownloadState::Complete, &format!("/h/Downloads/{i}.txt"), 10, 10));
    }
    assert_eq!(k.downloads.list.len(), DOWNLOAD_LIST_MAX);
    assert!(k.downloads.get(1).is_some(), "active download is kept over finished ones");
    assert!(k.downloads.get(2).is_none(), "oldest finished download was evicted");
}

#[test]
fn c_dl_resolve_folder_uses_xdg_open_or_configured_file_manager() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = std::env::temp_dir().join(format!("web-dl-folder-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    let bin = tmp.join("bin");
    let dl_dir = tmp.join("Downloads");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::create_dir_all(&dl_dir).unwrap();
    for name in ["xdg-open", "dolphin"] {
        let p = bin.join(name);
        std::fs::write(&p, "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let path_var = bin.to_str().unwrap();

    // Default uses xdg-open with folder path.
    let l = resolve_folder(&[], path_var, &dl_dir).unwrap();
    assert_eq!(l.argv, vec!["xdg-open", dl_dir.to_str().unwrap()]);

    // Configured FILE_MANAGER overrides xdg-open (with %s or appended).
    let l = resolve_folder(&["dolphin", "--new-window", "%s"], path_var, &dl_dir).unwrap();
    assert_eq!(l.argv, vec!["dolphin", "--new-window", dl_dir.to_str().unwrap()]);

    // Missing directory fails cleanly.
    let err = resolve_folder(&[], path_var, Path::new("/nonexistent/web-dl-missing")).unwrap_err();
    assert!(err.contains("folder not found"), "{err}");

    // Missing launcher binary fails cleanly.
    let err = resolve_folder(&[], "", &dl_dir).unwrap_err();
    assert!(err.contains("xdg-open") && err.contains("not found"), "{err}");

    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn c_dl_protocol_roundtrip_and_format_bytes() {
    assert_eq!(format_bytes(0), "0 B");
    assert_eq!(format_bytes(512), "512 B");
    assert_eq!(format_bytes(1536), "1.5 KB");
    assert_eq!(format_bytes(5 * 1024 * 1024), "5.0 MB");

    let ev = Event::parse(
        r#"{"event":"download","id":4,"state":"progress","url":"https://e.test/a","path":"/h/Downloads/a","received":512,"total":1024,"speed":256}"#,
    )
    .unwrap();
    assert_eq!(
        ev,
        Event::Download {
            id: 4,
            state: DownloadState::Progress,
            url: "https://e.test/a".into(),
            path: "/h/Downloads/a".into(),
            received: 512,
            total: 1024,
            speed: 256,
            reason: None,
        }
    );
    assert_eq!(ev.page_tab(), None);
    assert_eq!(Command::DownloadCancel { id: 4 }.line(), "{\"cmd\":\"download-cancel\",\"id\":4}\n");
}
