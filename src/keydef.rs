use crate::hook::{KeyCombo, Modifier};
use anyhow::{bail, Result};
use std::collections::HashMap;
use std::sync::OnceLock;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyMapping {
    pub name: &'static str,
    pub x11_sym: u32,
    pub evdev_code: u16,
    pub mac_code: i32,
    pub win_vk: u16,
}

static KEY_MAP: OnceLock<HashMap<&'static str, KeyMapping>> = OnceLock::new();

const fn km(
    name: &'static str,
    x11_sym: u32,
    evdev_code: u16,
    mac_code: i32,
    win_vk: u16,
) -> KeyMapping {
    KeyMapping {
        name,
        x11_sym,
        evdev_code,
        mac_code,
        win_vk,
    }
}

pub fn key_map() -> &'static HashMap<&'static str, KeyMapping> {
    KEY_MAP.get_or_init(|| {
        let entries = [
            km("a", 0x0061, 30, 0, 0x41),
            km("b", 0x0062, 48, 11, 0x42),
            km("c", 0x0063, 46, 8, 0x43),
            km("d", 0x0064, 32, 2, 0x44),
            km("e", 0x0065, 18, 14, 0x45),
            km("f", 0x0066, 33, 3, 0x46),
            km("g", 0x0067, 34, 5, 0x47),
            km("h", 0x0068, 35, 4, 0x48),
            km("i", 0x0069, 23, 34, 0x49),
            km("j", 0x006a, 36, 38, 0x4a),
            km("k", 0x006b, 37, 40, 0x4b),
            km("l", 0x006c, 38, 37, 0x4c),
            km("m", 0x006d, 50, 46, 0x4d),
            km("n", 0x006e, 49, 45, 0x4e),
            km("o", 0x006f, 24, 31, 0x4f),
            km("p", 0x0070, 25, 35, 0x50),
            km("q", 0x0071, 16, 12, 0x51),
            km("r", 0x0072, 19, 15, 0x52),
            km("s", 0x0073, 31, 1, 0x53),
            km("t", 0x0074, 20, 17, 0x54),
            km("u", 0x0075, 22, 32, 0x55),
            km("v", 0x0076, 47, 9, 0x56),
            km("w", 0x0077, 17, 13, 0x57),
            km("x", 0x0078, 45, 7, 0x58),
            km("y", 0x0079, 21, 16, 0x59),
            km("z", 0x007a, 44, 6, 0x5a),
            km("0", 0x0030, 11, 29, 0x30),
            km("1", 0x0031, 2, 18, 0x31),
            km("2", 0x0032, 3, 19, 0x32),
            km("3", 0x0033, 4, 20, 0x33),
            km("4", 0x0034, 5, 21, 0x34),
            km("5", 0x0035, 6, 23, 0x35),
            km("6", 0x0036, 7, 22, 0x36),
            km("7", 0x0037, 8, 26, 0x37),
            km("8", 0x0038, 9, 28, 0x38),
            km("9", 0x0039, 10, 25, 0x39),
            km("f1", 0xffbe, 59, 122, 0x70),
            km("f2", 0xffbf, 60, 120, 0x71),
            km("f3", 0xffc0, 61, 99, 0x72),
            km("f4", 0xffc1, 62, 118, 0x73),
            km("f5", 0xffc2, 63, 96, 0x74),
            km("f6", 0xffc3, 64, 97, 0x75),
            km("f7", 0xffc4, 65, 98, 0x76),
            km("f8", 0xffc5, 66, 100, 0x77),
            km("f9", 0xffc6, 67, 101, 0x78),
            km("f10", 0xffc7, 68, 109, 0x79),
            km("f11", 0xffc8, 87, 103, 0x7a),
            km("f12", 0xffc9, 88, 111, 0x7b),
            km("space", 0x0020, 57, 49, 0x20),
            km("enter", 0xff0d, 28, 36, 0x0d),
            km("tab", 0xff09, 15, 48, 0x09),
            km("esc", 0xff1b, 1, 53, 0x1b),
            km("backspace", 0xff08, 14, 51, 0x08),
            km("delete", 0xffff, 111, 117, 0x2e),
            km("insert", 0xff63, 110, 114, 0x2d),
            km("home", 0xff50, 102, 115, 0x24),
            km("end", 0xff57, 107, 119, 0x23),
            km("page_up", 0xff55, 104, 116, 0x21),
            km("page_down", 0xff56, 109, 121, 0x22),
            km("left", 0xff51, 105, 123, 0x25),
            km("right", 0xff53, 106, 124, 0x27),
            km("up", 0xff52, 103, 126, 0x26),
            km("down", 0xff54, 108, 125, 0x28),
            km("capslock", 0xffe5, 58, 57, 0x14),
            km("print", 0xff61, 210, -1, 0x2c),
            km("scroll_lock", 0xff14, 70, -1, 0x91),
            km("num_lock", 0xff7f, 69, -1, 0x90),
            km("ctrl", 0xffe3, 29, 59, 0x11),
            km("shift", 0xffe1, 42, 56, 0x10),
            km("alt", 0xffe9, 56, 58, 0x12),
            km("super", 0xffeb, 125, 55, 0x5b),
            km("hyper", 0xffed, 0, 0, 0),
            km("minus", 0x002d, 12, 27, 0xbd),
            km("equal", 0x003d, 13, 24, 0xbb),
            km("left_bracket", 0x005b, 26, 33, 0xdb),
            km("right_bracket", 0x005d, 27, 30, 0xdd),
            km("backslash", 0x005c, 43, 42, 0xdc),
            km("semicolon", 0x003b, 39, 41, 0xba),
            km("quote", 0x0027, 40, 39, 0xde),
            km("backtick", 0x0060, 41, 50, 0xc0),
            km("comma", 0x002c, 51, 43, 0xbc),
            km("period", 0x002e, 52, 47, 0xbe),
            km("slash", 0x002f, 53, 44, 0xbf),
        ];
        entries.into_iter().map(|m| (m.name, m)).collect()
    })
}

