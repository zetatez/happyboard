use crate::hook::{EventHandler, KeyCombo, KeyEvent, KeyEventType, KeyboardHook, Modifier};
use crate::inject::KeyInjector;
use crate::keydef;
use crate::window::{FocusCallback, WindowFocusMonitor, WindowInfo};
use anyhow::{anyhow, bail, Context, Result};
use evdev::raw_stream::{enumerate, RawDevice};
use evdev::uinput::VirtualDevice;
use evdev::{AttributeSet, BusType, EventType, InputEvent, InputId, KeyCode};
use serde::Deserialize;
use std::collections::{HashMap, HashSet};
use std::os::fd::AsRawFd;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub trait EventInjector: Send + Sync {
    fn inject_event(&self, code: u16, value: i32) -> Result<()>;
}

pub struct WaylandInjector {
    dev: Mutex<Option<VirtualDevice>>,
}

impl WaylandInjector {
    pub fn new() -> Result<Self> {
        let mut keys = AttributeSet::<KeyCode>::new();
        for i in 0..256u16 {
            keys.insert(KeyCode::new(i));
        }
        let id = InputId::new(BusType::BUS_VIRTUAL, 0x1234, 0x5678, 1);
        let dev = VirtualDevice::builder()
            .map_err(|e| anyhow!("failed to open /dev/uinput: {e}"))?
            .name("happyboard-virtual-keyboard")
            .input_id(id)
            .with_keys(&keys)
            .map_err(|e| anyhow!("failed to set uinput keys: {e}"))?
            .build()
            .map_err(|e| anyhow!("failed to create uinput device: {e}"))?;
        log::info!("wayland injector: virtual keyboard created");
        Ok(Self {
            dev: Mutex::new(Some(dev)),
        })
    }

    fn emit_key(&self, code: u16, value: i32) -> Result<()> {
        let mut guard = self.dev.lock().unwrap_or_else(|e| e.into_inner());
        let Some(dev) = guard.as_mut() else {
            bail!("uinput device is closed");
        };
        let event = InputEvent::new(EventType::KEY.0, code, value);
        dev.emit(&[event])
            .map_err(|e| anyhow!("uinput write failed: {e}"))
    }

    fn type_char(&self, r: char) -> Result<()> {
        if (r as u32) > 127 {
            bail!(
                "non-ASCII character not supported via uinput: {:?} (U+{:04X})",
                r,
                r as u32
            );
        }
        let (key_name, need_shift) = match r {
            'a'..='z' => (r.to_string(), false),
            'A'..='Z' => (r.to_ascii_lowercase().to_string(), true),
            '0'..='9' => (r.to_string(), false),
            ' ' => ("space".to_string(), false),
            '\n' => ("enter".to_string(), false),
            '\t' => ("tab".to_string(), false),
            '\u{8}' => ("backspace".to_string(), false),
            _ => {
                let (name, shift) = shifted_char(r);
                if name.is_empty() {
                    bail!("unsupported character: {:?}", r);
                }
                (name.to_string(), shift)
            }
        };
        let code = keydef::evdev_code(&key_name)?;
        let shift_code = keydef::evdev_modifier_code(Modifier::Shift).unwrap_or(42);
        if need_shift {
            self.emit_key(shift_code, 1)?;
        }
        self.emit_key(code, 1)?;
        self.emit_key(code, 0)?;
        if need_shift {
            self.emit_key(shift_code, 0)?;
        }
        Ok(())
    }
}

fn shifted_char(r: char) -> (&'static str, bool) {
    match r {
        '-' => ("minus", false),
        '=' => ("equal", false),
        '[' => ("left_bracket", false),
        ']' => ("right_bracket", false),
        '\\' => ("backslash", false),
        ';' => ("semicolon", false),
        '\'' => ("quote", false),
        '`' => ("backtick", false),
        ',' => ("comma", false),
        '.' => ("period", false),
        '/' => ("slash", false),
        '!' => ("1", true),
        '@' => ("2", true),
        '#' => ("3", true),
        '$' => ("4", true),
        '%' => ("5", true),
        '^' => ("6", true),
        '&' => ("7", true),
        '*' => ("8", true),
        '(' => ("9", true),
        ')' => ("0", true),
        '_' => ("minus", true),
        '+' => ("equal", true),
        '{' => ("left_bracket", true),
        '}' => ("right_bracket", true),
        '|' => ("backslash", true),
        ':' => ("semicolon", true),
        '"' => ("quote", true),
        '~' => ("backtick", true),
        '<' => ("comma", true),
        '>' => ("period", true),
        '?' => ("slash", true),
        _ => ("", false),
    }
}

