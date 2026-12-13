use crate::hotkey;

const VK_ESCAPE: u32 = 0x1B;
const MODIFIER_KEYS: [u32; 11] = [0x10, 0x11, 0x12, 0x5B, 0x5C, 0xA0, 0xA1, 0xA2, 0xA3, 0xA4, 0xA5];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mods {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub win: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Capture {
    Ignore,
    Cancel,
    Done(String),
    Hint(String),
}

pub fn key_name(vk: u32) -> Option<String> {
    let name = match vk {
        0x41..=0x5A | 0x30..=0x39 => char::from_u32(vk)?.to_string(),
        0x70..=0x87 => format!("F{}", vk - 0x6F),
        0x60..=0x69 => format!("Numpad{}", vk - 0x60),
        0x20 => "Space".into(),
        0x21 => "PageUp".into(),
        0x22 => "PageDown".into(),
        0x23 => "End".into(),
        0x24 => "Home".into(),
        0x25 => "Left".into(),
        0x26 => "Up".into(),
        0x27 => "Right".into(),
        0x28 => "Down".into(),
        0x2C => "PrintScreen".into(),
        0x2D => "Insert".into(),
        0x2E => "Delete".into(),
        0x13 => "Pause".into(),
        0x91 => "ScrollLock".into(),
        0x09 => "Tab".into(),
        0x0D => "Enter".into(),
        0x08 => "Backspace".into(),
        _ => return None,
    };
    Some(name)
}

pub fn compose(mods: Mods, key: &str) -> String {
    let parts = [(mods.ctrl, "Ctrl"), (mods.alt, "Alt"), (mods.shift, "Shift"), (mods.win, "Win")];
    let mut out: Vec<&str> = parts.iter().filter(|(on, _)| *on).map(|(_, name)| *name).collect();
    out.push(key);
    out.join("+")
}

pub fn capture(vk: u32, mods: Mods) -> Capture {
    if vk == VK_ESCAPE && mods == Mods::default() {
        return Capture::Cancel;
    }
    if MODIFIER_KEYS.contains(&vk) {
        return Capture::Ignore;
    }
    let Some(name) = key_name(vk) else {
        return Capture::Ignore;
    };
    let text = compose(mods, &name);
    match hotkey::parse(&text) {
        Ok(_) => Capture::Done(text),
        Err(_) => Capture::Hint("Add Ctrl, Shift or Alt".to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CTRL_SHIFT: Mods = Mods { ctrl: true, alt: false, shift: true, win: false };

    #[test]
    fn default_shortcut_round_trips() {
        assert_eq!(capture(0x78, CTRL_SHIFT), Capture::Done("Ctrl+Shift+F9".into()));
        let parsed = hotkey::parse("Ctrl+Shift+F9").expect("parse");
        assert_eq!(parsed.vk, 0x78);
    }

    #[test]
    fn plain_letter_asks_for_modifier() {
        assert_eq!(capture(0x4B, Mods::default()), Capture::Hint("Add Ctrl, Shift or Alt".into()));
        assert_eq!(capture(0x79, Mods::default()), Capture::Done("F10".into()));
    }

    #[test]
    fn escape_cancels_and_modifiers_wait() {
        assert_eq!(capture(VK_ESCAPE, Mods::default()), Capture::Cancel);
        assert_eq!(capture(0x11, CTRL_SHIFT), Capture::Ignore);
        assert_eq!(capture(0xFF, CTRL_SHIFT), Capture::Ignore);
    }

    #[test]
    fn every_named_key_parses_back() {
        for vk in (0x08..=0x91).filter_map(|vk| key_name(vk).map(|n| (vk, n))) {
            let text = compose(Mods { ctrl: true, ..Mods::default() }, &vk.1);
            assert_eq!(hotkey::parse(&text).expect("parse").vk, vk.0, "{text}");
        }
    }
}
