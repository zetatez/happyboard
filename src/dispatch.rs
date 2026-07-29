use crate::hook::{KeyCombo, KeyEvent, KeyEventType, KeyboardHook};
use crate::keydef;
use crate::profile::ProfileManager;
use std::sync::{Arc, Mutex};

pub struct Dispatcher {
    enabled: Mutex<bool>,
    toggle_key_str: Mutex<String>,
    hook: Arc<dyn KeyboardHook>,
    profiles: Arc<ProfileManager>,
}

impl Dispatcher {
    pub fn new(hook: Arc<dyn KeyboardHook>, profiles: Arc<ProfileManager>) -> Self {
        Self {
            enabled: Mutex::new(false),
            toggle_key_str: Mutex::new(String::new()),
            hook,
            profiles,
        }
    }

    pub fn init(&self, enabled: bool, toggle_key: &KeyCombo) {
        if let Ok(mut guard) = self.enabled.lock() {
            *guard = enabled;
        }
        let toggle_key_str = match keydef::normalize_combo(toggle_key) {
            Ok(normalized) => keydef::combo_key(&normalized),
            Err(e) => {
                log::warn!("dispatcher: invalid toggle key, toggle disabled: {e}");
                String::new()
            }
        };
        if let Ok(mut guard) = self.toggle_key_str.lock() {
            *guard = toggle_key_str;
        }
    }

    pub fn handle_event(&self, ev: &KeyEvent) -> bool {
        let toggle_key_str = self
            .toggle_key_str
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if !toggle_key_str.is_empty() && ev.event_type == KeyEventType::Press {
            let combo = KeyCombo::new(ev.modifiers.clone(), ev.key_name.clone());
            if let Ok(normalized) = keydef::normalize_combo(&combo) {
                if keydef::combo_key(&normalized) == toggle_key_str {
                    self.toggle_hijack();
                    return true;
                }
            }
        }

        let enabled = *self.enabled.lock().unwrap_or_else(|e| e.into_inner());
        if !enabled {
            return false;
        }

        let active = self.profiles.active();
        if self.dispatch(ev, active.as_deref()) {
            return true;
        }

        let default = self.profiles.default();
        if let Some(default_rules) = default.as_ref() {
            let same = active
                .as_ref()
                .map(|a| a.profile.name == default_rules.profile.name)
                .unwrap_or(false);
            if !same {
                return self.dispatch(ev, Some(default_rules.as_ref()));
            }
        }
        false
    }

    fn dispatch(&self, ev: &KeyEvent, rules: Option<&crate::profile::ActiveRules>) -> bool {
        let Some(rules) = rules else {
            return false;
        };
        if let Some(action) = rules.actions.match_event(ev) {
            log::debug!(
                "dispatcher: action matched: {} (type={:?})",
                action.trigger.key,
                action.action_type
            );
            rules.actions.execute(action);
            return true;
        }
        false
    }

    fn toggle_hijack(&self) {
        let enabled = {
            let mut guard = self.enabled.lock().unwrap_or_else(|e| e.into_inner());
            *guard = !*guard;
            *guard
        };
        if enabled {
            log::info!("dispatcher: hijack enabled");
            if let Err(e) = self.hook.resume() {
                log::error!("dispatcher: hook resume failed: {e}");
            }
        } else {
            log::info!("dispatcher: hijack disabled");
            if let Err(e) = self.hook.pause() {
                log::error!("dispatcher: hook pause failed: {e}");
            }
        }
    }