impl EventInjector for WaylandInjector {
    fn inject_event(&self, code: u16, value: i32) -> Result<()> {
        self.emit_key(code, value)
    }
}

impl KeyInjector for WaylandInjector {
    fn tap_key(&self, key_name: &str) -> Result<()> {
        let code = keydef::evdev_code(key_name)?;
        self.emit_key(code, 1)?;
        std::thread::sleep(Duration::from_millis(12));
        self.emit_key(code, 0)
    }

    fn type_text(&self, text: &str, delay_ms: i32) -> Result<()> {
        let delay = if delay_ms > 0 {
            Duration::from_millis(delay_ms as u64)
        } else {
            Duration::from_millis(10)
        };
        for r in text.chars() {
            if let Err(e) = self.type_char(r) {
                log::warn!("wayland injector: skipping character {:?}: {e}", r);
                continue;
            }
            std::thread::sleep(delay);
        }
        Ok(())
    }

    fn close(&self) -> Result<()> {
        let mut guard = self.dev.lock().unwrap_or_else(|e| e.into_inner());
        guard.take();
        Ok(())
    }
}

struct HookState {
    mod_state: HashMap<u16, bool>,
    suppressed: HashMap<u16, bool>,
}

pub struct WaylandHook {
    handler: Mutex<Option<EventHandler>>,
    injector: Arc<dyn EventInjector>,
    threads: Mutex<Vec<std::thread::JoinHandle<()>>>,
    stopped: Arc<AtomicBool>,
    state: Mutex<HookState>,
    mod_map: HashMap<u16, Modifier>,
    evdev_to_name: &'static HashMap<u16, &'static str>,
}

fn build_mod_map() -> HashMap<u16, Modifier> {
    HashMap::from([
        (29, Modifier::Ctrl),
        (97, Modifier::Ctrl),
        (42, Modifier::Shift),
        (54, Modifier::Shift),
        (56, Modifier::Alt),
        (100, Modifier::Alt),
        (125, Modifier::Super),
        (126, Modifier::Super),
    ])
}

fn is_keyboard(dev: &RawDevice) -> bool {
    let Some(keys) = dev.supported_keys() else {
        return false;
    };
    keys.contains(KeyCode::KEY_ENTER)
        || keys.contains(KeyCode::KEY_SPACE)
        || keys.contains(KeyCode::KEY_A)
}

fn set_nonblocking(dev: &RawDevice) -> std::io::Result<()> {
    let fd = dev.as_raw_fd();
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags < 0 {
        return Err(std::io::Error::last_os_error());
    }
    let rc = unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) };
    if rc < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

impl WaylandHook {
    pub fn new(injector: Arc<dyn EventInjector>) -> Self {
        Self {
            handler: Mutex::new(None),
            injector,
            threads: Mutex::new(Vec::new()),
            stopped: Arc::new(AtomicBool::new(false)),
            state: Mutex::new(HookState {
                mod_state: HashMap::new(),
                suppressed: HashMap::new(),
            }),
            mod_map: build_mod_map(),
            evdev_to_name: keydef::evdev_code_to_name(),
        }
    }

    fn current_modifiers(state: &HookState, mod_map: &HashMap<u16, Modifier>) -> Vec<Modifier> {
        let mut seen = HashSet::new();
        let mut mods = Vec::new();
        for code in state.mod_state.keys() {
            if let Some(m) = mod_map.get(code) {
                if seen.insert(*m) {
                    mods.push(*m);
                }
            }
        }
        mods
    }