pub fn normalize(name: &str) -> Result<String> {
    let lower = name.to_lowercase();
    if !key_map().contains_key(lower.as_str()) {
        bail!("unknown key name: {:?}", name);
    }
    Ok(lower)
}

pub fn normalize_combo(combo: &KeyCombo) -> Result<KeyCombo> {
    let key = normalize(&combo.key)?;
    let mut modifiers = combo.modifiers.clone();
    modifiers.sort_by_key(|m| m.order());
    Ok(KeyCombo { modifiers, key })
}

pub fn combo_key(combo: &KeyCombo) -> String {
    let mut modifiers = combo.modifiers.clone();
    modifiers.sort_by_key(|m| m.order());
    let mut parts: Vec<String> = modifiers.iter().map(|m| m.to_string()).collect();
    parts.push(combo.key.to_lowercase());
    parts.join("+")
}

pub fn lookup(name: &str) -> Result<&'static KeyMapping> {
    let lower = name.to_lowercase();
    key_map()
        .get(lower.as_str())
        .ok_or_else(|| anyhow::anyhow!("unknown key name: {:?}", name))
}

pub fn x11_key_sym(name: &str) -> Result<u32> {
    Ok(lookup(name)?.x11_sym)
}

pub fn x11_modifier_mask(modifiers: &[Modifier]) -> u16 {
    let mut mask = 0u16;
    for m in modifiers {
        mask |= match m {
            Modifier::Ctrl => 1 << 2,
            Modifier::Shift => 1 << 0,
            Modifier::Alt => 1 << 3,
            Modifier::Super => 1 << 6,
            Modifier::Hyper => 1 << 5,
        };
    }
    mask
}

pub fn evdev_code(name: &str) -> Result<u16> {
    Ok(lookup(name)?.evdev_code)
}

pub fn evdev_modifier_code(m: Modifier) -> Option<u16> {
    match m {
        Modifier::Ctrl => Some(29),
        Modifier::Shift => Some(42),
        Modifier::Alt => Some(56),
        Modifier::Super => Some(125),
        Modifier::Hyper => None,
    }
}

pub fn evdev_code_to_name() -> &'static HashMap<u16, &'static str> {
    static MAP: OnceLock<HashMap<u16, &'static str>> = OnceLock::new();
    MAP.get_or_init(|| {
        let mut m = HashMap::new();
        for (name, mapping) in key_map() {
            m.entry(mapping.evdev_code).or_insert(*name);
        }
        m
    })
}

pub fn mac_key_code(name: &str) -> Result<i32> {
    Ok(lookup(name)?.mac_code)
}

pub fn win_vk_code(name: &str) -> Result<u16> {
    Ok(lookup(name)?.win_vk)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_lowercases_and_rejects_unknown() {
        assert_eq!(normalize("F12").unwrap(), "f12");
        assert_eq!(
            normalize("nope").unwrap_err().to_string(),
            "unknown key name: \"nope\""
        );
    }

    #[test]
    fn combo_key_canonical_order() {
        let combo = KeyCombo::new(vec![Modifier::Super, Modifier::Ctrl, Modifier::Shift], "P");
        assert_eq!(combo_key(&combo), "ctrl+shift+super+p");
    }

    #[test]
    fn normalize_combo_normalizes_key_and_mods() {
        let combo = KeyCombo::new(vec![Modifier::Shift, Modifier::Ctrl], "Left");
        let normalized = normalize_combo(&combo).unwrap();
        assert_eq!(normalized.key, "left");
        assert_eq!(normalized.modifiers, vec![Modifier::Ctrl, Modifier::Shift]);
    }

    #[test]
    fn keymap_values_match_expected() {
        let f1 = lookup("f1").unwrap();
        assert_eq!(f1.x11_sym, 0xffbe);
        assert_eq!(f1.evdev_code, 59);
        assert_eq!(f1.mac_code, 122);
        assert_eq!(f1.win_vk, 0x70);
        assert_eq!(mac_key_code("print").unwrap(), -1);
        assert_eq!(
            x11_modifier_mask(&[Modifier::Ctrl, Modifier::Alt]),
            (1 << 2) | (1 << 3)
        );
    }

    #[test]
    fn evdev_reverse_map_prefers_first_name() {
        let map = evdev_code_to_name();
        assert_eq!(map.get(&30), Some(&"a"));
        assert_eq!(map.get(&1), Some(&"esc"));
        assert_eq!(evdev_modifier_code(Modifier::Super), Some(125));
    }
}
