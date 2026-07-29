use crate::config::{AppMatcher, Profile};
use crate::engine::{ActionEngine, InternalHandler};
use crate::hook::KeyEvent;
use crate::inject::KeyInjector;
use crate::window::WindowInfo;
use regex::Regex;
use std::sync::{Arc, Mutex, RwLock};

pub struct ActiveRules {
    pub profile: Profile,
    pub actions: ActionEngine,
}

pub type ProfileChangedHandler = Arc<dyn Fn(&ActiveRules, Option<&ActiveRules>) + Send + Sync>;

pub struct ProfileManager {
    profiles: Vec<Profile>,
    default_rules: Option<Arc<ActiveRules>>,
    active: RwLock<Option<Arc<ActiveRules>>>,
    injector: Arc<dyn KeyInjector>,
    on_changed: Mutex<Option<ProfileChangedHandler>>,
    internal_handler: Option<InternalHandler>,
}

impl ProfileManager {
    pub fn new(profiles: Vec<Profile>, injector: Arc<dyn KeyInjector>) -> Self {
        Self {
            profiles,
            default_rules: None,
            active: RwLock::new(None),
            injector,
            on_changed: Mutex::new(None),
            internal_handler: None,
        }
    }

    pub fn with_internal_handler(mut self, handler: InternalHandler) -> Self {
        self.internal_handler = Some(handler);
        self
    }

    pub fn init(&mut self) {
        let mut default_profile: Option<Profile> = None;
        for p in &self.profiles {
            if p.is_default {
                default_profile = Some(p.clone());
                break;
            }
        }
        if default_profile.is_none() {
            if let Some(first) = self.profiles.first() {
                default_profile = Some(first.clone());
            }
        }
        if let Some(p) = default_profile {
            let ar = Arc::new(self.build_active(p));
            self.default_rules = Some(Arc::clone(&ar));
            *self.active.write().unwrap_or_else(|e| e.into_inner()) = Some(ar);
        }
    }

    pub fn on_window_focus(&self, win: WindowInfo) {
        let matched = self
            .match_profile(&win)
            .or_else(|| self.default_profile())
            .cloned();
        let Some(matched) = matched else {
            return;
        };

        let mut active_guard = self.active.write().unwrap_or_else(|e| e.into_inner());
        if let Some(current) = active_guard.as_ref() {
            if current.profile.name == matched.name {
                return;
            }
        }
        let ar = Arc::new(self.build_active(matched));
        *active_guard = Some(Arc::clone(&ar));
        drop(active_guard);

        let callback = self
            .on_changed
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if let Some(cb) = callback {
            cb(&ar, self.default_rules.as_deref());
        }
    }

    pub fn active(&self) -> Option<Arc<ActiveRules>> {
        self.active
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn default(&self) -> Option<Arc<ActiveRules>> {
        self.default_rules.clone()
    }

    pub fn on_changed(&self, handler: ProfileChangedHandler) {
        *self.on_changed.lock().unwrap_or_else(|e| e.into_inner()) = Some(handler);
    }

    fn build_active(&self, profile: Profile) -> ActiveRules {
        let mut engine = ActionEngine::new(&profile.actions, Arc::clone(&self.injector));
        if let Some(handler) = &self.internal_handler {
            engine = engine.with_internal_handler(Arc::clone(handler));
        }
        ActiveRules {
            profile,
            actions: engine,
        }
    }

    fn default_profile(&self) -> Option<&Profile> {
        self.profiles.iter().find(|p| p.is_default)
    }

    fn match_profile(&self, win: &WindowInfo) -> Option<&Profile> {
        for profile in &self.profiles {
            if profile.is_default {
                continue;
            }
            if profile.r#match.iter().any(|m| match_entry(m, win)) {
                return Some(profile);
            }
        }
        None
    }
}

fn match_entry(m: &AppMatcher, win: &WindowInfo) -> bool {
    if !m.app_id.is_empty() {
        match Regex::new(&m.app_id) {
            Ok(re) => {
                if re.is_match(&win.app_id) {
                    return true;
                }
            }
            Err(e) => log::warn!("profile: invalid app_id regex {:?}: {e}", m.app_id),
        }
    }
    if !m.process_name.is_empty() {
        match Regex::new(&m.process_name) {
            Ok(re) => {
                if re.is_match(&win.process_name) {
                    return true;
                }
            }
            Err(e) => log::warn!(
                "profile: invalid process_name regex {:?}: {e}",
                m.process_name
            ),
        }
    }
    if !m.title.is_empty() {
        match Regex::new(&m.title) {
            Ok(re) => {
                if re.is_match(&win.title) {
                    return true;
                }
            }
            Err(e) => log::warn!("profile: invalid title regex {:?}: {e}", m.title),
        }
    }
    false
}