    fn process_event(&self, event: &InputEvent) {
        if event.event_type() != EventType::KEY {
            return;
        }
        let code = event.code();
        let value = event.value();

        if self.mod_map.contains_key(&code) {
            {
                let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
                if value == 1 || value == 2 {
                    state.mod_state.insert(code, true);
                } else {
                    state.mod_state.remove(&code);
                }
            }
            if let Err(e) = self.injector.inject_event(code, value) {
                log::warn!("wayland hook: re-inject modifier failed: {e}");
            }
            return;
        }

        let Some(key_name) = self.evdev_to_name.get(&code).copied() else {
            if let Err(e) = self.injector.inject_event(code, value) {
                log::warn!("wayland hook: re-inject unknown key {code} failed: {e}");
            }
            return;
        };

        let mods = {
            let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            Self::current_modifiers(&state, &self.mod_map)
        };

        if value == 0 {
            let was_suppressed = self
                .state
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .suppressed
                .remove(&code)
                .unwrap_or(false);
            if was_suppressed {
                return;
            }
            if let Some(handler) = self
                .handler
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .as_ref()
            {
                handler(KeyEvent {
                    event_type: KeyEventType::Release,
                    key_name: key_name.to_string(),
                    modifiers: mods,
                });
            }
            if let Err(e) = self.injector.inject_event(code, value) {
                log::warn!("wayland hook: re-inject release failed: {e}");
            }
            return;
        }

        let was_suppressed = self
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .suppressed
            .get(&code)
            .copied()
            .unwrap_or(false);
        if was_suppressed && value == 2 {
            return;
        }

        let ev = KeyEvent {
            event_type: KeyEventType::Press,
            key_name: key_name.to_string(),
            modifiers: mods,
        };
        let intercepted = self
            .handler
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .map(|handler| handler(ev))
            .unwrap_or(false);

        if intercepted {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            state.suppressed.insert(code, true);
        } else if let Err(e) = self.injector.inject_event(code, value) {
            log::warn!("wayland hook: re-inject press failed: {e}");
        }
    }
}

impl KeyboardHook for WaylandHook {
    fn start(&self) -> Result<()> {
        self.stopped.store(false, Ordering::SeqCst);
        let mut opened = 0usize;
        let mut threads = Vec::new();
        for (path, mut dev) in enumerate() {
            let device_name = dev.name().unwrap_or("").to_string();
            if !is_keyboard(&dev) {
                continue;
            }
            if let Err(e) = dev.grab() {
                log::error!(
                    "wayland hook: failed to grab {} ({}): {e}",
                    path.display(),
                    device_name
                );
                continue;
            }
            if let Err(e) = set_nonblocking(&dev) {
                log::warn!(
                    "wayland hook: failed to set nonblocking on {}: {e}",
                    path.display()
                );
            }
            log::info!(
                "wayland hook: grabbed keyboard device {} ({})",
                path.display(),
                device_name
            );
            opened += 1;
            let hook_ptr = self as *const WaylandHook as usize;
            let stopped = Arc::clone(&self.stopped);
            let thread_path = path.clone();
            let handle = std::thread::Builder::new()
                .name("happyboard-wayland-read".to_string())
                .spawn(move || {
                    // SAFETY: WaylandHook is held by Arc in the runtime and Stop joins this thread
                    // before the hook can be dropped.
                    let hook = unsafe { &*(hook_ptr as *const WaylandHook) };
                    let mut dev = dev;
                    loop {
                        if stopped.load(Ordering::Relaxed) {
                            break;
                        }
                        match dev.fetch_events() {
                            Ok(events) => {
                                for event in events {
                                    hook.process_event(&event);
                                }
                            }
                            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                                std::thread::sleep(Duration::from_millis(5));
                            }
                            Err(e) => {
                                if !stopped.load(Ordering::Relaxed) {
                                    log::error!(
                                        "wayland hook: read error from {}: {e}",
                                        thread_path.display()
                                    );
                                }
                                break;
                            }
                        }
                    }
                    let _ = dev.ungrab();
                })
                .context("failed to spawn wayland read thread")?;
            threads.push(handle);
        }
        if opened == 0 {
            bail!("no keyboard devices found in /dev/input");
        }
        *self.threads.lock().unwrap_or_else(|e| e.into_inner()) = threads;
        Ok(())
    }

    fn stop(&self) -> Result<()> {
        if self.stopped.swap(true, Ordering::SeqCst) {
            return Ok(());
        }
        let threads: Vec<_> = self
            .threads
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .drain(..)
            .collect();
        for handle in threads {
            let _ = handle.join();
        }
        log::info!("wayland hook: stopped");
        Ok(())
    }

    fn update_grabs(&self, _combos: &[KeyCombo]) -> Result<()> {
        // Wayland grabs the whole device via EVIOCGRAB; per-combo grabs are unused.
        // Action and toggle matching is performed by Dispatcher on every event.
        Ok(())
    }

    fn set_toggle_grab(&self, _combo: &KeyCombo) -> Result<()> {
        // Toggle keys are matched by Dispatcher; the device stays grabbed by this hook.
        Ok(())
    }

    fn pause(&self) -> Result<()> {
        Ok(())
    }

    fn resume(&self) -> Result<()> {
        Ok(())
    }

    fn set_handler(&self, handler: EventHandler) {
        *self.handler.lock().unwrap_or_else(|e| e.into_inner()) = Some(handler);
    }
}

