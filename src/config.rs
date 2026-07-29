use crate::hook::KeyCombo;
use crate::keydef;
use anyhow::{bail, Context, Result};
use serde::Deserialize;
use std::path::{Path, PathBuf};

pub const DEFAULT_CONFIG_RELATIVE: &str = ".config/happyboard/config.yaml";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActionType {
    Shell,
    Internal,
    TextInput,
    Unknown(String),
}

impl ActionType {
    pub fn from_raw(raw: String) -> Self {
        match raw.as_str() {
            "shell" => ActionType::Shell,
            "internal" => ActionType::Internal,
            "text_input" => ActionType::TextInput,
            _ => ActionType::Unknown(raw),
        }
    }

    pub fn as_str(&self) -> &str {
        match self {
            ActionType::Shell => "shell",
            ActionType::Internal => "internal",
            ActionType::TextInput => "text_input",
            ActionType::Unknown(raw) => raw.as_str(),
        }
    }
}

impl<'de> Deserialize<'de> for ActionType {
    fn deserialize<D>(deserializer: D) -> std::result::Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let raw = String::deserialize(deserializer)?;
        Ok(ActionType::from_raw(raw))
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct ActionRule {
    #[serde(default)]
    pub trigger: KeyCombo,
    #[serde(rename = "type")]
    pub action_type: Option<ActionType>,
    #[serde(default)]
    pub command: String,
    #[serde(default)]
    pub r#async: bool,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub enter: bool,
    #[serde(default)]
    pub delay: i32,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct AppMatcher {
    #[serde(default)]
    pub app_id: String,
    #[serde(default)]
    pub process_name: String,
    #[serde(default)]
    pub title: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct Profile {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub r#match: Vec<AppMatcher>,
    #[serde(default)]
    pub is_default: bool,
    #[serde(default)]
    pub actions: Vec<ActionRule>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct LinuxConfig {
    #[serde(default)]
    pub backend: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct PlatformConfig {
    #[serde(default)]
    pub linux: LinuxConfig,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Config {
    #[serde(default)]
    pub profiles: Vec<Profile>,
    #[serde(default)]
    pub log_level: String,
    #[serde(default = "default_true")]
    pub hijack_enabled: bool,
    #[serde(default)]
    pub toggle_key: KeyCombo,
    #[serde(default)]
    pub platform: PlatformConfig,
}

fn default_true() -> bool {
    true
}

pub fn default_config_path() -> PathBuf {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(""));
    home.join(DEFAULT_CONFIG_RELATIVE)
}

pub fn load(path: &Path) -> Result<Config> {
    let data = std::fs::read_to_string(path)
        .with_context(|| format!("failed to read config from {}", path.display()))?;
    parse(&data).with_context(|| format!("failed to parse config from {}", path.display()))
}

pub fn parse(data: &str) -> Result<Config> {
    let mut cfg: Config = serde_yaml::from_str(data)?;
    if cfg.log_level.is_empty() {
        cfg.log_level = "info".to_string();
    }
    if cfg.platform.linux.backend.is_empty() {
        cfg.platform.linux.backend = "auto".to_string();
    }
    Ok(cfg)
}

pub fn validate(cfg: &mut Config) -> Result<()> {
    let has_default = cfg.profiles.iter().any(|p| p.is_default);
    if !has_default {
        bail!("no default profile found; at least one profile must have is_default: true");
    }

    let mut toggle_key_str: Option<String> = None;
    if !cfg.toggle_key.key.is_empty() {
        let normalized = keydef::normalize_combo(&cfg.toggle_key)
            .map_err(|e| anyhow::anyhow!("invalid toggle_key: {e}"))?;
        toggle_key_str = Some(keydef::combo_key(&normalized));
        cfg.toggle_key = normalized;
    }

    for profile in &mut cfg.profiles {
        let mut seen = std::collections::HashSet::new();
        for (index, action) in profile.actions.iter_mut().enumerate() {
            let normalized = keydef::normalize_combo(&action.trigger).map_err(|e| {
                anyhow::anyhow!(
                    "profile {:?} action[{}]: invalid trigger key: {}",
                    profile.name,
                    index,
                    e
                )
            })?;
            action.trigger = normalized;
            let combo_str = keydef::combo_key(&action.trigger);
            if !seen.insert(combo_str.clone()) {
                bail!(
                    "profile {:?}: duplicate key combo {}",
                    profile.name,
                    combo_str
                );
            }
            if toggle_key_str.as_deref() == Some(combo_str.as_str()) {
                bail!(
                    "profile {:?}: key combo {} conflicts with toggle_key",
                    profile.name,
                    combo_str
                );
            }
            let Some(action_type) = action.action_type.as_ref() else {
                bail!(
                    "profile {:?} action[{}]: unknown action type \"\"",
                    profile.name,
                    index
                );
            };
            match action_type {
                ActionType::Unknown(raw) => {
                    bail!(
                        "profile {:?} action[{}]: unknown action type {:?}",
                        profile.name,
                        index,
                        raw
                    );
                }
                ActionType::TextInput => {
                    if action.text.is_empty() {
                        bail!(
                            "profile {:?} action[{}]: text_input requires text field",
                            profile.name,
                            index
                        );
                    }
                }
                ActionType::Shell | ActionType::Internal => {
                    if action.command.is_empty() {
                        bail!(
                            "profile {:?} action[{}]: {} action requires command field",
                            profile.name,
                            index,
                            action_type.as_str()
                        );
                    }
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hook::Modifier;

    fn minimal_yaml() -> &'static str {
        r#"
profiles:
  - name: "default"
    is_default: true
    actions:
      - trigger: "ctrl+shift+r"
        type: "internal"
        command: "reload_config"
"#
    }

    #[test]
    fn parse_defaults_hijack_enabled_true() {
        let cfg = parse(minimal_yaml()).unwrap();
        assert!(cfg.hijack_enabled);
        assert_eq!(cfg.log_level, "info");
        assert_eq!(cfg.platform.linux.backend, "auto");
        assert_eq!(cfg.profiles.len(), 1);
        assert_eq!(
            cfg.profiles[0].actions[0].action_type,
            Some(ActionType::Internal)
        );
    }

    #[test]
    fn parse_respects_explicit_hijack_enabled_false() {
        let yaml = format!("hijack_enabled: false\n{}", minimal_yaml());
        let cfg = parse(&yaml).unwrap();
        assert!(!cfg.hijack_enabled);
    }

    #[test]
    fn parse_respects_explicit_log_level_and_backend() {
        let yaml = format!(
            "log_level: debug\nplatform:\n  linux:\n    backend: wayland\n{}",
            minimal_yaml()
        );
        let cfg = parse(&yaml).unwrap();
        assert_eq!(cfg.log_level, "debug");
        assert_eq!(cfg.platform.linux.backend, "wayland");
    }

    #[test]
    fn validate_reports_unknown_action_type() {
        let yaml = r#"
profiles:
  - name: default
    is_default: true
    actions:
      - trigger: "f1"
        type: "bogus"
        command: "x"
"#;
        let mut cfg = parse(yaml).unwrap();
        assert_eq!(
            validate(&mut cfg).unwrap_err().to_string(),
            "profile \"default\" action[0]: unknown action type \"bogus\""
        );

        let mut missing = parse(
            r#"
profiles:
  - name: default
    is_default: true
    actions:
      - trigger: "f1"
        command: "x"
"#,
        )
        .unwrap();
        assert_eq!(
            validate(&mut missing).unwrap_err().to_string(),
            "profile \"default\" action[0]: unknown action type \"\""
        );
    }

    #[test]
    fn validate_requires_default_profile() {
        let mut cfg = parse(
            r#"
profiles:
  - name: other
    actions: []
"#,
        )
        .unwrap();
        assert_eq!(
            validate(&mut cfg).unwrap_err().to_string(),
            "no default profile found; at least one profile must have is_default: true"
        );
    }

    #[test]
    fn validate_checks_toggle_conflict_and_normalizes() {
        let mut cfg = parse(
            r#"
toggle_key: "Shift+Ctrl+X"
profiles:
  - name: default
    is_default: true
    actions:
      - trigger: "f1"
        type: "shell"
        command: "true"
"#,
        )
        .unwrap();
        validate(&mut cfg).unwrap();
        assert_eq!(
            cfg.toggle_key,
            KeyCombo::new(vec![Modifier::Ctrl, Modifier::Shift], "x")
        );

        let mut conflict = parse(
            r#"
toggle_key: "ctrl+shift+x"
profiles:
  - name: default
    is_default: true
    actions:
      - trigger: "shift+ctrl+x"
        type: "shell"
        command: "true"
"#,
        )
        .unwrap();
        assert_eq!(
            validate(&mut conflict).unwrap_err().to_string(),
            "profile \"default\": key combo ctrl+shift+x conflicts with toggle_key"
        );
    }

    #[test]
    fn validate_rejects_duplicate_trigger() {
        let mut cfg = parse(
            r#"
profiles:
  - name: default
    is_default: true
    actions:
      - trigger: "f1"
        type: "shell"
        command: "true"
      - trigger: "F1"
        type: "shell"
        command: "true"
"#,
        )
        .unwrap();
        assert_eq!(
            validate(&mut cfg).unwrap_err().to_string(),
            "profile \"default\": duplicate key combo f1"
        );
    }

    #[test]
    fn validate_rejects_bad_action_fields_and_trigger() {
        let mut cfg = parse(
            r#"
profiles:
  - name: default
    is_default: true
    actions:
      - trigger: "f1"
        type: "text_input"
        enter: true
"#,
        )
        .unwrap();
        assert_eq!(
            validate(&mut cfg).unwrap_err().to_string(),
            "profile \"default\" action[0]: text_input requires text field"
        );

        let mut cfg = parse(
            r#"
profiles:
  - name: default
    is_default: true
    actions:
      - trigger: "f1"
        type: "shell"
"#,
        )
        .unwrap();
        assert_eq!(
            validate(&mut cfg).unwrap_err().to_string(),
            "profile \"default\" action[0]: shell action requires command field"
        );

        let mut cfg = parse(
            r#"
profiles:
  - name: default
    is_default: true
    actions:
      - trigger: "bogus"
        type: "shell"
        command: "true"
"#,
        )
        .unwrap();
        assert_eq!(
            validate(&mut cfg).unwrap_err().to_string(),
            "profile \"default\" action[0]: invalid trigger key: unknown key name: \"bogus\""
        );
    }

    #[test]
    fn validate_rejects_invalid_toggle_key() {
        let mut cfg = parse(
            r#"
toggle_key: "ctrl+bogus"
profiles:
  - name: default
    is_default: true
    actions: []
"#,
        )
        .unwrap();
        assert_eq!(
            validate(&mut cfg).unwrap_err().to_string(),
            "invalid toggle_key: unknown key name: \"bogus\""
        );
    }

    #[test]
    fn load_reports_missing_file() {
        let err = load(Path::new("/nonexistent/happyboard.yaml")).unwrap_err();
        assert!(err
            .to_string()
            .contains("failed to read config from /nonexistent/happyboard.yaml"));
    }
}
