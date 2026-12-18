//! C-FILEPREVIEW: floating two-pane file chooser, `web.settings.filePicker`, `Alt-s` sort toggle,
//! path jumping, async previews (images, text, directories, Freedesktop thumbnail cache, metadata).

use std::io::Cursor;
use std::path::PathBuf;
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant, UNIX_EPOCH};

use image::{ImageFormat, Rgba, RgbaImage};
use smithay::input::keyboard::Keysym;
use smithay::utils::Point;

use crate::buffers::TabCreated;
use crate::config::{FilePickerLayout, FILE_PREVIEW_MAX_LINE_CHARS};
use crate::file_preview::{
    build_preview_with_thumb_dir, file_uri_for_thumbnail, md5_hex, parse_png_text_chunks, thumbnail_matches, FilePreview, PreviewBody,
    PreviewReady,
};
use crate::filepick::{looks_like_path, read_entries, sort_entries, SortOrder};
use crate::float::{paint, Look};
use crate::keys::{Effect, KeyInput, Keys, VimMode};
use crate::layout::Layout;
use crate::protocol::{Command, DialogMode};
use crate::statusbar::Painter;

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> TempDir {
        let d = std::env::temp_dir().join(format!("web-c-filepreview-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        TempDir(d)
    }
    fn join(&self, rel: &str) -> PathBuf {
        self.0.join(rel)
    }
    fn s(&self) -> String {
        self.0.to_string_lossy().into_owned()
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn press(k: &mut Keys, key: KeyInput) {
    k.key(key.sym.raw(), true, &key, Instant::now());
    k.key(key.sym.raw(), false, &key, Instant::now());
}

fn type_text(k: &mut Keys, text: &str) {
    for c in text.chars() {
        press(k, if c == ' ' { KeyInput::sym(Keysym::space) } else { KeyInput::ch(c) });
    }
}

fn shell_with_script(tag: &str, js: &str) -> (Keys, TempDir) {
    let d = TempDir::new(tag);
    let init = d.join("init.js");
    std::fs::write(&init, js).unwrap();
    let mut k = Keys::new(None, String::new(), None);
    assert_eq!(k.buffers.tab_created(1, None), TabCreated::Buffer(1));
    k.load_scripts(&[crate::script::ScriptFile {
        path: init,
        label: "init.js".into(),
        root: d.0.clone(),
    }]);
    k.effects.clear();
    (k, d)
}

fn run_cmd(k: &mut Keys, cmd: &str) -> String {
    k.message.clear();
    press(k, KeyInput::ch(':'));
    type_text(k, cmd);
    press(k, KeyInput::sym(Keysym::Return));
    k.message.clone()
}

fn png_bytes(img: &RgbaImage) -> Vec<u8> {
    let mut out = Vec::new();
    image::DynamicImage::ImageRgba8(img.clone())
        .write_to(&mut Cursor::new(&mut out), ImageFormat::Png)
        .unwrap();
    out
}

/// Inserts uncompressed PNG `tEXt` chunks right before `IEND` so we can test Freedesktop thumbnail validation.
fn png_with_text_chunks(base_png: &[u8], pairs: &[(&str, &str)]) -> Vec<u8> {
    // IEND is the final 12 bytes of a standard PNG.
    let split = base_png.len() - 12;
    let mut out = Vec::with_capacity(base_png.len() + 128);
    out.extend_from_slice(&base_png[..split]);
    for (k, v) in pairs {
        let mut data = Vec::with_capacity(k.len() + 1 + v.len());
        data.extend_from_slice(k.as_bytes());
        data.push(0);
        data.extend_from_slice(v.as_bytes());
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        out.extend_from_slice(b"tEXt");
        out.extend_from_slice(&data);
        // CRC32 over type + data.
        let crc = crc32(b"tEXt", &data);
        out.extend_from_slice(&crc.to_be_bytes());
    }
    out.extend_from_slice(&base_png[split..]);
    out
}

fn crc32(kind: &[u8], data: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for &b in kind.iter().chain(data.iter()) {
        crc ^= b as u32;
        for _ in 0..8 {
            crc = if crc & 1 != 0 { (crc >> 1) ^ 0xedb8_8320 } else { crc >> 1 };
        }
    }
    !crc
}

// ---------- web.settings.filePicker ----------

#[test]
fn settings_file_picker_defaults_to_floating_and_validates() {
    let (mut k, _d) = shell_with_script(
        "setting_default",
        r#"
        const def = web.settings.filePicker;
        web.settings.filePicker = "docked";
        const after = web.settings.filePicker;
        web.command("V", () => web.cmd("echo " + def + "|" + after));
        "#,
    );
    assert_eq!(k.file_picker_layout(), FilePickerLayout::Docked);
    assert_eq!(run_cmd(&mut k, "V"), "floating|docked");

    // Default without setting in init.js is floating.
    let (k_def, _d2) = shell_with_script("setting_def2", "");
    assert_eq!(k_def.file_picker_layout(), FilePickerLayout::Floating);

    // Invalid values throw TypeError and preserve the old value.
    for bad in ["null", "undefined", "true", "false", "42", "\"bottom\"", "\"\"", "{}"] {
        let js = format!(
            "web.settings.filePicker = \"docked\";\n\
             let err = null;\n\
             try {{ web.settings.filePicker = {bad}; }} catch (e) {{ err = e; }}\n\
             web.command(\"V\", () => web.cmd(\"echo \" + [err instanceof TypeError, err && err.message, web.settings.filePicker].join(\"|\")));"
        );
        let (mut k, _d) = shell_with_script(&format!("setting_bad_{}", bad.len()), &js);
        assert_eq!(
            run_cmd(&mut k, "V"),
            "true|web.settings.filePicker must be \"floating\" or \"docked\"|docked",
            "bad value {bad}"
        );
    }
}

// ---------- floating vs docked layout & hit-testing ----------

#[test]
fn floating_layout_opens_two_panes_on_wide_viewport_and_collapses_when_narrow() {
    let tree = TempDir::new("layout");
    std::fs::write(tree.join("hello.txt"), "hello world\n").unwrap();
    let mut k = Keys::new(None, String::new(), None);
    assert_eq!(k.buffers.tab_created(1, None), TabCreated::Buffer(1));
    k.file_dialog(1, 1, DialogMode::Open, "", &tree.s(), vec![]);

    let wide = Layout::new(1000, 824);
    let list_win = k.pick_float_sync(&wide).expect("list window");
    let (prev_win, prev_buf) = k.pick_preview_win.expect("preview window on wide page");
    {
        let fl = k.floats.borrow();
        let lw = fl.win(list_win).unwrap();
        let pw = fl.win(prev_win).unwrap();
        assert!(lw.dock.is_none() && lw.border && !lw.focusable && lw.z == i32::MAX);
        assert!(pw.dock.is_none() && pw.border && !pw.focusable && pw.z == i32::MAX);
        let lr = fl.rect(&wide, list_win).unwrap();
        let pr = fl.rect(&wide, prev_win).unwrap();
        assert!(lr.loc.x + lr.size.w < pr.loc.x, "list on left, preview on right");
        assert!(matches!(fl.buf(prev_buf).unwrap().look, Look::FilePreview(_)));
    }
    assert_eq!(k.float_log(), "", "floating file picker is not listed in float_log");

    // Hit-testing swallows clicks on both list and preview panes, not outside.
    let lr = k.floats.borrow().rect(&wide, list_win).unwrap();
    let pr = k.floats.borrow().rect(&wide, prev_win).unwrap();
    assert!(k.pick_contains(&wide, Point::from((lr.loc.x as f64 + 10.0, lr.loc.y as f64 + 10.0))));
    assert!(k.pick_contains(&wide, Point::from((pr.loc.x as f64 + 10.0, pr.loc.y as f64 + 10.0))));
    assert!(!k.pick_contains(&wide, Point::from((2.0, 2.0))));

    // Narrow viewport (< FILE_PICKER_MIN_PREVIEW_W): preview pane auto-hides.
    let narrow = Layout::new(500, 824);
    let list_win2 = k.pick_float_sync(&narrow).expect("list window");
    assert_eq!(list_win2, list_win);
    assert!(k.pick_preview_win.is_none(), "preview pane hidden on narrow viewport");

    // Closing removes all windows cleanly.
    press(&mut k, KeyInput::sym(Keysym::Escape));
    assert_eq!(k.pick_float_sync(&wide), None);
    assert!(k.pick_win.is_none() && k.pick_preview_win.is_none());
    assert_eq!(k.floats.borrow().window_count(), 0);
}

#[test]
fn docked_setting_uses_single_bottom_strip_without_preview() {
    let tree = TempDir::new("docked");
    std::fs::write(tree.join("a.txt"), "hi").unwrap();
    let (mut k, _s) = shell_with_script("docked_js", r#"web.settings.filePicker = "docked";"#);
    k.file_dialog(1, 1, DialogMode::Open, "", &tree.s(), vec![]);
    let wide = Layout::new(1000, 824);
    let win = k.pick_float_sync(&wide).expect("docked picker");
    assert!(k.pick_preview_win.is_none(), "no preview in docked mode");
    let fl = k.floats.borrow();
    let w = fl.win(win).unwrap();
    assert!(w.dock.is_some() && !w.border);
}

// ---------- mtime, Alt-s sort toggle, and path jumping ----------

#[test]
fn sort_entries_orders_dirs_first_and_newest_first() {
    let entries = vec![
        crate::filepick::Entry {
            name: "old.txt".into(),
            dir: false,
            size: 10,
            mtime: Some(UNIX_EPOCH + Duration::from_secs(1000)),
        },
        crate::filepick::Entry {
            name: "new.txt".into(),
            dir: false,
            size: 10,
            mtime: Some(UNIX_EPOCH + Duration::from_secs(5000)),
        },
        crate::filepick::Entry {
            name: "zdir".into(),
            dir: true,
            size: 0,
            mtime: Some(UNIX_EPOCH + Duration::from_secs(2000)),
        },
    ];
    let mut by_name = entries.clone();
    sort_entries(&mut by_name, SortOrder::Name);
    let names: Vec<&str> = by_name.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(names, vec!["zdir", "new.txt", "old.txt"]);

    let mut by_newest = entries;
    sort_entries(&mut by_newest, SortOrder::Newest);
    let names: Vec<&str> = by_newest.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(names, vec!["zdir", "new.txt", "old.txt"]);

    // Verify older name alphabetically ("aaa.txt") comes AFTER newer ("zzz.txt") under Newest.
    let mut two = vec![
        crate::filepick::Entry {
            name: "aaa.txt".into(),
            dir: false,
            size: 1,
            mtime: Some(UNIX_EPOCH + Duration::from_secs(100)),
        },
        crate::filepick::Entry {
            name: "zzz.txt".into(),
            dir: false,
            size: 1,
            mtime: Some(UNIX_EPOCH + Duration::from_secs(900)),
        },
    ];
    sort_entries(&mut two, SortOrder::Newest);
    assert_eq!(two[0].name, "zzz.txt");
    assert_eq!(two[1].name, "aaa.txt");
}

#[test]
fn alt_s_toggles_sort_order_and_persists_across_cd() {
    let tree = TempDir::new("alts");
    std::fs::create_dir_all(tree.join("sub")).unwrap();
    std::fs::write(tree.join("a.txt"), "1").unwrap();
    let mut k = Keys::new(None, String::new(), None);
    assert_eq!(k.buffers.tab_created(1, None), TabCreated::Buffer(1));
    k.file_dialog(1, 1, DialogMode::Open, "", &tree.s(), vec![]);
    assert_eq!(k.filedlg.as_ref().unwrap().sort, SortOrder::Name);
    assert!(!k.picker.as_ref().unwrap().name.contains("[newest]"));

    let mut alt_s = KeyInput::ch('s');
    alt_s.alt = true;
    press(&mut k, alt_s);
    assert_eq!(k.filedlg.as_ref().unwrap().sort, SortOrder::Newest);
    assert!(k.picker.as_ref().unwrap().name.contains("[newest]"));
    assert_eq!(k.pick_msg, "sorted by newest");

    // Descending into sub/ preserves Newest sort order.
    type_text(&mut k, "sub");
    press(&mut k, KeyInput::sym(Keysym::Return));
    assert_eq!(k.filedlg.as_ref().unwrap().dir, tree.join("sub"));
    assert_eq!(k.filedlg.as_ref().unwrap().sort, SortOrder::Newest);

    // Toggle back to Name.
    press(&mut k, alt_s);
    assert_eq!(k.filedlg.as_ref().unwrap().sort, SortOrder::Name);
    assert!(!k.picker.as_ref().unwrap().name.contains("[newest]"));
}

#[test]
fn open_mode_supports_direct_path_jumping() {
    let tree = TempDir::new("pathjump");
    std::fs::create_dir_all(tree.join("sub/nested")).unwrap();
    std::fs::write(tree.join("sub/nested/pic.png"), "x").unwrap();

    assert!(looks_like_path("~"));
    assert!(looks_like_path("~/Downloads"));
    assert!(looks_like_path("/tmp"));
    assert!(looks_like_path("./sub"));
    assert!(!looks_like_path("sub"));

    let mut k = Keys::new(None, String::new(), None);
    assert_eq!(k.buffers.tab_created(1, None), TabCreated::Buffer(1));
    k.file_dialog(1, 7, DialogMode::Open, "", &tree.s(), vec![]);

    // Tab on a typed directory path jumps into it.
    type_text(&mut k, "./sub/nested");
    press(&mut k, KeyInput::sym(Keysym::Tab));
    assert_eq!(k.filedlg.as_ref().unwrap().dir, tree.join("sub/nested"));
    assert_eq!(k.line.text, "");

    // Enter on an absolute file path selects and finishes directly.
    let target = tree.join("sub/nested/pic.png").to_string_lossy().into_owned();
    type_text(&mut k, &target);
    press(&mut k, KeyInput::sym(Keysym::Return));
    let sent: Vec<_> = std::mem::take(&mut k.effects)
        .into_iter()
        .filter_map(|e| match e {
            Effect::Send(Command::FileDialogResult { id, paths }) => Some((id, paths)),
            _ => None,
        })
        .collect();
    assert_eq!(sent, vec![(7, vec![target])]);
    assert_eq!(k.vim_mode, VimMode::Normal);
}

#[test]
fn read_entries_populates_mtime() {
    let tree = TempDir::new("mtime");
    std::fs::write(tree.join("file.txt"), "hello").unwrap();
    let entries = read_entries(&tree.0).unwrap();
    assert_eq!(entries.len(), 1);
    assert!(entries[0].mtime.is_some());
}

// ---------- preview decoding: text, binary, dir, images, Freedesktop thumbnails ----------

#[test]
fn text_binary_empty_and_dir_previews() {
    let tree = TempDir::new("previews");
    std::fs::create_dir_all(tree.join("folder/child")).unwrap();
    std::fs::write(tree.join("folder/a.txt"), "abc").unwrap();
    std::fs::create_dir_all(tree.join("empty_dir")).unwrap();

    // Text with tabs and a very long line.
    let long = "x".repeat(FILE_PREVIEW_MAX_LINE_CHARS + 50);
    std::fs::write(tree.join("notes.txt"), format!("\thello\n{long}\nline3\n")).unwrap();
    let p = build_preview_with_thumb_dir(&tree.join("notes.txt"), 400, 400, 1.0, None);
    let PreviewBody::Text { lines, truncated } = p.body else {
        panic!("expected text preview, got {:?}", p.body);
    };
    assert!(!truncated);
    assert_eq!(lines[0], "    hello");
    assert!(lines[1].ends_with('…'));
    assert_eq!(lines[1].chars().count(), FILE_PREVIEW_MAX_LINE_CHARS + 1);
    assert_eq!(lines[2], "line3");

    // Empty file.
    std::fs::write(tree.join("empty.txt"), "").unwrap();
    let p = build_preview_with_thumb_dir(&tree.join("empty.txt"), 400, 400, 1.0, None);
    assert!(matches!(p.body, PreviewBody::Meta { note } if note.contains("Empty")));

    // Binary file with NUL bytes.
    std::fs::write(tree.join("blob.bin"), [0x7f, b'E', b'L', b'F', 0, 1, 2, 3]).unwrap();
    let p = build_preview_with_thumb_dir(&tree.join("blob.bin"), 400, 400, 1.0, None);
    assert!(matches!(p.body, PreviewBody::Meta { .. }));
    assert!(p.meta.contains("BIN"), "{}", p.meta);

    // Non-empty directory.
    let p = build_preview_with_thumb_dir(&tree.join("folder"), 400, 400, 1.0, None);
    let PreviewBody::Dir { entries, total } = p.body else {
        panic!("expected dir preview, got {:?}", p.body);
    };
    assert_eq!(total, 2);
    assert_eq!(entries[0].0, "child");
    assert!(entries[0].1, "dirs first");
    assert_eq!(entries[1].0, "a.txt");

    // Empty directory.
    let p = build_preview_with_thumb_dir(&tree.join("empty_dir"), 400, 400, 1.0, None);
    assert!(matches!(p.body, PreviewBody::Meta { note } if note.contains("empty")));
}

#[test]
fn image_preview_downscales_and_composites_alpha_checkerboard() {
    let tree = TempDir::new("img");

    // 1) Transparent 64x64 PNG: half transparent, half solid red.
    let mut alpha_img = RgbaImage::new(64, 64);
    for y in 0..64 {
        for x in 0..64 {
            alpha_img.put_pixel(x, y, if x < 32 { Rgba([0, 0, 0, 0]) } else { Rgba([200, 20, 20, 255]) });
        }
    }
    let alpha_path = tree.join("logo.png");
    std::fs::write(&alpha_path, png_bytes(&alpha_img)).unwrap();
    let p = build_preview_with_thumb_dir(&alpha_path, 300, 300, 1.0, None);
    let PreviewBody::Image(img) = p.body else {
        panic!("expected image preview, got {:?}", p.body);
    };
    assert_eq!((img.width, img.height, img.orig_w, img.orig_h), (64, 64, 64, 64));
    assert!(
        img.rgba.as_chunks::<4>().0.iter().all(|px| px[3] == 255),
        "all pixels opaque after checkerboard"
    );
    // Transparent side has alternating checkerboard shades (58 vs 82).
    assert_ne!(img.rgba[0], img.rgba[(8 * 4) as usize], "checkerboard alternates every 8 px");

    // 2) Oversized 600x300 PNG downscaled to fit 200x200 -> 200x100.
    let big = RgbaImage::from_pixel(600, 300, Rgba([40, 120, 220, 255]));
    let big_path = tree.join("wide.png");
    std::fs::write(&big_path, png_bytes(&big)).unwrap();
    let p = build_preview_with_thumb_dir(&big_path, 200, 200, 1.0, None);
    let PreviewBody::Image(img) = p.body else {
        panic!("expected image preview");
    };
    assert_eq!((img.width, img.height), (200, 100));
    assert_eq!((img.orig_w, img.orig_h), (600, 300));
    assert!(p.meta.contains("600×300"), "{}", p.meta);

    // 3) Corrupt PNG falls back cleanly to Meta without panicking.
    let bad = tree.join("broken.png");
    std::fs::write(&bad, [137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 99]).unwrap();
    let p = build_preview_with_thumb_dir(&bad, 200, 200, 1.0, None);
    assert!(matches!(p.body, PreviewBody::Meta { .. }));
}

#[test]
fn md5_and_freedesktop_thumbnail_cache_validation() {
    // RFC 1321 test vectors.
    assert_eq!(md5_hex(b""), "d41d8cd98f00b204e9800998ecf8427e");
    assert_eq!(md5_hex(b"abc"), "900150983cd24fb0d6963f7d28e17f72");
    assert_eq!(md5_hex(b"message digest"), "f96b697d7cb7938d525a2f31aaf161d0");

    // Create a fake binary video file and a matching Freedesktop cached thumbnail.
    let tree = TempDir::new("thumb");
    let video = tree.join("clip test.mp4");
    std::fs::write(&video, [0x00, 0x00, 0x00, 0x18, b'f', b't', b'y', b'p']).unwrap();
    let md = std::fs::metadata(&video).unwrap();
    let mtime_secs = md.modified().unwrap().duration_since(UNIX_EPOCH).unwrap().as_secs();
    let size = md.len();
    let uri = file_uri_for_thumbnail(&video).unwrap();
    assert!(uri.starts_with("file:///") && uri.ends_with("clip%20test.mp4"), "{uri}");

    let thumb_root = tree.join("thumbs");
    std::fs::create_dir_all(thumb_root.join("large")).unwrap();
    let raw_png = png_bytes(&RgbaImage::from_pixel(48, 27, Rgba([10, 180, 90, 255])));
    let valid_png = png_with_text_chunks(
        &raw_png,
        &[
            ("Thumb::URI", &uri),
            ("Thumb::MTime", &mtime_secs.to_string()),
            ("Thumb::Size", &size.to_string()),
        ],
    );
    let chunks = parse_png_text_chunks(&valid_png);
    assert_eq!(chunks.len(), 3);
    assert!(thumbnail_matches(&valid_png, &uri, mtime_secs, size));
    assert!(!thumbnail_matches(&valid_png, &uri, mtime_secs + 1, size), "stale mtime rejected");
    assert!(
        !thumbnail_matches(&valid_png, &uri, mtime_secs, size + 1),
        "mismatched size rejected"
    );

    let thumb_path = thumb_root.join("large").join(format!("{}.png", md5_hex(uri.as_bytes())));
    std::fs::write(&thumb_path, &valid_png).unwrap();

    // Fresh thumbnail hits!
    let p = build_preview_with_thumb_dir(&video, 300, 300, 1.0, Some(&thumb_root));
    let PreviewBody::Image(img) = p.body else {
        panic!("expected cached thumbnail image, got {:?}", p.body);
    };
    assert_eq!((img.width, img.height), (48, 27));
    assert!(p.meta.contains("Thumbnail (MP4)"), "{}", p.meta);

    // Replace with stale mtime -> ignored, falls back to Meta.
    let stale_png = png_with_text_chunks(
        &raw_png,
        &[("Thumb::URI", &uri), ("Thumb::MTime", &(mtime_secs.saturating_sub(10)).to_string())],
    );
    std::fs::write(&thumb_path, &stale_png).unwrap();
    let p = build_preview_with_thumb_dir(&video, 300, 300, 1.0, Some(&thumb_root));
    assert!(matches!(p.body, PreviewBody::Meta { .. }), "stale thumbnail must be ignored");
}

// ---------- async worker, caching, and actual pixel painting ----------

#[test]
fn async_worker_delivers_preview_uses_cache_and_paints_cleanly() {
    let tree = TempDir::new("worker");
    std::fs::write(tree.join("alpha.txt"), "first file\nsecond line\n").unwrap();
    std::fs::write(
        tree.join("beta.png"),
        png_bytes(&RgbaImage::from_pixel(40, 30, Rgba([220, 100, 40, 255]))),
    )
    .unwrap();

    let mut k = Keys::new(None, String::new(), None);
    assert_eq!(k.buffers.tab_created(1, None), TabCreated::Buffer(1));
    let (tx, rx) = mpsc::channel::<PreviewReady>();
    k.set_file_preview_sink(Arc::new(move |r| {
        let _ = tx.send(r);
    }));
    k.file_preview.set_debounce(Duration::from_millis(5));
    k.file_dialog(1, 1, DialogMode::Open, "", &tree.s(), vec![]);

    let layout = Layout::new(1000, 824);
    // Select alpha.txt (row 1 after ../).
    press(&mut k, KeyInput::sym(Keysym::Down));
    k.pick_float_sync(&layout);
    assert!(matches!(
        k.file_preview.current.as_ref().map(|p| &p.body),
        Some(PreviewBody::Loading)
    ));

    let ready = rx.recv_timeout(Duration::from_secs(5)).expect("worker delivers alpha.txt");
    assert!(k.file_preview_ready(ready));
    k.pick_float_sync(&layout);
    assert!(matches!(
        k.file_preview.current.as_ref().map(|p| &p.body),
        Some(PreviewBody::Text { .. })
    ));

    // Move to beta.png -> decodes image.
    press(&mut k, KeyInput::sym(Keysym::Down));
    k.pick_float_sync(&layout);
    let ready = rx.recv_timeout(Duration::from_secs(5)).expect("worker delivers beta.png");
    assert!(k.file_preview_ready(ready));
    k.pick_float_sync(&layout);
    assert!(matches!(
        k.file_preview.current.as_ref().map(|p| &p.body),
        Some(PreviewBody::Image(_))
    ));

    // Paint both list and image preview windows with Painter -> no panic, pixels drawn.
    let mut painter = Painter::new();
    let list_win = k.pick_win.unwrap().0;
    let prev_win = k.pick_preview_win.unwrap().0;
    let (_, lview) = k.floats.borrow_mut().view(&layout, list_win).unwrap();
    let (_, pview) = k.floats.borrow_mut().view(&layout, prev_win).unwrap();
    let lpm = paint(&mut painter, &lview, 410, 600, 1.0).expect("list pixmap");
    let ppm = paint(&mut painter, &pview, 420, 600, 1.0).expect("preview pixmap");
    // Image pixel (orange 220,100,40) appears in the rendered preview pixmap.
    let has_orange = ppm
        .data()
        .as_chunks::<4>()
        .0
        .iter()
        .any(|px| px[0] == 220 && px[1] == 100 && px[2] == 40);
    assert!(has_orange, "decoded preview image should be blitted into preview pixmap");
    assert_eq!(lpm.width(), 410);

    // Move back up to alpha.txt -> hits LRU cache synchronously (not Loading)!
    press(&mut k, KeyInput::sym(Keysym::Up));
    k.pick_float_sync(&layout);
    assert!(matches!(
        k.file_preview.current.as_ref().map(|p| &p.body),
        Some(PreviewBody::Text { .. })
    ));

    // Also test painting a non-empty text preview & dir preview cleanly.
    let (_, pview_text) = k.floats.borrow_mut().view(&layout, prev_win).unwrap();
    assert!(paint(&mut painter, &pview_text, 420, 600, 1.0).is_some());
    let dir_preview = FilePreview {
        title: "sub".into(),
        meta: "Directory  1 item".into(),
        body: PreviewBody::Dir {
            entries: vec![("child".into(), true, 0), ("file.txt".into(), false, 128)],
            total: 2,
        },
    };
    let mut dir_view = pview_text;
    dir_view.look = Look::FilePreview(dir_preview);
    assert!(paint(&mut painter, &dir_view, 420, 600, 1.5).is_some());
}
