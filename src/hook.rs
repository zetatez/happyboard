use anyhow::{bail, Result};
use serde::de::{self, IgnoredAny, MapAccess, Visitor};
use serde::{Deserialize, Deserializer};
use std::fmt;
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyEventType {
    Press,
    Release,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Modifier {
    Ctrl,
    Shift,
    Alt,
    Super,
    Hyper,
}

impl Modifier {
    pub fn as_str(self) -> &'static str {
        match self {
            Modifier::Ctrl => "ctrl",
            Modifier::Shift => "shift",
            Modifier::Alt => "alt",
            Modifier::Super => "super",
            Modifier::Hyper => "hyper",
        }
    }

    pub fn order(self) -> u8 {
        match self {
            Modifier::Ctrl => 0,
            Modifier::Shift => 1,
            Modifier::Alt => 2,
            Modifier::Super => 3,
            Modifier::Hyper => 4,
        }
    }
}

impl fmt::Display for Modifier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

pub fn lookup_modifier(s: &str) -> Result<Modifier> {
    let lower = s.to_lowercase();
    let modifier = match lower.as_str() {
        "ctrl" | "control" | "ctl" => Modifier::Ctrl,
        "shift" => Modifier::Shift,
        "alt" | "option" | "opt" => Modifier::Alt,
        "super" | "cmd" | "command" | "meta" | "win" => Modifier::Super,
        "hyper" | "capslock" => Modifier::Hyper,
        _ => bail!("unknown modifier: {:?}", s),
    };
    Ok(modifier)
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct KeyCombo {
    pub modifiers: Vec<Modifier>,
    pub key: String,
}

impl KeyCombo {
    pub fn new(modifiers: Vec<Modifier>, key: impl Into<String>) -> Self {
        Self {
            modifiers,
            key: key.into(),
        }
    }

    pub fn parse(input: &str) -> Result<Self> {
        let s = input.trim();
        if s.is_empty() {
            bail!("empty key combo");
        }
        let parts: Vec<&str> = s.split('+').collect();
        let key = parts[parts.len() - 1].trim();
        if key.is_empty() {
            bail!("empty key in combo: {:?}", s);
        }
        let mut modifiers = Vec::with_capacity(parts.len() - 1);
        for part in &parts[..parts.len() - 1] {
            modifiers.push(lookup_modifier(part.trim())?);
        }
        let mut combo = KeyCombo {
            modifiers,
            key: key.to_lowercase(),
        };
        combo.sort_modifiers();
        Ok(combo)
    }

    pub fn sort_modifiers(&mut self) {
        self.modifiers.sort_by_key(|m| m.order());
    }
}

impl<'de> Deserialize<'de> for KeyCombo {
    fn deserialize<D>(deserializer: D) -> std::result::Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        deserializer.deserialize_any(KeyComboVisitor)
    }
}

struct KeyComboVisitor;

impl<'de> Visitor<'de> for KeyComboVisitor {
    type Value = KeyCombo;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a key combo string or mapping")
    }

    fn visit_str<E>(self, value: &str) -> std::result::Result<Self::Value, E>
    where
        E: de::Error,
    {
        KeyCombo::parse(value).map_err(de::Error::custom)
    }

    fn visit_unit<E>(self) -> std::result::Result<Self::Value, E>
    where
        E: de::Error,
    {
        Err(de::Error::custom("empty key combo"))
    }

    fn visit_map<A>(self, mut map: A) -> std::result::Result<Self::Value, A::Error>
    where
        A: MapAccess<'de>,
    {
        let mut raw_modifiers: Option<Vec<String>> = None;
        let mut key = String::new();
        while let Some(field) = map.next_key::<String>()? {
            match field.as_str() {
                "modifiers" => raw_modifiers = map.next_value()?,
                "key" => key = map.next_value()?,
                _ => {
                    map.next_value::<IgnoredAny>()?;
                }
            }
        }
        let mut modifiers = Vec::new();
        for raw in raw_modifiers.unwrap_or_default() {
            modifiers.push(lookup_modifier(&raw).map_err(de::Error::custom)?);
        }
        let mut combo = KeyCombo {
            modifiers,
            key: key.to_lowercase(),
        };
        combo.sort_modifiers();
        Ok(combo)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyEvent {
    pub event_type: KeyEventType,
    pub key_name: String,
    pub modifiers: Vec<Modifier>,
}

pub type EventHandler = Arc<dyn Fn(KeyEvent) -> bool + Send + Sync>;

pub trait KeyboardHook: Send + Sync {
    fn start(&self) -> Result<()>;
    fn stop(&self) -> Result<()>;
    fn update_grabs(&self, combos: &[KeyCombo]) -> Result<()>;
    fn set_toggle_grab(&self, combo: &KeyCombo) -> Result<()>;
    fn pause(&self) -> Result<()>;
    fn resume(&self) -> Result<()>;
    fn set_handler(&self, handler: EventHandler);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_scalar_combo_sorts_modifiers() {
        let combo = KeyCombo::parse("shift+ctrl+p").unwrap();
        assert_eq!(combo.modifiers, vec![Modifier::Ctrl, Modifier::Shift]);
        assert_eq!(combo.key, "p");
    }

    #[test]
    fn parse_scalar_combo_aliases() {
        let combo = KeyCombo::parse("Control+Option+Meta+F12").unwrap();
        assert_eq!(
            combo.modifiers,
            vec![Modifier::Ctrl, Modifier::Alt, Modifier::Super]
        );
        assert_eq!(combo.key, "f12");
    }

    #[test]
    fn parse_capslock_alias_maps_to_hyper() {
        let combo = KeyCombo::parse("capslock+space").unwrap();
        assert_eq!(combo.modifiers, vec![Modifier::Hyper]);
        assert_eq!(combo.key, "space");
    }

    #[test]
    fn parse_rejects_empty_and_bad_inputs() {
        assert_eq!(
            KeyCombo::parse("   ").unwrap_err().to_string(),
            "empty key combo"
        );
        assert_eq!(
            KeyCombo::parse("ctrl+").unwrap_err().to_string(),
            "empty key in combo: \"ctrl+\""
        );
        assert_eq!(
            KeyCombo::parse("bogus+p").unwrap_err().to_string(),
            "unknown modifier: \"bogus\""
        );
    }

    #[test]
    fn deserialize_scalar_from_yaml() {
        #[derive(Deserialize)]
        struct Wrapper {
            trigger: KeyCombo,
        }
        let w: Wrapper = serde_yaml::from_str("trigger: \"ctrl+shift+r\"").unwrap();
        assert_eq!(
            w.trigger,
            KeyCombo::new(vec![Modifier::Ctrl, Modifier::Shift], "r")
        );
    }

    #[test]
    fn deserialize_mapping_from_yaml() {
        #[derive(Deserialize)]
        struct Wrapper {
            trigger: KeyCombo,
        }
        let yaml = "trigger:\n  modifiers: [alt, ctrl]\n  key: F1\n";
        let w: Wrapper = serde_yaml::from_str(yaml).unwrap();
        assert_eq!(
            w.trigger,
            KeyCombo::new(vec![Modifier::Ctrl, Modifier::Alt], "f1")
        );
    }

    #[test]
    fn deserialize_mapping_unknown_field_is_ignored() {
        #[derive(Deserialize)]
        struct Wrapper {
            trigger: KeyCombo,
        }
        let yaml = "trigger:\n  key: a\n  extra: 1\n";
        let w: Wrapper = serde_yaml::from_str(yaml).unwrap();
        assert_eq!(w.trigger, KeyCombo::new(vec![], "a"));
    }
}
