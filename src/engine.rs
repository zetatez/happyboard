use crate::config::{ActionRule, ActionType};
use crate::hook::{KeyCombo, KeyEvent, KeyEventType};
use crate::inject::KeyInjector;
use crate::keydef;
use crate::script;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

pub type InternalHandler = Arc<dyn Fn(&str) + Send + Sync>;

pub struct ActionEngine {
    actions: HashMap<String, usize>,
    rules: Vec<ActionRule>,
    injector: Arc<dyn KeyInjector>,
    on_internal: Option<InternalHandler>,
}

impl ActionEngine {
    pub fn new(rules: &[ActionRule], injector: Arc<dyn KeyInjector>) -> Self {
        let mut actions = HashMap::new();
        for (index, rule) in rules.iter().enumerate() {
            match keydef::normalize_combo(&rule.trigger) {
                Ok(normalized) => {
                    actions.insert(keydef::combo_key(&normalized), index);
                }
                Err(e) => log::warn!("action engine: invalid trigger combo: {e}"),
            }
        }
        Self {
            actions,
            rules: rules.to_vec(),
            injector,
            on_internal: None,
        }
    }

    pub fn with_internal_handler(mut self, handler: InternalHandler) -> Self {
        self.on_internal = Some(handler);
        self
    }

    pub fn match_event(&self, ev: &KeyEvent) -> Option<&ActionRule> {
        if ev.event_type != KeyEventType::Press {
            return None;
        }
        let combo = KeyCombo::new(ev.modifiers.clone(), ev.key_name.clone());
        let normalized = keydef::normalize_combo(&combo).ok()?;
        let index = self.actions.get(&keydef::combo_key(&normalized))?;
        self.rules.get(*index)
    }

    pub fn execute(&self, action: &ActionRule) {
        let Some(action_type) = action.action_type.as_ref() else {
            log::warn!("action engine: unknown action type");
            return;
        };
        match action_type {
            ActionType::Unknown(raw) => {
                log::warn!("action engine: unknown action type: {raw}");
            }
            ActionType::Shell => {
                if let Err(e) = script::run_shell(&action.command, action.r#async) {
                    log::error!("action engine: shell command failed: {e}");
                }
            }
            ActionType::Internal => match &self.on_internal {
                Some(handler) => handler(&action.command),
                None => log::info!(
                    "action engine: internal action (no handler wired): {}",
                    action.command
                ),
            },
            ActionType::TextInput => {
                let injector = Arc::clone(&self.injector);
                let text = action.text.clone();
                let delay = action.delay;
                let enter = action.enter;
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_millis(150));
                    if let Err(e) = injector.type_text(&text, delay) {
                        log::error!("action engine: text input failed: {e}");
                    }
                    if enter {
                        if let Err(e) = injector.tap_key("enter") {
                            log::error!("action engine: tap enter failed: {e}");
                        }
                    }
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hook::Modifier;
    use std::sync::Mutex;

    struct FakeInjector {
        tapped: Mutex<Vec<String>>,
        typed: Mutex<Vec<(String, i32)>>,
    }

    impl FakeInjector {
        fn new() -> Self {
            Self {
                tapped: Mutex::new(Vec::new()),
                typed: Mutex::new(Vec::new()),
            }
        }
    }

    impl KeyInjector for FakeInjector {
        fn tap_key(&self, key_name: &str) -> anyhow::Result<()> {
            self.tapped.lock().unwrap().push(key_name.to_string());
            Ok(())
        }
        fn type_text(&self, text: &str, delay_ms: i32) -> anyhow::Result<()> {
            self.typed
                .lock()
                .unwrap()
                .push((text.to_string(), delay_ms));
            Ok(())
        }
        fn close(&self) -> anyhow::Result<()> {
            Ok(())
        }
    }

    fn shell_rule(trigger: &str, command: &str) -> ActionRule {
        ActionRule {
            trigger: KeyCombo::parse(trigger).unwrap(),
            action_type: Some(ActionType::Shell),
            command: command.to_string(),
            ..Default::default()
        }
    }

    #[test]
    fn matches_press_with_modifier_order_and_case_insensitive_key() {
        let rules = vec![shell_rule("ctrl+Shift+P", "true")];
        let engine = ActionEngine::new(&rules, Arc::new(FakeInjector::new()));
        let ev = KeyEvent {
            event_type: KeyEventType::Press,
            key_name: "p".to_string(),
            modifiers: vec![Modifier::Shift, Modifier::Ctrl],
        };
        let matched = engine.match_event(&ev).unwrap();
        assert_eq!(matched.command, "true");

        let release = KeyEvent {
            event_type: KeyEventType::Release,
            ..ev
        };
        assert!(engine.match_event(&release).is_none());
    }

    #[test]
    fn invalid_trigger_is_skipped_without_panicking() {
        let rules = vec![ActionRule {
            trigger: KeyCombo::new(vec![], "nope"),
            action_type: Some(ActionType::Shell),
            command: "true".to_string(),
            ..Default::default()
        }];
        let engine = ActionEngine::new(&rules, Arc::new(FakeInjector::new()));
        let ev = KeyEvent {
            event_type: KeyEventType::Press,
            key_name: "nope".to_string(),
            modifiers: vec![],
        };
        assert!(engine.match_event(&ev).is_none());
    }

    #[test]
    fn internal_action_invokes_handler_or_logs() {
        let rules = vec![ActionRule {
            trigger: KeyCombo::parse("f1").unwrap(),
            action_type: Some(ActionType::Internal),
            command: "reload_config".to_string(),
            ..Default::default()
        }];
        let seen = Arc::new(Mutex::new(Vec::new()));
        let seen_clone = Arc::clone(&seen);
        let engine = ActionEngine::new(&rules, Arc::new(FakeInjector::new()))
            .with_internal_handler(Arc::new(move |cmd: &str| {
                seen_clone.lock().unwrap().push(cmd.to_string())
            }));
        engine.execute(&rules[0]);
        assert_eq!(*seen.lock().unwrap(), vec!["reload_config".to_string()]);
    }

    #[test]
    fn text_input_types_text_and_enter_after_delay() {
        let injector = Arc::new(FakeInjector::new());
        let rules = vec![ActionRule {
            trigger: KeyCombo::parse("f2").unwrap(),
            action_type: Some(ActionType::TextInput),
            text: "hi".to_string(),
            enter: true,
            delay: 5,
            ..Default::default()
        }];
        let engine = ActionEngine::new(&rules, injector.clone());
        engine.execute(&rules[0]);
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(*injector.typed.lock().unwrap(), vec![("hi".to_string(), 5)]);
        assert_eq!(*injector.tapped.lock().unwrap(), vec!["enter".to_string()]);
    }

    #[test]
    fn shell_action_runs_command() {
        let marker =
            std::env::temp_dir().join(format!("happyboard-engine-test-{}", std::process::id()));
        let _ = std::fs::remove_file(&marker);
        let command = format!("touch {}", marker.display());
        let rules = vec![shell_rule("f3", &command)];
        let engine = ActionEngine::new(&rules, Arc::new(FakeInjector::new()));
        engine.execute(&rules[0]);
        assert!(marker.exists());
        let _ = std::fs::remove_file(&marker);
    }
}