    pub fn is_enabled(&self) -> bool {
        *self.enabled.lock().unwrap_or_else(|e| e.into_inner())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{ActionRule, ActionType, Profile};
    use crate::inject::KeyInjector;
    use anyhow::Result;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct FakeHook {
        pause_calls: AtomicUsize,
        resume_calls: AtomicUsize,
    }

    impl FakeHook {
        fn new() -> Self {
            Self {
                pause_calls: AtomicUsize::new(0),
                resume_calls: AtomicUsize::new(0),
            }
        }
    }

    impl KeyboardHook for FakeHook {
        fn start(&self) -> Result<()> {
            Ok(())
        }
        fn stop(&self) -> Result<()> {
            Ok(())
        }
        fn update_grabs(&self, _: &[KeyCombo]) -> Result<()> {
            Ok(())
        }
        fn set_toggle_grab(&self, _: &KeyCombo) -> Result<()> {
            Ok(())
        }
        fn pause(&self) -> Result<()> {
            self.pause_calls.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
        fn resume(&self) -> Result<()> {
            self.resume_calls.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
        fn set_handler(&self, _: crate::hook::EventHandler) {}
    }

    struct NoopInjector;
    impl KeyInjector for NoopInjector {
        fn tap_key(&self, _: &str) -> Result<()> {
            Ok(())
        }
        fn type_text(&self, _: &str, _: i32) -> Result<()> {
            Ok(())
        }
        fn close(&self) -> Result<()> {
            Ok(())
        }
    }

    fn profiles_with_action(trigger: &str) -> Arc<ProfileManager> {
        let profile = Profile {
            name: "default".to_string(),
            is_default: true,
            actions: vec![ActionRule {
                trigger: KeyCombo::parse(trigger).unwrap(),
                action_type: Some(ActionType::Shell),
                command: "true".to_string(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let mut pm = ProfileManager::new(vec![profile], Arc::new(NoopInjector));
        pm.init();
        Arc::new(pm)
    }

    fn press(key: &str, mods: Vec<crate::hook::Modifier>) -> KeyEvent {
        KeyEvent {
            event_type: KeyEventType::Press,
            key_name: key.to_string(),
            modifiers: mods,
        }
    }

    #[test]
    fn toggle_key_always_works_even_when_disabled() {
        let hook = Arc::new(FakeHook::new());
        let pm = profiles_with_action("f1");
        let dispatcher = Dispatcher::new(hook.clone(), pm);
        dispatcher.init(false, &KeyCombo::parse("ctrl+shift+x").unwrap());

        assert!(!dispatcher.is_enabled());
        let handled = dispatcher.handle_event(&press(
            "x",
            vec![crate::hook::Modifier::Ctrl, crate::hook::Modifier::Shift],
        ));
        assert!(handled);
        assert!(dispatcher.is_enabled());
        assert_eq!(hook.resume_calls.load(Ordering::SeqCst), 1);

        let handled = dispatcher.handle_event(&press(
            "x",
            vec![crate::hook::Modifier::Ctrl, crate::hook::Modifier::Shift],
        ));
        assert!(handled);
        assert!(!dispatcher.is_enabled());
        assert_eq!(hook.pause_calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn disabled_dispatcher_lets_actions_pass() {
        let hook = Arc::new(FakeHook::new());
        let pm = profiles_with_action("f1");
        let dispatcher = Dispatcher::new(hook, pm);
        dispatcher.init(false, &KeyCombo::parse("ctrl+shift+x").unwrap());
        assert!(!dispatcher.handle_event(&press("f1", vec![])));
    }

    #[test]
    fn enabled_dispatcher_consumes_matching_action_and_releases_others() {
        let hook = Arc::new(FakeHook::new());
        let pm = profiles_with_action("f1");
        let dispatcher = Dispatcher::new(hook, pm);
        dispatcher.init(true, &KeyCombo::parse("ctrl+shift+x").unwrap());
        assert!(dispatcher.handle_event(&press("f1", vec![])));
        assert!(!dispatcher.handle_event(&press("f2", vec![])));
        // Release events never match actions.
        let release = KeyEvent {
            event_type: KeyEventType::Release,
            key_name: "f1".to_string(),
            modifiers: vec![],
        };
        assert!(!dispatcher.handle_event(&release));
    }

    #[test]
    fn invalid_toggle_key_disables_toggle_only() {
        let hook = Arc::new(FakeHook::new());
        let pm = profiles_with_action("f1");
        let dispatcher = Dispatcher::new(hook, pm);
        dispatcher.init(true, &KeyCombo::new(vec![], "bogus"));
        assert!(dispatcher.handle_event(&press("f1", vec![])));
        assert!(dispatcher.is_enabled());
    }

    #[test]
    fn dispatch_uses_default_rule_set_in_other_profile() {
        // Build two profiles where default has f2 and the "other" profile (matched by app_id) has f1.
        let default_profile = Profile {
            name: "default".to_string(),
            is_default: true,
            actions: vec![ActionRule {
                trigger: KeyCombo::parse("f2").unwrap(),
                action_type: Some(ActionType::Shell),
                command: "true".to_string(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let other = Profile {
            name: "other".to_string(),
            r#match: vec![crate::config::AppMatcher {
                app_id: "Code".to_string(),
                ..Default::default()
            }],
            actions: vec![ActionRule {
                trigger: KeyCombo::parse("f1").unwrap(),
                action_type: Some(ActionType::Shell),
                command: "true".to_string(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let mut pm = ProfileManager::new(vec![default_profile, other], Arc::new(NoopInjector));
        pm.init();
        pm.on_window_focus(crate::window::WindowInfo {
            app_id: "Code".to_string(),
            ..Default::default()
        });
        assert_eq!(pm.active().unwrap().profile.name, "other");
        let pm = Arc::new(pm);
        let dispatcher = Dispatcher::new(Arc::new(FakeHook::new()), pm);
        dispatcher.init(true, &KeyCombo::default());
        // Active "other" profile handles f1; default profile fallback handles f2.
        assert!(dispatcher.handle_event(&press("f1", vec![])));
        assert!(dispatcher.handle_event(&press("f2", vec![])));
        assert!(!dispatcher.handle_event(&press("f9", vec![])));
    }
}