pub fn match_event_action<'a>(
    rules: &'a ActiveRules,
    ev: &KeyEvent,
) -> Option<&'a crate::config::ActionRule> {
    rules.actions.match_event(ev)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{ActionRule, ActionType};
    use crate::hook::{KeyCombo, KeyEventType};

    struct NoopInjector;

    impl KeyInjector for NoopInjector {
        fn tap_key(&self, _: &str) -> anyhow::Result<()> {
            Ok(())
        }
        fn type_text(&self, _: &str, _: i32) -> anyhow::Result<()> {
            Ok(())
        }
        fn close(&self) -> anyhow::Result<()> {
            Ok(())
        }
    }

    fn profile(name: &str, is_default: bool, match_: Vec<AppMatcher>) -> Profile {
        Profile {
            name: name.to_string(),
            is_default,
            r#match: match_,
            actions: vec![ActionRule {
                trigger: KeyCombo::parse("f1").unwrap(),
                action_type: Some(ActionType::Shell),
                command: "true".to_string(),
                ..Default::default()
            }],
            ..Default::default()
        }
    }

    #[test]
    fn init_selects_default_profile() {
        let mut pm = ProfileManager::new(
            vec![
                profile("other", false, vec![]),
                profile("default", true, vec![]),
            ],
            Arc::new(NoopInjector),
        );
        pm.init();
        assert_eq!(pm.active().unwrap().profile.name, "default");
        assert_eq!(pm.default().unwrap().profile.name, "default");
    }

    #[test]
    fn focus_switches_profile_and_notifies_once() {
        let mut pm = ProfileManager::new(
            vec![
                profile("default", true, vec![]),
                profile(
                    "code",
                    false,
                    vec![AppMatcher {
                        app_id: "Code".to_string(),
                        ..Default::default()
                    }],
                ),
            ],
            Arc::new(NoopInjector),
        );
        pm.init();
        let count = Arc::new(Mutex::new(0usize));
        let c2 = Arc::clone(&count);
        pm.on_changed(Arc::new(move |_, _| *c2.lock().unwrap() += 1));

        pm.on_window_focus(WindowInfo {
            app_id: "Code".to_string(),
            ..Default::default()
        });
        assert_eq!(pm.active().unwrap().profile.name, "code");
        assert_eq!(*count.lock().unwrap(), 1);

        // Same profile again: no notification.
        pm.on_window_focus(WindowInfo {
            app_id: "Code".to_string(),
            ..Default::default()
        });
        assert_eq!(*count.lock().unwrap(), 1);

        // Back to default.
        pm.on_window_focus(WindowInfo {
            app_id: "Firefox".to_string(),
            ..Default::default()
        });
        assert_eq!(pm.active().unwrap().profile.name, "default");
        assert_eq!(*count.lock().unwrap(), 2);
    }

    #[test]
    fn matcher_checks_process_name_and_title_and_invalid_regex() {
        let mut pm = ProfileManager::new(
            vec![
                profile("default", true, vec![]),
                profile(
                    "p",
                    false,
                    vec![AppMatcher {
                        process_name: "^(code|firefox)$".to_string(),
                        ..Default::default()
                    }],
                ),
                profile(
                    "t",
                    false,
                    vec![AppMatcher {
                        title: "(?i)terminal".to_string(),
                        ..Default::default()
                    }],
                ),
                profile(
                    "bad",
                    false,
                    vec![AppMatcher {
                        app_id: "(".to_string(),
                        ..Default::default()
                    }],
                ),
            ],
            Arc::new(NoopInjector),
        );
        pm.init();
        pm.on_window_focus(WindowInfo {
            process_name: "firefox".to_string(),
            ..Default::default()
        });
        assert_eq!(pm.active().unwrap().profile.name, "p");

        pm.on_window_focus(WindowInfo {
            title: "My TERMINAL".to_string(),
            ..Default::default()
        });
        assert_eq!(pm.active().unwrap().profile.name, "t");

        // Invalid regex in "bad" does not crash and does not match.
        pm.on_window_focus(WindowInfo {
            app_id: "anything".to_string(),
            ..Default::default()
        });
        assert_eq!(pm.active().unwrap().profile.name, "default");
    }

    #[test]
    fn matched_engine_serves_events() {
        let mut pm = ProfileManager::new(
            vec![profile("default", true, vec![])],
            Arc::new(NoopInjector),
        );
        pm.init();
        let active = pm.active().unwrap();
        let ev = KeyEvent {
            event_type: KeyEventType::Press,
            key_name: "f1".to_string(),
            modifiers: vec![],
        };
        assert!(match_event_action(&active, &ev).is_some());
    }
}
