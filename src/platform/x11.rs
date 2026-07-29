use crate::hook::{EventHandler, KeyCombo, KeyEvent, KeyEventType, KeyboardHook, Modifier};
use crate::inject::KeyInjector;
use crate::keydef;
use crate::window::{FocusCallback, WindowFocusMonitor, WindowInfo};
use anyhow::{anyhow, bail, Context, Result};
use std::collections::HashMap;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use x11rb::connection::Connection;
use x11rb::protocol::xproto::{
    Allow, AtomEnum, ConnectionExt as _, GrabMode, KeyButMask, ModMask, Window,
};
use x11rb::protocol::xtest::ConnectionExt as _;
use x11rb::protocol::Event;
use x11rb::rust_connection::RustConnection;

const KEY_PRESS: u8 = 2;
const KEY_RELEASE: u8 = 3;
const LOCK_MASK: u16 = 1 << 1;
const MOD2_MASK: u16 = 1 << 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct GrabEntry {
    keycode: u8,
    modmask: u16,
}

fn mod_variants(base: u16) -> [u16; 4] {
    [
        base,
        base | LOCK_MASK,
        base | MOD2_MASK,
        base | LOCK_MASK | MOD2_MASK,
    ]
}

fn open_display() -> Result<RustConnection> {
    RustConnection::connect(None)
        .map(|(conn, _)| conn)
        .map_err(|e| anyhow!("cannot open X display: {e}"))
}

fn root_window(conn: &RustConnection) -> Window {
    conn.setup()
        .roots
        .first()
        .map(|s| s.root)
        .unwrap_or_default()
}

fn sym_to_name() -> &'static HashMap<u32, &'static str> {
    static MAP: std::sync::OnceLock<HashMap<u32, &'static str>> = std::sync::OnceLock::new();
    MAP.get_or_init(|| {
        let mut m = HashMap::new();
        for (name, mapping) in keydef::key_map() {
            m.entry(mapping.x11_sym).or_insert(*name);
        }
        m
    })
}

fn state_to_mods(state: KeyButMask) -> Vec<Modifier> {
    let raw = u16::from(state);
    let mut mods = Vec::new();
    if raw & u16::from(KeyButMask::CONTROL) != 0 {
        mods.push(Modifier::Ctrl);
    }
    if raw & u16::from(KeyButMask::SHIFT) != 0 {
        mods.push(Modifier::Shift);
    }
    if raw & u16::from(KeyButMask::MOD1) != 0 {
        mods.push(Modifier::Alt);
    }
    if raw & u16::from(KeyButMask::MOD4) != 0 {
        mods.push(Modifier::Super);
    }
    if raw & u16::from(KeyButMask::MOD3) != 0 {
        mods.push(Modifier::Hyper);
    }
    mods
}

struct KeyMapCache {
    min_keycode: u8,
    keysyms_per_keycode: usize,
    keysyms: Vec<u32>,
    sym_to_keycode: HashMap<u32, u8>,
    keycode_to_sym: HashMap<u8, u32>,
}

impl KeyMapCache {
    fn load(conn: &RustConnection) -> Result<Self> {
        let setup = conn.setup();
        let min_keycode = setup.min_keycode;
        let count = (setup.max_keycode.saturating_sub(min_keycode)).saturating_add(1);
        let reply = conn
            .get_keyboard_mapping(min_keycode, count)
            .context("GetKeyboardMapping failed")?
            .reply()
            .context("GetKeyboardMapping reply failed")?;
        let keysyms_per_keycode = reply.keysyms_per_keycode as usize;
        let mut sym_to_keycode = HashMap::new();
        let mut keycode_to_sym = HashMap::new();
        if keysyms_per_keycode > 0 {
            for (idx, chunk) in reply.keysyms.chunks(keysyms_per_keycode).enumerate() {
                let keycode = min_keycode.saturating_add(idx as u8);
                for (col, sym) in chunk.iter().enumerate() {
                    if *sym != 0 {
                        sym_to_keycode.entry(*sym).or_insert(keycode);
                        if col == 0 {
                            keycode_to_sym.entry(keycode).or_insert(*sym);
                        }
                    }
                }
            }
        }
        Ok(Self {
            min_keycode,
            keysyms_per_keycode,
            keysyms: reply.keysyms,
            sym_to_keycode,
            keycode_to_sym,
        })
    }

