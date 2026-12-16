//! Starting the engine host (PROTOCOL.md "Host command line") and the paths it gets.

use crate::args::{Args, Engine};
use std::path::{Path, PathBuf};

/// The state directory (STASH.md "State directory"): `--state-dir` as given, else the base
/// (`$WEB_STATE_DIR`, `$XDG_STATE_HOME/web`, `~/.local/state/web`) plus `/profiles/NAME`
/// (C-PROFILE: `$WEB_STATE_DIR` is a base, so profiles stay apart under it; only `--state-dir`
/// names the exact directory). C-SCRIPT-MODULES: without `--profile` NAME is `default`, so the
/// base itself is never a state directory.
pub fn state_dir(args: &Args, env: &dyn Fn(&str) -> Option<String>) -> Result<PathBuf, String> {
    if let Some(d) = &args.state_dir {
        return Ok(d.clone());
    }
    let set = |k: &str| env(k).filter(|v| !v.is_empty());
    let base = if let Some(d) = set("WEB_STATE_DIR") {
        PathBuf::from(d)
    } else if let Some(d) = set("XDG_STATE_HOME") {
        Path::new(&d).join("web")
    } else if let Some(h) = set("HOME") {
        Path::new(&h).join(".local/state/web")
    } else {
        return Err("no state directory: set --state-dir, WEB_STATE_DIR, XDG_STATE_HOME or HOME".into());
    };
    Ok(base.join("profiles").join(&args.profile))
}

/// The engine's profile inside the state directory: `DIR/engines/<engine>/`.
pub fn profile_dir(state: &Path, engine: Engine) -> PathBuf {
    state.join("engines").join(engine.name())
}

/// Default downloads directory: `$XDG_DOWNLOAD_DIR` (if absolute), else `XDG_DOWNLOAD_DIR` from
/// `$XDG_CONFIG_HOME/user-dirs.dirs` (default `~/.config/user-dirs.dirs`), else `$HOME/Downloads`.
/// `None` when none of those yield an absolute path (the engine host then falls back to `<profile>/downloads`).
pub fn downloads_dir(env: &dyn Fn(&str) -> Option<String>) -> Option<PathBuf> {
    let set = |k: &str| env(k).filter(|v| !v.is_empty());
    let abs = |s: &str| Path::new(s).is_absolute().then(|| trim_trailing_slashes(s));
    if let Some(d) = set("XDG_DOWNLOAD_DIR").and_then(|v| abs(&v)) {
        return Some(d);
    }
    let home = set("HOME").filter(|h| Path::new(h).is_absolute());
    let config = match (set("XDG_CONFIG_HOME"), home.as_deref()) {
        (Some(x), _) if Path::new(&x).is_absolute() => Some(PathBuf::from(x)),
        (_, Some(h)) => Some(Path::new(h).join(".config")),
        _ => None,
    };
    if let Some(cfg) = config {
        if let Ok(contents) = std::fs::read_to_string(cfg.join("user-dirs.dirs")) {
            if let Some(dir) = parse_xdg_download_dir(&contents, home.as_deref()) {
                return Some(dir);
            }
        }
    }
    home.map(|h| Path::new(&h).join("Downloads"))
}

fn trim_trailing_slashes(s: &str) -> PathBuf {
    let trimmed = s.trim_end_matches('/');
    PathBuf::from(if trimmed.is_empty() { "/" } else { trimmed })
}

