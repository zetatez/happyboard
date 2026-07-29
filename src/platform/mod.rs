use crate::config::Config;
use crate::hook::KeyboardHook;
use crate::inject::KeyInjector;
use crate::window::WindowFocusMonitor;
use anyhow::Result;
use std::sync::Arc;

pub struct Components {
    pub hook: Arc<dyn KeyboardHook>,
    pub injector: Arc<dyn KeyInjector>,
    pub monitor: Arc<dyn WindowFocusMonitor>,
}

#[cfg(target_os = "linux")]
pub mod linux;
#[cfg(target_os = "linux")]
pub mod wayland;
#[cfg(target_os = "linux")]
pub mod x11;

pub fn select_linux_backend(session: &str, display: &str, wayland_display: &str) -> &'static str {
    if session == "wayland" {
        return "wayland";
    }
    if !display.is_empty() {
        return "x11";
    }
    if !wayland_display.is_empty() {
        return "wayland";
    }
    "x11"
}

pub fn detect_linux_backend() -> &'static str {
    let session = std::env::var("XDG_SESSION_TYPE").unwrap_or_default();
    let display = std::env::var("DISPLAY").unwrap_or_default();
    let wayland_display = std::env::var("WAYLAND_DISPLAY").unwrap_or_default();
    select_linux_backend(&session, &display, &wayland_display)
}

pub fn unsupported_platform_message(os: &str) -> String {
    format!(
        "happyboard supports Linux only (X11 and Wayland backends); this build targets {os}, \
         which has no platform backend (the Go implementation's macOS/Windows backends were not \
         ported)"
    )
}

pub fn create_components(cfg: &Config) -> Result<Components> {
    #[cfg(target_os = "linux")]
    {
        linux::create(cfg)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = cfg;
        anyhow::bail!(unsupported_platform_message(std::env::consts::OS))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn select_backend_prefers_wayland_session_then_display_then_wayland_display() {
        assert_eq!(
            select_linux_backend("wayland", ":0", "wayland-0"),
            "wayland"
        );
        assert_eq!(select_linux_backend("x11", ":0", "wayland-0"), "x11");
        assert_eq!(select_linux_backend("tty", ":0", ""), "x11");
        assert_eq!(select_linux_backend("", "", "wayland-0"), "wayland");
        assert_eq!(select_linux_backend("", "", ""), "x11");
    }

    #[test]
    fn unsupported_platform_message_is_explicit() {
        let mac = unsupported_platform_message("macos");
        assert!(mac.contains("supports Linux only"));
        assert!(mac.contains("macos"));
        assert!(mac.contains("macOS/Windows"));
        assert!(unsupported_platform_message("windows").contains("windows"));
        assert!(!mac.contains("not yet supported"));
    }
}