    fn keysym_to_keycode(&self, sym: u32) -> Option<u8> {
        if let Some(code) = self.sym_to_keycode.get(&sym) {
            return Some(*code);
        }
        if self.keysyms_per_keycode == 0 || self.keysyms.is_empty() {
            return None;
        }
        self.keysyms
            .chunks(self.keysyms_per_keycode)
            .position(|chunk| chunk.contains(&sym))
            .map(|idx| self.min_keycode.saturating_add(idx as u8))
    }

    fn keycode_to_keysym(&self, keycode: u8) -> Option<u32> {
        self.keycode_to_sym.get(&keycode).copied()
    }
}

struct HookState {
    toggle_grab: Option<GrabEntry>,
    mapping_grabs: Vec<GrabEntry>,
    paused: bool,
}

struct HookInner {
    conn: RustConnection,
    root: Window,
    keymap: Mutex<KeyMapCache>,
    handler: Mutex<Option<EventHandler>>,
    state: Mutex<HookState>,
    stopped: AtomicBool,
}

impl HookInner {
    fn refresh_keymap(&self) {
        if let Ok(new_map) = KeyMapCache::load(&self.conn) {
            if let Ok(mut guard) = self.keymap.lock() {
                *guard = new_map;
            }
        }
    }

    fn make_grab_entry(&self, combo: &KeyCombo) -> Result<GrabEntry> {
        let sym = keydef::x11_key_sym(&combo.key)?;
        let keycode = {
            let keymap = self.keymap.lock().unwrap_or_else(|e| e.into_inner());
            keymap.keysym_to_keycode(sym)
        }
        .ok_or_else(|| anyhow!("no keycode for key {:?}", combo.key))?;
        Ok(GrabEntry {
            keycode,
            modmask: keydef::x11_modifier_mask(&combo.modifiers),
        })
    }

    fn grab_entry(&self, entry: &GrabEntry) -> bool {
        let mut successes = 0;
        for mask in mod_variants(entry.modmask) {
            let result = self
                .conn
                .grab_key(
                    false,
                    self.root,
                    ModMask::from(mask),
                    entry.keycode,
                    GrabMode::ASYNC,
                    GrabMode::SYNC,
                )
                .map_err(|e| anyhow!(e.to_string()))
                .and_then(|cookie| cookie.check().map_err(|e| anyhow!(e.to_string())));
            match result {
                Ok(()) => successes += 1,
                Err(e) => log::debug!(
                    "XGrabKey variant 0x{:x} failed ({}), skipping variant",
                    mask,
                    e
                ),
            }
        }
        if successes == 0 {
            log::warn!("XGrabKey failed for all modifier variants");
            return false;
        }
        true
    }

    fn ungrab_entry(&self, entry: &GrabEntry) {
        for mask in mod_variants(entry.modmask) {
            let _ = self
                .conn
                .ungrab_key(entry.keycode, self.root, ModMask::from(mask));
        }
    }

    fn release_all_grabs(&self) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        for entry in state.mapping_grabs.iter() {
            self.ungrab_entry(entry);
        }
        state.mapping_grabs.clear();
        if let Some(entry) = state.toggle_grab.take() {
            self.ungrab_entry(&entry);
        }
        let _ = self.conn.flush();
    }

    fn event_loop(self: Arc<Self>) {
        while !self.stopped.load(Ordering::Relaxed) {
            let event = match self.conn.poll_for_event() {
                Ok(Some(ev)) => ev,
                Ok(None) => {
                    std::thread::sleep(Duration::from_millis(50));
                    continue;
                }
                Err(e) => {
                    log::error!("x11 hook: poll error: {e}");
                    std::thread::sleep(Duration::from_millis(100));
                    continue;
                }
            };

            if let Event::MappingNotify(_) = event {
                self.refresh_keymap();
                continue;
            }

            let (event_type, detail, state) = match event {
                Event::KeyPress(ev) => (KEY_PRESS, ev.detail, ev.state),
                Event::KeyRelease(ev) => (KEY_RELEASE, ev.detail, ev.state),
                _ => {
                    let _ = self.conn.allow_events(Allow::ASYNC_KEYBOARD, 0u32);
                    let _ = self.conn.flush();
                    continue;
                }
            };

            let key_name = {
                let keymap = self.keymap.lock().unwrap_or_else(|e| e.into_inner());
                keymap
                    .keycode_to_keysym(detail)
                    .and_then(|sym| sym_to_name().get(&sym).copied())
            };

            let Some(key_name) = key_name else {
                let _ = self.conn.allow_events(Allow::REPLAY_KEYBOARD, 0u32);
                let _ = self.conn.flush();
                continue;
            };

            let event = KeyEvent {
                event_type: if event_type == KEY_PRESS {
                    KeyEventType::Press
                } else {
                    KeyEventType::Release
                },
                key_name: key_name.to_string(),
                modifiers: state_to_mods(state),
            };

            let intercepted = self
                .handler
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .as_ref()
                .map(|handler| handler(event))
                .unwrap_or(false);

            if intercepted {
                let _ = self.conn.allow_events(Allow::ASYNC_KEYBOARD, 0u32);
            } else {
                let _ = self.conn.allow_events(Allow::REPLAY_KEYBOARD, 0u32);
            }
            let _ = self.conn.flush();
        }
    }
}