/// Parses `XDG_DOWNLOAD_DIR="..."` entries from an XDG `user-dirs.dirs` file.
/// Follows `xdg-user-dir` rules: the last valid assignment wins; `$HOME` and `$HOME/...` expand
/// against an absolute `home`, and `\X` escapes inside double quotes are unescaped.
pub fn parse_xdg_download_dir(contents: &str, home: Option<&str>) -> Option<PathBuf> {
    let abs_home = home.filter(|h| Path::new(h).is_absolute());
    let mut found = None;
    for raw_line in contents.lines() {
        let line = raw_line.trim_start_matches([' ', '\t']);
        let Some(after_key) = line.strip_prefix("XDG_DOWNLOAD_DIR=") else {
            continue;
        };
        let Some(rest) = after_key.strip_prefix('"') else {
            continue;
        };
        let mut inner = String::new();
        let mut chars = rest.chars();
        let mut closed = false;
        while let Some(c) = chars.next() {
            if c == '\\' {
                inner.push('\\');
                if let Some(next) = chars.next() {
                    inner.push(next);
                } else {
                    break;
                }
            } else if c == '"' {
                closed = true;
                break;
            } else {
                inner.push(c);
            }
        }
        if !closed {
            continue;
        }
        let trailing = chars.as_str().trim_start_matches([' ', '\t', '\r']);
        if !trailing.is_empty() && !trailing.starts_with('#') {
            continue;
        }
        let resolved = if inner == "$HOME" || inner.starts_with("$HOME/") {
            let Some(h) = abs_home else { continue };
            let tail = inner.strip_prefix("$HOME").unwrap_or("");
            let unescaped = unescape_user_dir(tail);
            let sub = unescaped.trim_start_matches('/');
            if sub.is_empty() {
                trim_trailing_slashes(h)
            } else {
                trim_trailing_slashes(&Path::new(h).join(sub).to_string_lossy())
            }
        } else if inner.starts_with('/') {
            trim_trailing_slashes(&unescape_user_dir(&inner))
        } else {
            continue;
        };
        found = Some(resolved);
    }
    found
}