const FOCUS_POLL_INTERVAL: Duration = Duration::from_millis(500);

pub struct WaylandMonitor {
    stopped: Arc<AtomicBool>,
    thread: Mutex<Option<std::thread::JoinHandle<()>>>,
}

impl WaylandMonitor {
    pub fn new() -> Self {
        Self {
            stopped: Arc::new(AtomicBool::new(false)),
            thread: Mutex::new(None),
        }
    }
}

impl Default for WaylandMonitor {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Deserialize, Default)]
struct HyprlandWindow {
    #[serde(default)]
    class: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    pid: i32,
}

#[derive(Deserialize, Default)]
struct SwayWindowProps {
    #[serde(default)]
    class: String,
}

#[derive(Deserialize, Default)]
struct SwayNode {
    #[serde(default)]
    focused: bool,
    #[serde(default)]
    name: String,
    #[serde(default)]
    app_id: String,
    #[serde(default)]
    pid: i32,
    #[serde(default)]
    nodes: Vec<SwayNode>,
    #[serde(default)]
    floating_nodes: Vec<SwayNode>,
    #[serde(default)]
    window_properties: Option<SwayWindowProps>,
}

fn process_name_from_pid(pid: i32) -> String {
    if pid <= 0 {
        return String::new();
    }
    std::fs::read_to_string(format!("/proc/{pid}/comm"))
        .map(|s| s.trim().to_string())
        .unwrap_or_default()
}

fn detect_hyprland() -> Result<WindowInfo> {
    let output = Command::new("hyprctl")
        .args(["activewindow", "-j"])
        .output()
        .map_err(|e| anyhow!("hyprctl activewindow: {e}"))?;
    let hw: HyprlandWindow =
        serde_json::from_slice(&output.stdout).map_err(|e| anyhow!("parse hyprctl output: {e}"))?;
    Ok(WindowInfo {
        title: hw.title,
        app_id: hw.class,
        process_name: process_name_from_pid(hw.pid),
        pid: hw.pid,
        ..Default::default()
    })
}

fn find_focused_sway_node(node: &SwayNode) -> Option<&SwayNode> {
    if node.focused {
        return Some(node);
    }
    for child in &node.nodes {
        if let Some(found) = find_focused_sway_node(child) {
            return Some(found);
        }
    }
    for child in &node.floating_nodes {
        if let Some(found) = find_focused_sway_node(child) {
            return Some(found);
        }
    }
    None
}

fn detect_sway() -> Result<WindowInfo> {
    let output = Command::new("swaymsg")
        .args(["-t", "get_tree"])
        .output()
        .map_err(|e| anyhow!("swaymsg get_tree: {e}"))?;
    let root: SwayNode =
        serde_json::from_slice(&output.stdout).map_err(|e| anyhow!("parse swaymsg output: {e}"))?;
    let Some(focused) = find_focused_sway_node(&root) else {
        return Ok(WindowInfo::default());
    };
    let app_id = if focused.app_id.is_empty() {
        focused
            .window_properties
            .as_ref()
            .map(|p| p.class.clone())
            .unwrap_or_default()
    } else {
        focused.app_id.clone()
    };
    Ok(WindowInfo {
        title: focused.name.clone(),
        app_id,
        process_name: process_name_from_pid(focused.pid),
        pid: focused.pid,
        ..Default::default()
    })
}