pub struct X11Hook {
    inner: Arc<HookInner>,
    thread: Mutex<Option<std::thread::JoinHandle<()>>>,
}

impl X11Hook {
    pub fn new() -> Result<Self> {
        let conn = open_display()?;
        let root = root_window(&conn);
        let keymap = KeyMapCache::load(&conn)?;
        Ok(Self {
            inner: Arc::new(HookInner {
                conn,
                root,
                keymap: Mutex::new(keymap),
                handler: Mutex::new(None),
                state: Mutex::new(HookState {
                    toggle_grab: None,
                    mapping_grabs: Vec::new(),
                    paused: false,
                }),
                stopped: AtomicBool::new(false),
            }),
            thread: Mutex::new(None),
        })
    }
}

impl KeyboardHook for X11Hook {
    fn start(&self) -> Result<()> {
        self.inner.stopped.store(false, Ordering::SeqCst);
        let inner = Arc::clone(&self.inner);
        let handle = std::thread::Builder::new()
            .name("happyboard-x11-hook".to_string())
            .spawn(move || inner.event_loop())
            .context("failed to spawn x11 event loop")?;
        *self.thread.lock().unwrap_or_else(|e| e.into_inner()) = Some(handle);
        Ok(())
    }

    fn stop(&self) -> Result<()> {
        self.inner.stopped.store(true, Ordering::SeqCst);
        self.inner.release_all_grabs();
        if let Some(handle) = self.thread.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = handle.join();
        }
        Ok(())
    }

    fn update_grabs(&self, combos: &[KeyCombo]) -> Result<()> {
        let mut state = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
        for entry in state.mapping_grabs.iter() {
            self.inner.ungrab_entry(entry);
        }
        state.mapping_grabs.clear();
        for combo in combos {
            let entry = match self.inner.make_grab_entry(combo) {
                Ok(entry) => entry,
                Err(e) => {
                    log::warn!("failed to grab {}: {e}", keydef::combo_key(combo));
                    continue;
                }
            };
            if self.inner.grab_entry(&entry) {
                state.mapping_grabs.push(entry);
            }
        }
        let _ = self.inner.conn.flush();
        Ok(())
    }

    fn set_toggle_grab(&self, combo: &KeyCombo) -> Result<()> {
        let mut state = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = state.toggle_grab.take() {
            self.inner.ungrab_entry(&entry);
        }
        let entry = self.inner.make_grab_entry(combo)?;
        self.inner.grab_entry(&entry);
        state.toggle_grab = Some(entry);
        log::debug!("toggle grab set: {}", keydef::combo_key(combo));
        Ok(())
    }

    fn pause(&self) -> Result<()> {
        let mut state = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.paused {
            return Ok(());
        }
        state.paused = true;
        for entry in state.mapping_grabs.iter() {
            self.inner.ungrab_entry(entry);
        }
        let _ = self.inner.conn.flush();
        log::info!("keyboard hook paused");
        Ok(())
    }

    fn resume(&self) -> Result<()> {
        let mut state = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
        if !state.paused {
            return Ok(());
        }
        state.paused = false;
        for entry in state.mapping_grabs.iter() {
            self.inner.grab_entry(entry);
        }
        let _ = self.inner.conn.flush();
        log::info!("keyboard hook resumed");
        Ok(())
    }

    fn set_handler(&self, handler: EventHandler) {
        *self.inner.handler.lock().unwrap_or_else(|e| e.into_inner()) = Some(handler);
    }
}

pub struct X11Injector {
    conn: Arc<RustConnection>,
    root: Window,
}

impl X11Injector {
    pub fn new() -> Result<Self> {
        let conn = Arc::new(open_display()?);
        let root = root_window(&conn);
        Ok(Self { conn, root })
    }

    fn key_name_to_code(&self, name: &str) -> Result<u8> {
        let sym = keydef::x11_key_sym(name)?;
        let keymap = KeyMapCache::load(&self.conn)?;
        keymap
            .keysym_to_keycode(sym)
            .ok_or_else(|| anyhow!("no keycode for key {:?}", name))
    }

