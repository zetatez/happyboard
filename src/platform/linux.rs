use super::Components;
use crate::config::Config;
use anyhow::{Context, Result};
use std::sync::Arc;

pub fn create(cfg: &Config) -> Result<Components> {
    let configured = cfg.platform.linux.backend.as_str();
    let backend = if configured.is_empty() || configured == "auto" {
        super::detect_linux_backend()
    } else {
        configured
    };

    match backend {
        "x11" => create_x11(),
        "wayland" => create_wayland(),
        other => {
            log::info!("unknown backend {other:?}, falling back to wayland backend");
            create_wayland()
        }
    }
}

fn create_x11() -> Result<Components> {
    let hook = crate::platform::x11::X11Hook::new().context("x11 hook")?;
    let injector = crate::platform::x11::X11Injector::new().context("x11 injector")?;
    let monitor = crate::platform::x11::X11Monitor::new().context("x11 monitor")?;
    log::info!("using X11 backend");
    Ok(Components {
        hook: Arc::new(hook),
        injector: Arc::new(injector),
        monitor: Arc::new(monitor),
    })
}

fn create_wayland() -> Result<Components> {
    let injector =
        Arc::new(crate::platform::wayland::WaylandInjector::new().context("wayland injector")?);
    let hook = Arc::new(crate::platform::wayland::WaylandHook::new(
        Arc::clone(&injector) as Arc<dyn crate::platform::wayland::EventInjector>,
    ));
    let monitor = crate::platform::wayland::WaylandMonitor::new();
    log::info!("using Wayland backend (evdev + uinput)");
    Ok(Components {
        hook,
        injector,
        monitor: Arc::new(monitor),
    })
}
