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
}