    fn fake_key(&self, press: bool, key_name: &str) -> Result<()> {
        let code = self.key_name_to_code(key_name)?;
        let kind = if press { KEY_PRESS } else { KEY_RELEASE };
        self.conn
            .xtest_fake_input(kind, code, 0, self.root, 0, 0, 0)
            .context("XTestFakeKeyEvent failed")?;
        self.conn.flush()?;
        Ok(())
    }
}

impl KeyInjector for X11Injector {
    fn tap_key(&self, key_name: &str) -> Result<()> {
        self.fake_key(true, key_name)?;
        self.fake_key(false, key_name)
    }

    fn type_text(&self, text: &str, delay_ms: i32) -> Result<()> {
        let prev_primary = read_clipboard("primary").unwrap_or_default();
        let prev_clipboard = read_clipboard("clipboard").unwrap_or_default();

        if set_clipboard("primary", text.as_bytes()).is_err() {
            let args = xdotool_type_args(text, delay_ms);
            let status = Command::new("xdotool").args(&args).status();
            return match status {
                Ok(s) if s.success() => Ok(()),
                Ok(s) => bail!("xdotool type failed with status {:?}", s.code()),
                Err(e) => Err(anyhow!("xdotool type failed: {e}")),
            };
        }
        let _ = set_clipboard("clipboard", text.as_bytes());
        std::thread::sleep(Duration::from_millis(30));
        let _ = Command::new("xdotool")
            .args(["key", "Shift+Insert"])
            .status();
        std::thread::sleep(Duration::from_millis(50));

        if !prev_primary.is_empty() {
            let _ = set_clipboard("primary", &prev_primary);
        }
        if !prev_clipboard.is_empty() {
            let _ = set_clipboard("clipboard", &prev_clipboard);
        }
        Ok(())
    }

    fn close(&self) -> Result<()> {
        Ok(())
    }
}

fn xdotool_type_args(text: &str, delay_ms: i32) -> Vec<String> {
    let mut args = vec!["type".to_string()];
    if delay_ms > 0 {
        args.push("--delay".to_string());
        args.push(delay_ms.to_string());
    }
    args.push("--".to_string());
    args.push(text.to_string());
    args
}

fn read_clipboard(selection: &str) -> Option<Vec<u8>> {
    Command::new("xclip")
        .args(["-o", "-selection", selection])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| o.stdout)
}

fn set_clipboard(selection: &str, data: &[u8]) -> Result<()> {
    use std::io::Write;
    let mut child = Command::new("xclip")
        .args(["-selection", selection])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(data)?;
    }
    let status = child.wait()?;
    if !status.success() {
        bail!("xclip exited with status {:?}", status.code());
    }
    Ok(())
}

const FOCUS_POLL_INTERVAL: Duration = Duration::from_millis(300);

struct MonitorInner {
    conn: RustConnection,
    stopped: AtomicBool,
}

impl MonitorInner {
    fn get_window_property(&self, window: Window, name: &str) -> String {
        let atom = match self
            .conn
            .intern_atom(false, name.as_bytes())
            .ok()
            .and_then(|c| c.reply().ok())
        {
            Some(reply) if reply.atom != 0 => reply.atom,
            _ => return String::new(),
        };
        let prop = match self
            .conn
            .get_property(false, window, atom, AtomEnum::ANY, 0, 1024)
            .ok()
            .and_then(|c| c.reply().ok())
        {
            Some(prop) => prop,
            None => return String::new(),
        };
        if prop.format == 32 {
            let value = prop.value32().and_then(|mut it| it.next()).unwrap_or(0);
            return value.to_string();
        }
        if prop.format != 8 {
            return String::new();
        }
        let raw: Vec<u8> = prop.value8().map(|it| it.collect()).unwrap_or_default();
        let end = raw.iter().position(|&b| b == 0).unwrap_or(raw.len());
        String::from_utf8_lossy(&raw[..end]).to_string()
    }

    fn get_wm_class(&self, window: Window) -> String {
        let prop = match self
            .conn
            .get_property(false, window, AtomEnum::WM_CLASS, AtomEnum::STRING, 0, 1024)
            .ok()
            .and_then(|c| c.reply().ok())
        {
            Some(prop) => prop,
            None => return String::new(),
        };
        if prop.format != 8 {
            return String::new();
        }
        let raw: Vec<u8> = prop.value8().map(|it| it.collect()).unwrap_or_default();
        let mut parts = raw
            .split(|&b| b == 0)
            .map(|s| String::from_utf8_lossy(s).to_string());
        let res_name = parts.next().unwrap_or_default();
        let res_class = parts.next().unwrap_or_default();
        if res_class.is_empty() {
            res_name
        } else {
            res_class
        }
    }

