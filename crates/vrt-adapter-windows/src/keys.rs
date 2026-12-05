//! Key chord parsing (`ctrl+shift+s`, `enter`, `f5`) into Windows virtual-key
//! codes. Platform independent so it is unit-tested on any host.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Vk {
    pub code: u16,
    /// Needs KEYEVENTF_EXTENDEDKEY (arrows, ins/del/home/end/pgup/pgdn, right ctrl/alt...).
    pub extended: bool,
}

const fn vk(code: u16) -> Vk {
    Vk { code, extended: false }
}
const fn ext(code: u16) -> Vk {
    Vk { code, extended: true }
}

/// Named keys. Letters and digits map to their ASCII uppercase code.
pub fn named(name: &str) -> Option<Vk> {
    let n = name.to_ascii_lowercase();
    Some(match n.as_str() {
        "ctrl" | "control" | "lctrl" => vk(0xA2),
        "rctrl" => ext(0xA3),
        "shift" | "lshift" => vk(0xA0),
        "rshift" => vk(0xA1),
        "alt" | "lalt" => vk(0xA4),
        "ralt" | "altgr" => ext(0xA5),
        "win" | "lwin" | "meta" | "super" => ext(0x5B),
        "enter" | "return" => vk(0x0D),
        "esc" | "escape" => vk(0x1B),
        "tab" => vk(0x09),
        "space" => vk(0x20),
        "backspace" => vk(0x08),
        "delete" | "del" => ext(0x2E),
        "insert" | "ins" => ext(0x2D),
        "home" => ext(0x24),
        "end" => ext(0x23),
        "pageup" | "pgup" => ext(0x21),
        "pagedown" | "pgdn" => ext(0x22),
        "left" => ext(0x25),
        "up" => ext(0x26),
        "right" => ext(0x27),
        "down" => ext(0x28),
        "capslock" => vk(0x14),
        "printscreen" => ext(0x2C),
        "pause" => vk(0x13),
        "minus" | "-" => vk(0xBD),
        "plus" | "equals" | "=" => vk(0xBB),
        "comma" | "," => vk(0xBC),
        "period" | "." => vk(0xBE),
        "slash" | "/" => vk(0xBF),
        "semicolon" | ";" => vk(0xBA),
        "quote" | "'" => vk(0xDE),
        "backquote" | "`" => vk(0xC0),
        "lbracket" | "[" => vk(0xDB),
        "rbracket" | "]" => vk(0xDD),
        "backslash" | "\\" => vk(0xDC),
        _ => {
            if let Some(num) = n.strip_prefix("numpad") {
                let d: u16 = num.parse().ok().filter(|d| *d <= 9)?;
                return Some(vk(0x60 + d));
            }
            if let Some(num) = n.strip_prefix('f') {
                if let Ok(d) = num.parse::<u16>() {
                    if (1..=24).contains(&d) {
                        return Some(vk(0x70 + d - 1));
                    }
                }
            }
            let mut ch = n.chars();
            match (ch.next(), ch.next()) {
                (Some(c), None) if c.is_ascii_alphanumeric() => vk(c.to_ascii_uppercase() as u16),
                _ => return None,
            }
        }
    })
}

/// The key name for a virtual-key code, as `named` accepts it (used when
/// recording). Modifiers come back as `ctrl`, `shift`, `alt`, `win`.
pub fn name_of(code: u16) -> Option<String> {
    let s = match code {
        0x10 | 0xA0 | 0xA1 => "shift",
        0x11 | 0xA2 | 0xA3 => "ctrl",
        0x12 | 0xA4 | 0xA5 => "alt",
        0x5B | 0x5C => "win",
        0x0D => "enter",
        0x1B => "esc",
        0x09 => "tab",
        0x20 => "space",
        0x08 => "backspace",
        0x2E => "delete",
        0x2D => "insert",
        0x24 => "home",
        0x23 => "end",
        0x21 => "pageup",
        0x22 => "pagedown",
        0x25 => "left",
        0x26 => "up",
        0x27 => "right",
        0x28 => "down",
        0x14 => "capslock",
        0x2C => "printscreen",
        0x13 => "pause",
        0xBD => "minus",
        0xBB => "plus",
        0xBC => "comma",
        0xBE => "period",
        0xBF => "slash",
        0xBA => "semicolon",
        0xDE => "quote",
        0xC0 => "backquote",
        0xDB => "lbracket",
        0xDD => "rbracket",
        0xDC => "backslash",
        0x60..=0x69 => return Some(format!("numpad{}", code - 0x60)),
        0x70..=0x87 => return Some(format!("f{}", code - 0x70 + 1)),
        0x30..=0x39 | 0x41..=0x5A => return Some(((code as u8) as char).to_ascii_lowercase().to_string()),
        _ => return None,
    };
    Some(s.into())
}

/// `ctrl+shift+s` -> [ctrl, shift, s]. The last element is the main key.
/// A literal `+` key is written `plus`.
pub fn parse_chord(chord: &str) -> Result<Vec<Vk>, String> {
    let parts: Vec<&str> = chord.split('+').map(|p| p.trim()).collect();
    if parts.iter().any(|p| p.is_empty()) {
        return Err(format!("bad key chord {chord:?} (write `plus` for the + key)"));
    }
    parts.iter().map(|p| named(p).ok_or_else(|| format!("unknown key {p:?} in {chord:?}"))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn chords() {
        assert_eq!(parse_chord("ctrl+s").unwrap(), vec![vk(0xA2), vk(b'S' as u16)]);
        assert_eq!(parse_chord("Alt+F4").unwrap(), vec![vk(0xA4), vk(0x73)]);
        assert_eq!(parse_chord("left").unwrap(), vec![ext(0x25)]);
        assert_eq!(parse_chord("shift+plus").unwrap()[1], vk(0xBB));
        assert_eq!(parse_chord("numpad7").unwrap(), vec![vk(0x67)]);
        assert_eq!(parse_chord("7").unwrap(), vec![vk(b'7' as u16)]);
        assert!(parse_chord("ctrl+").is_err());
        assert!(parse_chord("hyper").is_err());
        assert!(parse_chord("f25").is_err());
    }

    #[test]
    fn names_round_trip() {
        for code in 0u16..=0xFF {
            if let Some(n) = name_of(code) {
                let back = named(&n).unwrap_or_else(|| panic!("{n}"));
                assert_eq!(name_of(back.code), Some(n));
            }
        }
        assert_eq!(name_of(0x41).as_deref(), Some("a"));
        assert_eq!(name_of(0x74).as_deref(), Some("f5"));
        assert_eq!(name_of(0xFF), None);
    }
}
