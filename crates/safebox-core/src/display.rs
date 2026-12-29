//! Modular display backend abstraction for SafeBox.
//!
//! Currently `XephyrBackend` (`x11`) is the default, production-tested backend.
//! `WaylandBackend` (`wayland`) provides architectural preparation and host
//! capability detection only; it fails closed with an explicit `Unsupported`
//! error until full nested Wayland compositor support is implemented.

use std::env;
use std::fmt;
use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use crate::config::find_in_path;

pub const XEPHYR_WM_CLASS_NAME: &str = "SafeBoxWorkspace";

/// Pure ASCII fallback title for Xephyr `-title`.
///
/// Xephyr writes `-title` to the legacy X11 `WM_NAME` (`STRING` / ISO-8859-1)
/// property, so passing UTF-8 characters like `ü`, `ı`, `ş`, `Ç` directly via
/// `-title` causes mojibake (`GÃ¼venli ÃalÄ±Åma AlanÄ±`). Using clean ASCII
/// for `-title` guarantees readable fallback even without EWMH/`xprop`.
pub fn xephyr_ascii_fallback_title(disp: &str) -> String {
    format!("SafeBox Secure Workspace ({disp})")
}

/// Proper UTF-8 window title for `_NET_WM_NAME` (`UTF8_STRING`).
pub fn xephyr_utf8_window_title_for_locale(disp: &str, locale: Option<&str>) -> String {
    let is_turkish = locale
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .is_none_or(|raw| {
            let lower = raw.to_ascii_lowercase();
            lower == "tr" || lower.starts_with("tr_") || lower.starts_with("tr-")
        });
    if is_turkish {
        format!("SafeBox Güvenli Çalışma Alanı ({disp})")
    } else {
        xephyr_ascii_fallback_title(disp)
    }
}

pub fn resolve_xephyr_utf8_window_title(disp: &str) -> String {
    let locale = env::var("SAFEBOX_LANG")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .or_else(|| env::var("LC_ALL").ok().filter(|v| !v.trim().is_empty()))
        .or_else(|| env::var("LANG").ok().filter(|v| !v.trim().is_empty()));
    xephyr_utf8_window_title_for_locale(disp, locale.as_deref())
}

fn run_xprop_output_bounded(
    xprop_bin: &Path,
    args: &[&str],
    timeout: Duration,
) -> Option<(bool, String)> {
    let mut child = Command::new(xprop_bin)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let stdout_pipe = child.stdout.take();
    let reader = thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut pipe) = stdout_pipe {
            let _ = pipe.read_to_end(&mut buf);
        }
        String::from_utf8_lossy(&buf).into_owned()
    });

    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break Some(st),
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
                thread::sleep(Duration::from_millis(15));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
        }
    };
    let stdout = reader.join().unwrap_or_default();
    status.map(|st| (st.success(), stdout))
}

pub fn parse_net_client_list_window_ids(raw: &str) -> Vec<String> {
    let Some((_, rhs)) = raw.split_once('#') else {
        return Vec::new();
    };
    rhs.split(',')
        .map(str::trim)
        .filter(|tok| {
            tok.starts_with("0x")
                && tok.len() > 2
                && tok.len() <= 18
                && tok[2..].bytes().all(|b| b.is_ascii_hexdigit())
        })
        .map(ToOwned::to_owned)
        .collect()
}

pub fn window_props_match_xephyr(props: &str, xephyr_pid: u32, ascii_fallback_title: &str) -> bool {
    let pid_str = xephyr_pid.to_string();
    let mut has_wm_class = false;
    let mut has_wm_name = false;

    for line in props.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("_NET_WM_PID") {
            if let Some((_, val)) = trimmed.split_once('=') {
                if val.trim() == pid_str {
                    return true;
                }
            }
        } else if trimmed.starts_with("WM_CLASS") && trimmed.contains(XEPHYR_WM_CLASS_NAME) {
            has_wm_class = true;
        } else if trimmed.starts_with("WM_NAME") && trimmed.contains(ascii_fallback_title) {
            has_wm_name = true;
        }
    }
    has_wm_class && has_wm_name
}