fn unescape_user_dir(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            if let Some(next) = chars.next() {
                out.push(next);
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// The engine host binary: `--host-bin`, `$WEB_HOST_CEF`, `web-host-cef` next to this
/// binary if it is there, else `web-host-cef` from PATH.
pub fn host_bin(args: &Args, env: &dyn Fn(&str) -> Option<String>, exe: Option<&Path>) -> PathBuf {
    if let Some(b) = &args.host_bin {
        return b.clone();
    }
    if let Some(b) = env("WEB_HOST_CEF").filter(|v| !v.is_empty()) {
        return PathBuf::from(b);
    }
    if let Some(sibling) = exe.and_then(|e| e.parent()).map(|d| d.join("web-host-cef")) {
        if sibling.is_file() {
            return sibling;
        }
    }
    PathBuf::from("web-host-cef")
}

/// What to run: argv (without the program) and the environment changes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostCommand {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
    pub env_remove: Vec<String>,
}

pub fn host_command(
    args: &Args,
    program: PathBuf,
    profile: &Path,
    control: &Path,
    wayland_display: &str,
    downloads: Option<&Path>,
) -> HostCommand {
    let mut a = vec![
        format!("--profile={}", profile.display()),
        format!("--control={}", control.display()),
        // The host draws into this shell, never into the desktop the shell runs on.
        "--ozone-platform=wayland".to_string(),
        // C6e: Chromium's Wayland IME (off by default) on text-input-v3, which the shell offers
        // (`ime.rs`); without the version Chromium may pick text-input-v1, which it does not.
        "--enable-wayland-ime".to_string(),
        "--wayland-text-input-version=3".to_string(),
    ];
    if let Some(p) = &args.proxy {
        a.push(format!("--proxy={p}"));
    }
    if let Some(u) = &args.url {
        a.push(format!("--url={u}"));
    }
    if let Some(s) = notify_sites_arg(crate::config::NOTIFY_SITES) {
        a.push(s);
    }
    let has_downloads_override = args.host_args.iter().any(|x| x == "--downloads" || x.starts_with("--downloads="));
    if let (Some(d), false) = (downloads, has_downloads_override) {
        a.push(format!("--downloads={}", d.display()));
    }
    a.extend(args.host_args.iter().cloned());
    HostCommand {
        program,
        args: a,
        env: vec![
            ("WAYLAND_DISPLAY".into(), wayland_display.into()),
            // Keeps Chromium from moving itself out of the caller's (memory-capped) systemd
            // scope through the xdg portal (spike/README.md W1, host-cef/run.sh).
            ("FLATPAK_SANDBOX_DIR".into(), profile.display().to_string()),
        ],
        // On an X11 desktop the host must still talk Wayland to the shell, not X11 to the
        // desktop; WAYLAND_SOCKET would bypass WAYLAND_DISPLAY.
        env_remove: vec!["DISPLAY".into(), "WAYLAND_SOCKET".into()],
    }
}

/// C-BELL: config.rs `NOTIFY_SITES` as the host's option (`All`: none, the host's default).
pub fn notify_sites_arg(sites: crate::config::NotifySites) -> Option<String> {
    match sites {
        crate::config::NotifySites::All => None,
        crate::config::NotifySites::Only(list) => Some(format!("--notify-sites={}", list.join(","))),
    }
}

impl HostCommand {
    pub fn spawn(&self) -> std::io::Result<std::process::Child> {
        let mut c = std::process::Command::new(&self.program);
        c.args(&self.args);
        for k in &self.env_remove {
            c.env_remove(k);
        }
        for (k, v) in &self.env {
            c.env(k, v);
        }
        c.stdin(std::process::Stdio::null());
        c.spawn()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::args::parse;

    fn args(a: &[&str]) -> Args {
        parse(a.iter().map(|s| s.to_string())).unwrap().unwrap()
    }

    fn env_of(pairs: &'static [(&'static str, &'static str)]) -> impl Fn(&str) -> Option<String> {
        move |k| pairs.iter().find(|(n, _)| *n == k).map(|(_, v)| v.to_string())
    }

    #[test]
    fn state_dir_order() {
        let e = env_of(&[("WEB_STATE_DIR", "/w"), ("XDG_STATE_HOME", "/x"), ("HOME", "/h")]);
        assert_eq!(state_dir(&args(&["--state-dir", "/s"]), &e).unwrap(), PathBuf::from("/s"));
        // C-SCRIPT-MODULES: no --profile is --profile default, a profile like any other.
        assert_eq!(state_dir(&args(&[]), &e).unwrap(), PathBuf::from("/w/profiles/default"));
        let e = env_of(&[("WEB_STATE_DIR", ""), ("XDG_STATE_HOME", "/x"), ("HOME", "/h")]);
        assert_eq!(state_dir(&args(&[]), &e).unwrap(), PathBuf::from("/x/web/profiles/default"));
        let e = env_of(&[("HOME", "/h")]);
        assert_eq!(
            state_dir(&args(&[]), &e).unwrap(),
            PathBuf::from("/h/.local/state/web/profiles/default")
        );
        assert_eq!(state_dir(&args(&["--state-dir=/s"]), &e).unwrap(), PathBuf::from("/s"));
        assert!(state_dir(&args(&[]), &env_of(&[])).is_err());
        // C-PROFILE: the base gets profiles/NAME; --state-dir is exact.
        let e = env_of(&[("XDG_STATE_HOME", "/x"), ("HOME", "/h")]);
        assert_eq!(
            state_dir(&args(&["--profile", "p"]), &e).unwrap(),
            PathBuf::from("/x/web/profiles/p")
        );
        assert_eq!(
            state_dir(&args(&["--profile=p", "--state-dir=/s"]), &e).unwrap(),
            PathBuf::from("/s")
        );
        let e = env_of(&[("WEB_STATE_DIR", "/w"), ("XDG_STATE_HOME", "/x")]);
        assert_eq!(state_dir(&args(&["--profile=p"]), &e).unwrap(), PathBuf::from("/w/profiles/p"));
        let e = env_of(&[("HOME", "/h")]);
        assert_eq!(
            state_dir(&args(&["--profile=p"]), &e).unwrap(),
            PathBuf::from("/h/.local/state/web/profiles/p")
        );
        assert!(state_dir(&args(&["--profile=p"]), &env_of(&[])).is_err());
        assert_eq!(profile_dir(Path::new("/s"), Engine::Cef), PathBuf::from("/s/engines/cef"));
    }

    #[test]
    fn host_bin_order() {
        let e = env_of(&[("WEB_HOST_CEF", "/env/host")]);
        assert_eq!(host_bin(&args(&["--host-bin", "/x"]), &e, None), PathBuf::from("/x"));
        assert_eq!(host_bin(&args(&[]), &e, None), PathBuf::from("/env/host"));
        assert_eq!(
            host_bin(&args(&[]), &env_of(&[]), Some(Path::new("/nonexistent/web"))),
            PathBuf::from("web-host-cef")
        );
    }

    #[test]
    fn command_without_proxy() {
        let c = host_command(
            &args(&[]),
            "h".into(),
            Path::new("/s/engines/cef"),
            Path::new("/r/control.sock"),
            "wayland-3",
            Some(Path::new("/h/Downloads")),
        );
        assert_eq!(
            c.args,
            vec![
                "--profile=/s/engines/cef",
                "--control=/r/control.sock",
                "--ozone-platform=wayland",
                "--enable-wayland-ime",
                "--wayland-text-input-version=3",
                "--downloads=/h/Downloads",
            ]
        );
        assert!(!c.args.iter().any(|a| a.contains("proxy")), "no --proxy: direct, never an error");
        assert!(c.env.contains(&("WAYLAND_DISPLAY".into(), "wayland-3".into())));
        assert!(c.env_remove.contains(&"DISPLAY".to_string()));
    }

    #[test]
    fn command_passes_proxy_url_and_host_args() {
        let a = args(&["--proxy", "127.0.0.1:3128", "example.com", "--", "--proxy-bypass-list=<-loopback>"]);
        let c = host_command(&a, "h".into(), Path::new("/p"), Path::new("/c"), "wayland-1", None);
        assert_eq!(
            &c.args[5..],
            ["--proxy=127.0.0.1:3128", "--url=example.com", "--proxy-bypass-list=<-loopback>"]
        );
    }

    #[test]
    fn command_respects_downloads_override_in_host_args() {
        for override_args in [&["--", "--downloads", "/tmp/dl"][..], &["--", "--downloads=/tmp/dl"][..]] {
            let a = args(override_args);
            let c = host_command(
                &a,
                "h".into(),
                Path::new("/p"),
                Path::new("/c"),
                "wayland-1",
                Some(Path::new("/h/Downloads")),
            );
            assert!(
                !c.args.iter().any(|x| x == "--downloads=/h/Downloads"),
                "explicit --downloads in host_args overrides default: {:?}",
                c.args
            );
            assert_eq!(&c.args[5..], &override_args[1..]);
        }
    }

    #[test]
    fn parse_xdg_download_dir_cases() {
        let cfg = "\
# comment
XDG_DESKTOP_DIR=\"$HOME/Desktop\"
  XDG_DOWNLOAD_DIR=\"$HOME/Downloads\"
";
        assert_eq!(
            parse_xdg_download_dir(cfg, Some("/home/u")),
            Some(PathBuf::from("/home/u/Downloads"))
        );
        // Trailing slash and nested localized name.
        assert_eq!(
            parse_xdg_download_dir("XDG_DOWNLOAD_DIR=\"$HOME/Schreibtisch/Downloads/\"\n", Some("/home/u")),
            Some(PathBuf::from("/home/u/Schreibtisch/Downloads"))
        );
        // $HOME or $HOME/ resolves to home itself (xdg-user-dir convention).
        assert_eq!(
            parse_xdg_download_dir("XDG_DOWNLOAD_DIR=\"$HOME/\"", Some("/home/u")),
            Some(PathBuf::from("/home/u"))
        );
        assert_eq!(
            parse_xdg_download_dir("XDG_DOWNLOAD_DIR=\"$HOME\"", Some("/home/u/")),
            Some(PathBuf::from("/home/u"))
        );
        // Absolute path (no HOME required).
        assert_eq!(
            parse_xdg_download_dir("XDG_DOWNLOAD_DIR=\"/mnt/dl/\" # inline comment", None),
            Some(PathBuf::from("/mnt/dl"))
        );
        assert_eq!(parse_xdg_download_dir("XDG_DOWNLOAD_DIR=\"/\"", None), Some(PathBuf::from("/")));
        // Escaped characters inside quotes; escaped \$HOME is not expanded.
        assert_eq!(
            parse_xdg_download_dir("XDG_DOWNLOAD_DIR=\"$HOME/My \\\"Downloads\\\"\\\\tmp\"", Some("/home/u")),
            Some(PathBuf::from("/home/u/My \"Downloads\"\\tmp"))
        );
        assert_eq!(
            parse_xdg_download_dir("XDG_DOWNLOAD_DIR=\"\\$HOME/Downloads\"", Some("/home/u")),
            None
        );
        // Last valid assignment wins; invalid later ones are ignored.
        let multi = "\
XDG_DOWNLOAD_DIR=\"$HOME/First\"
XDG_DOWNLOAD_DIR=\"$HOME/Second\"
XDG_DOWNLOAD_DIR=\"relative/path\"
XDG_DOWNLOAD_DIR=\"$HOME/unclosed
";
        assert_eq!(
            parse_xdg_download_dir(multi, Some("/home/u")),
            Some(PathBuf::from("/home/u/Second"))
        );
        // $HOME expansion needs an absolute HOME; $HOMEfoo is not $HOME.
        assert_eq!(parse_xdg_download_dir("XDG_DOWNLOAD_DIR=\"$HOME/Downloads\"", None), None);
        assert_eq!(parse_xdg_download_dir("XDG_DOWNLOAD_DIR=\"$HOME/Downloads\"", Some("rel")), None);
        assert_eq!(
            parse_xdg_download_dir("XDG_DOWNLOAD_DIR=\"$HOMEfoo/Downloads\"", Some("/home/u")),
            None
        );
    }

    #[test]
    fn downloads_dir_order() {
        let tmp = std::env::temp_dir().join(format!("web-host-dl-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let cfg = tmp.join("cfg");
        let home = tmp.join("home");
        std::fs::create_dir_all(&cfg).unwrap();
        std::fs::create_dir_all(home.join(".config")).unwrap();
        std::fs::write(cfg.join("user-dirs.dirs"), "XDG_DOWNLOAD_DIR=\"$HOME/CustomDL\"\n").unwrap();
        std::fs::write(home.join(".config/user-dirs.dirs"), "XDG_DOWNLOAD_DIR=\"$HOME/HomeCfgDL\"\n").unwrap();

        let cfg_s = cfg.to_str().unwrap().to_string();
        let home_s = home.to_str().unwrap().to_string();

        // 1. $XDG_DOWNLOAD_DIR env wins (with trailing slashes trimmed).
        let e = |k: &str| match k {
            "XDG_DOWNLOAD_DIR" => Some("/env/dl/".to_string()),
            "XDG_CONFIG_HOME" => Some(cfg_s.clone()),
            "HOME" => Some(home_s.clone()),
            _ => None,
        };
        assert_eq!(downloads_dir(&e), Some(PathBuf::from("/env/dl")));

        // 2. Relative/empty $XDG_DOWNLOAD_DIR is ignored; $XDG_CONFIG_HOME/user-dirs.dirs is used.
        let e = |k: &str| match k {
            "XDG_DOWNLOAD_DIR" => Some("rel/dl".to_string()),
            "XDG_CONFIG_HOME" => Some(cfg_s.clone()),
            "HOME" => Some(home_s.clone()),
            _ => None,
        };
        assert_eq!(downloads_dir(&e), Some(home.join("CustomDL")));

        // 3. Relative/unset $XDG_CONFIG_HOME falls back to $HOME/.config/user-dirs.dirs.
        let e = |k: &str| match k {
            "XDG_CONFIG_HOME" => Some("rel".to_string()),
            "HOME" => Some(home_s.clone()),
            _ => None,
        };
        assert_eq!(downloads_dir(&e), Some(home.join("HomeCfgDL")));

        // 4. Missing user-dirs.dirs falls back to $HOME/Downloads.
        let empty_cfg = tmp.join("empty_cfg");
        std::fs::create_dir_all(&empty_cfg).unwrap();
        let empty_cfg_s = empty_cfg.to_str().unwrap().to_string();
        let e = |k: &str| match k {
            "XDG_CONFIG_HOME" => Some(empty_cfg_s.clone()),
            "HOME" => Some(home_s.clone()),
            _ => None,
        };
        assert_eq!(downloads_dir(&e), Some(home.join("Downloads")));

        // 5. Neither XDG_DOWNLOAD_DIR nor absolute HOME -> None (host keeps <profile>/downloads).
        assert_eq!(downloads_dir(&env_of(&[])), None);
        assert_eq!(downloads_dir(&env_of(&[("HOME", "rel")])), None);

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
