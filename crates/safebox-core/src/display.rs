//! Modular display backend abstraction for SafeBox.
//!
//! Currently `XephyrBackend` (`x11`) is the default, production-tested backend.
//! `WaylandBackend` (`wayland`) provides architectural preparation and host
//! capability detection only; it fails closed with an explicit `Unsupported`
//! error until full nested Wayland compositor support is implemented.

use std::env;
use std::fmt;

use crate::config::find_in_path;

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
}