/// Sets `_NET_WM_NAME` and `_NET_WM_ICON_NAME` (`UTF8_STRING`) on the host Xephyr window
/// using `xprop` directly (`shell=False`), avoiding X11 Latin-1 mojibake.
pub fn set_xephyr_utf8_window_title_with_xprop(
    xprop_bin: &Path,
    xephyr_pid: u32,
    ascii_fallback_title: &str,
    utf8_title: &str,
) -> bool {
    let timeout = Duration::from_secs(1);
    for attempt in 0..8 {
        if let Some((true, client_list)) =
            run_xprop_output_bounded(xprop_bin, &["-root", "_NET_CLIENT_LIST"], timeout)
        {
            let window_ids = parse_net_client_list_window_ids(&client_list);
            for wid in window_ids.iter().rev() {
                if let Some((true, props)) = run_xprop_output_bounded(
                    xprop_bin,
                    &["-id", wid, "_NET_WM_PID", "WM_CLASS", "WM_NAME"],
                    timeout,
                ) {
                    if window_props_match_xephyr(&props, xephyr_pid, ascii_fallback_title) {
                        let name_ok = run_xprop_output_bounded(
                            xprop_bin,
                            &[
                                "-id",
                                wid,
                                "-f",
                                "_NET_WM_NAME",
                                "8u",
                                "-set",
                                "_NET_WM_NAME",
                                utf8_title,
                            ],
                            timeout,
                        )
                        .is_some_and(|(ok, _)| ok);
                        if name_ok {
                            let _ = run_xprop_output_bounded(
                                xprop_bin,
                                &[
                                    "-id",
                                    wid,
                                    "-f",
                                    "_NET_WM_ICON_NAME",
                                    "8u",
                                    "-set",
                                    "_NET_WM_ICON_NAME",
                                    utf8_title,
                                ],
                                timeout,
                            );
                            return true;
                        }
                    }
                }
            }
        }
        if attempt + 1 < 8 {
            thread::sleep(Duration::from_millis(50));
        }
    }
    false
}