fn detect_window() -> Option<WindowInfo> {
    let desktop = std::env::var("XDG_CURRENT_DESKTOP")
        .unwrap_or_default()
        .to_lowercase();
    let result = if desktop.contains("hyprland") {
        detect_hyprland()
    } else if desktop.contains("sway") {
        detect_sway()
    } else {
        Ok(WindowInfo::default())
    };
    match result {
        Ok(info) => Some(info),
        Err(e) => {
            log::debug!("wayland monitor: detect error: {e}");
            None
        }
    }
}

fn window_info_equal(a: &WindowInfo, b: &WindowInfo) -> bool {
    a.title == b.title && a.app_id == b.app_id && a.process_name == b.process_name && a.pid == b.pid
}

impl WindowFocusMonitor for WaylandMonitor {
    fn start(&self, on_change: FocusCallback) -> Result<()> {
        self.stopped.store(false, Ordering::SeqCst);
        let stopped = Arc::clone(&self.stopped);
        let handle = std::thread::Builder::new()
            .name("happyboard-wayland-monitor".to_string())
            .spawn(move || {
                let mut current = WindowInfo::default();
                while !stopped.load(Ordering::Relaxed) {
                    std::thread::sleep(FOCUS_POLL_INTERVAL);
                    if stopped.load(Ordering::Relaxed) {
                        break;
                    }
                    let Some(win) = detect_window() else {
                        continue;
                    };
                    if !window_info_equal(&current, &win) {
                        current = win.clone();
                        on_change(win);
                    }
                }
            })
            .context("failed to spawn wayland monitor")?;
        *self.thread.lock().unwrap_or_else(|e| e.into_inner()) = Some(handle);
        Ok(())
    }

    fn stop(&self) -> Result<()> {
        self.stopped.store(true, Ordering::SeqCst);
        if let Some(handle) = self.thread.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = handle.join();
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shifted_char_maps_ascii_symbols() {
        assert_eq!(shifted_char('!'), ("1", true));
        assert_eq!(shifted_char('-'), ("minus", false));
        assert_eq!(shifted_char('_'), ("minus", true));
        assert_eq!(shifted_char('~'), ("backtick", true));
        assert_eq!(shifted_char('é'), ("", false));
    }

    #[test]
    fn sway_node_traversal_finds_focused_leaf() {
        let json = r#"{
            "type": "root",
            "nodes": [
                {"type": "output", "nodes": [
                    {"type": "con", "app_id": "foot", "name": "term", "focused": false},
                    {"type": "con", "app_id": "code", "name": "edit", "focused": true, "pid": 42}
                ]}
            ]
        }"#;
        let root: SwayNode = serde_json::from_str(json).unwrap();
        let focused = find_focused_sway_node(&root).unwrap();
        assert_eq!(focused.app_id, "code");
        assert_eq!(focused.pid, 42);
    }

    #[test]
    fn sway_window_props_class_fallback() {
        let json = r#"{
            "type": "root",
            "nodes": [
                {"type": "con", "name": "xterm", "focused": true, "window_properties": {"class": "XTerm"}}
            ]
        }"#;
        let root: SwayNode = serde_json::from_str(json).unwrap();
        let focused = find_focused_sway_node(&root).unwrap();
        assert!(focused.app_id.is_empty());
        assert_eq!(focused.window_properties.as_ref().unwrap().class, "XTerm");
    }

    #[test]
    fn window_info_equality_compares_all_fields() {
        let a = WindowInfo {
            title: "t".into(),
            app_id: "a".into(),
            process_name: "p".into(),
            pid: 1,
            ..Default::default()
        };
        let mut b = a.clone();
        assert!(window_info_equal(&a, &b));
        b.pid = 2;
        assert!(!window_info_equal(&a, &b));
    }
}