    fn process_name_from_pid(pid: i32) -> String {
        if pid <= 0 {
            return String::new();
        }
        std::fs::read_to_string(format!("/proc/{pid}/comm"))
            .map(|s| s.trim().to_string())
            .unwrap_or_default()
    }

    fn focused_window(&self) -> Option<WindowInfo> {
        let reply = self.conn.get_input_focus().ok()?.reply().ok()?;
        let focus = reply.focus;
        if focus == 0 || focus == 1 {
            return None;
        }
        let mut info = WindowInfo {
            window_id: focus as i64,
            ..Default::default()
        };
        info.title = self.get_window_property(focus, "_NET_WM_NAME");
        if info.title.is_empty() {
            info.title = self.get_window_property(focus, "WM_NAME");
        }
        let class = self.get_wm_class(focus);
        if !class.is_empty() {
            info.app_id = class;
        }
        let pid_str = self.get_window_property(focus, "_NET_WM_PID");
        if let Ok(pid) = pid_str.trim().parse::<i32>() {
            info.pid = pid;
            info.process_name = Self::process_name_from_pid(pid);
        }
        Some(info)
    }
}

pub struct X11Monitor {
    inner: Arc<MonitorInner>,
    thread: Mutex<Option<std::thread::JoinHandle<()>>>,
}

impl X11Monitor {
    pub fn new() -> Result<Self> {
        let conn = open_display()?;
        Ok(Self {
            inner: Arc::new(MonitorInner {
                conn,
                stopped: AtomicBool::new(false),
            }),
            thread: Mutex::new(None),
        })
    }
}

impl WindowFocusMonitor for X11Monitor {
    fn start(&self, on_change: FocusCallback) -> Result<()> {
        self.inner.stopped.store(false, Ordering::SeqCst);
        let inner = Arc::clone(&self.inner);
        let handle = std::thread::Builder::new()
            .name("happyboard-x11-monitor".to_string())
            .spawn(move || {
                let mut current: Option<WindowInfo> = None;
                while !inner.stopped.load(Ordering::Relaxed) {
                    std::thread::sleep(FOCUS_POLL_INTERVAL);
                    if inner.stopped.load(Ordering::Relaxed) {
                        break;
                    }
                    let Some(info) = inner.focused_window() else {
                        continue;
                    };
                    let changed = current
                        .as_ref()
                        .map(|cur| cur.window_id != info.window_id)
                        .unwrap_or(true);
                    if changed {
                        current = Some(info.clone());
                        on_change(info);
                    }
                }
            })
            .context("failed to spawn x11 monitor")?;
        *self.thread.lock().unwrap_or_else(|e| e.into_inner()) = Some(handle);
        Ok(())
    }

    fn stop(&self) -> Result<()> {
        self.inner.stopped.store(true, Ordering::SeqCst);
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
    fn mod_variants_include_lock_and_mod2() {
        let variants = mod_variants(0);
        assert_eq!(variants, [0, LOCK_MASK, MOD2_MASK, LOCK_MASK | MOD2_MASK]);
        let variants = mod_variants(1 << 2);
        assert_eq!(variants[0], 1 << 2);
        assert_eq!(variants[1], (1 << 2) | LOCK_MASK);
        assert_eq!(variants[2], (1 << 2) | MOD2_MASK);
        assert!(variants.contains(&((1 << 2) | LOCK_MASK | MOD2_MASK)));
    }

    #[test]
    fn state_to_mods_maps_x11_masks() {
        let mods = state_to_mods(
            KeyButMask::CONTROL | KeyButMask::SHIFT | KeyButMask::MOD1 | KeyButMask::MOD4,
        );
        assert_eq!(
            mods,
            vec![
                Modifier::Ctrl,
                Modifier::Shift,
                Modifier::Alt,
                Modifier::Super
            ]
        );
        assert!(state_to_mods(KeyButMask::default()).is_empty());
    }

    #[test]
    fn xdotool_type_args_include_delay_only_when_positive() {
        assert_eq!(xdotool_type_args("hi", 0), vec!["type", "--", "hi"]);
        assert_eq!(
            xdotool_type_args("hi", 25),
            vec!["type", "--delay", "25", "--", "hi"]
        );
    }
}