pub fn apply_xephyr_utf8_window_title(
    xephyr_pid: u32,
    ascii_fallback_title: &str,
    utf8_title: &str,
) -> bool {
    if env::var_os("DISPLAY").filter(|v| !v.is_empty()).is_none() {
        return false;
    }
    let Some(xprop_bin) = find_in_path("xprop") else {
        return false;
    };
    set_xephyr_utf8_window_title_with_xprop(
        &xprop_bin,
        xephyr_pid,
        ascii_fallback_title,
        utf8_title,
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DisplayBackendKind {
    #[default]
    X11,
    Wayland,
}

impl DisplayBackendKind {
    pub fn parse(value: &str) -> Result<Self, String> {
        match value.trim().to_ascii_lowercase().as_str() {
            "x11" | "xephyr" => Ok(Self::X11),
            "wayland" => Ok(Self::Wayland),
            other => Err(format!(
                "[HATA] Geçersiz görüntüleme arka ucu: {other} (x11 veya wayland olmalı)"
            )),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::X11 => "x11",
            Self::Wayland => "wayland",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(dead_code)]
pub enum DisplayLaunchError {
    MissingTool(String),
    NoFreeDisplay,
    StartFailed(String),
    Unsupported {
        backend: DisplayBackendKind,
        reason_tr: String,
        reason_en: String,
    },
}

impl fmt::Display for DisplayLaunchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingTool(tool) => {
                write!(f, "Gerekli görüntüleme aracı bulunamadı: {tool}")
            }
            Self::NoFreeDisplay => write!(f, "Boş X11 ekranı bulunamadı"),
            Self::StartFailed(detail) => {
                write!(f, "Görüntüleme sunucusu başlatılamadı: {detail}")
            }
            Self::Unsupported {
                reason_tr,
                reason_en,
                ..
            } => write!(f, "{reason_tr} / {reason_en}"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(dead_code)]
pub struct DisplayCapabilities {
    pub xephyr_available: bool,
    pub weston_available: bool,
    pub wayland_session_detected: bool,
    pub default_backend: DisplayBackendKind,
    pub wayland_supported: bool,
}

#[allow(dead_code)]
pub trait DisplayBackend {
    fn kind(&self) -> DisplayBackendKind;
    fn name(&self) -> &'static str;
    fn is_available(&self) -> bool;
    fn validate_launch(&self) -> Result<(), DisplayLaunchError>;
}

pub struct XephyrBackend;

impl DisplayBackend for XephyrBackend {
    fn kind(&self) -> DisplayBackendKind {
        DisplayBackendKind::X11
    }

    fn name(&self) -> &'static str {
        "Xephyr (X11)"
    }

    fn is_available(&self) -> bool {
        find_in_path("Xephyr").is_some()
    }

    fn validate_launch(&self) -> Result<(), DisplayLaunchError> {
        if self.is_available() {
            Ok(())
        } else {
            Err(DisplayLaunchError::MissingTool("Xephyr".to_string()))
        }
    }
}

pub struct WaylandBackend;

impl DisplayBackend for WaylandBackend {
    fn kind(&self) -> DisplayBackendKind {
        DisplayBackendKind::Wayland
    }

    fn name(&self) -> &'static str {
        "Wayland (Nested Compositor)"
    }

    fn is_available(&self) -> bool {
        find_in_path("weston").is_some() || find_in_path("cage").is_some()
    }

    fn validate_launch(&self) -> Result<(), DisplayLaunchError> {
        Err(DisplayLaunchError::Unsupported {
            backend: DisplayBackendKind::Wayland,
            reason_tr: "Wayland görüntüleme arka ucu (weston / iç içe besteci) henüz tam desteklenmiyor; varsayılan x11 (Xephyr) arka ucunu kullanın.".to_string(),
            reason_en: "Wayland display backend (weston / nested compositor) is not yet fully supported; use the default x11 (Xephyr) backend.".to_string(),
        })
    }
}

pub fn backend_for(kind: DisplayBackendKind) -> Box<dyn DisplayBackend> {
    match kind {
        DisplayBackendKind::X11 => Box::new(XephyrBackend),
        DisplayBackendKind::Wayland => Box::new(WaylandBackend),
    }
}

pub fn detect_display_capabilities() -> DisplayCapabilities {
    let xephyr_available = XephyrBackend.is_available();
    let weston_available = WaylandBackend.is_available();
    let wayland_session_detected = env::var_os("WAYLAND_DISPLAY")
        .filter(|v| !v.is_empty())
        .is_some();
    DisplayCapabilities {
        xephyr_available,
        weston_available,
        wayland_session_detected,
        default_backend: DisplayBackendKind::X11,
        wayland_supported: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_backend_defaults_to_x11_and_wayland_fails_closed_honestly() {
        assert_eq!(DisplayBackendKind::default(), DisplayBackendKind::X11);
        assert_eq!(
            DisplayBackendKind::parse("x11").unwrap(),
            DisplayBackendKind::X11
        );
        assert_eq!(
            DisplayBackendKind::parse("xephyr").unwrap(),
            DisplayBackendKind::X11
        );
        assert_eq!(
            DisplayBackendKind::parse("wayland").unwrap(),
            DisplayBackendKind::Wayland
        );
        assert!(DisplayBackendKind::parse("invalid").is_err());

        let x11 = backend_for(DisplayBackendKind::X11);
        assert_eq!(x11.kind(), DisplayBackendKind::X11);
        assert_eq!(x11.name(), "Xephyr (X11)");

        let wayland = backend_for(DisplayBackendKind::Wayland);
        assert_eq!(wayland.kind(), DisplayBackendKind::Wayland);
        let err = wayland.validate_launch().unwrap_err();
        match err {
            DisplayLaunchError::Unsupported {
                backend,
                reason_tr,
                reason_en,
            } => {
                assert_eq!(backend, DisplayBackendKind::Wayland);
                assert!(reason_tr.contains("henüz tam desteklenmiyor"));
                assert!(reason_en.contains("not yet fully supported"));
            }
            other => panic!("Expected Unsupported, got {other:?}"),
        }

        let caps = detect_display_capabilities();
        assert_eq!(caps.default_backend, DisplayBackendKind::X11);
        assert!(!caps.wayland_supported);
    }

    #[test]
    fn xephyr_utf8_title_and_xprop_property_setter_work_without_mojibake() {
        use std::fs;
        use std::os::unix::fs::PermissionsExt;

        let ascii = xephyr_ascii_fallback_title(":10");
        assert_eq!(ascii, "SafeBox Secure Workspace (:10)");
        assert!(ascii.is_ascii());

        let tr_utf8 = xephyr_utf8_window_title_for_locale(":10", Some("tr_TR.UTF-8"));
        assert_eq!(tr_utf8, "SafeBox Güvenli Çalışma Alanı (:10)");
        assert!(!tr_utf8.contains("Ã¼"));
        assert!(!tr_utf8.contains("Ä±"));

        let en_utf8 = xephyr_utf8_window_title_for_locale(":10", Some("en_US.UTF-8"));
        assert_eq!(en_utf8, "SafeBox Secure Workspace (:10)");

        let default_utf8 = xephyr_utf8_window_title_for_locale(":10", None);
        assert_eq!(default_utf8, "SafeBox Güvenli Çalışma Alanı (:10)");

        let wids = parse_net_client_list_window_ids(
            "_NET_CLIENT_LIST(WINDOW): window id # 0x1a00003, 0x2400007, invalid, 0x3c00001\n",
        );
        assert_eq!(wids, vec!["0x1a00003", "0x2400007", "0x3c00001"]);

        let props_pid =
            "_NET_WM_PID(CARDINAL) = 4242\nWM_CLASS(STRING) = \"SafeBoxWorkspace\", \"Xephyr\"\n";
        assert!(window_props_match_xephyr(props_pid, 4242, &ascii));
        assert!(!window_props_match_xephyr(props_pid, 9999, &ascii));

        let props_class = "WM_CLASS(STRING) = \"SafeBoxWorkspace\", \"Xephyr\"\nWM_NAME(STRING) = \"SafeBox Secure Workspace (:10)\"\n";
        assert!(window_props_match_xephyr(props_class, 9999, &ascii));

        // Verify xprop invocation sets _NET_WM_NAME and _NET_WM_ICON_NAME with 8u UTF-8.
        let tmp = env::temp_dir().join(format!("safebox_xprop_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        let log_file = tmp.join("xprop_calls.log");
        let mock_xprop = tmp.join("xprop");
        let script = format!(
            "#!/bin/sh\n\
             if [ \"$1\" = \"-root\" ]; then\n\
               echo '_NET_CLIENT_LIST(WINDOW): window id # 0x1a00003, 0x2400007'\n\
               exit 0\n\
             fi\n\
             if [ \"$1\" = \"-id\" ] && [ \"$2\" = \"0x2400007\" ] && [ \"$3\" = \"_NET_WM_PID\" ]; then\n\
               echo '_NET_WM_PID(CARDINAL) = 4242'\n\
               echo 'WM_CLASS(STRING) = \"SafeBoxWorkspace\", \"Xephyr\"'\n\
               echo 'WM_NAME(STRING) = \"SafeBox Secure Workspace (:10)\"'\n\
               exit 0\n\
             fi\n\
             if [ \"$1\" = \"-id\" ] && [ \"$3\" = \"-f\" ]; then\n\
               printf '%s\\n' \"$*\" >> '{}'\n\
               exit 0\n\
             fi\n\
             exit 1\n",
            log_file.display()
        );
        fs::write(&mock_xprop, script).unwrap();
        fs::set_permissions(&mock_xprop, fs::Permissions::from_mode(0o755)).unwrap();

        let applied = set_xephyr_utf8_window_title_with_xprop(&mock_xprop, 4242, &ascii, &tr_utf8);
        assert!(applied);
        let calls = fs::read_to_string(&log_file).unwrap();
        assert!(calls.contains(
            "-id 0x2400007 -f _NET_WM_NAME 8u -set _NET_WM_NAME SafeBox Güvenli Çalışma Alanı (:10)"
        ));
        assert!(calls.contains(
            "-id 0x2400007 -f _NET_WM_ICON_NAME 8u -set _NET_WM_ICON_NAME SafeBox Güvenli Çalışma Alanı (:10)"
        ));

        let _ = fs::remove_dir_all(&tmp);
    }
}
