use pc_keyboard::{
    DecodedKey, HandleControl, KeyCode, KeyboardLayout, Modifiers, layouts::Us104Key,
};

/// Brazilian ABNT2.
pub struct Abnt2;

impl KeyboardLayout for Abnt2 {
    fn map_keycode(
        &self,
        keycode: KeyCode,
        modifiers: &Modifiers,
        handle_ctrl: HandleControl,
    ) -> DecodedKey {
        use DecodedKey::Unicode;
        use KeyCode::*;

        let pick = |plain, shifted| {
            Unicode(if modifiers.is_shifted() {
                shifted
            } else {
                plain
            })
        };

        if modifiers.is_altgr() {
            let symbol = match keycode {
                Key1 => Some('¹'),
                Key2 => Some('²'),
                Key3 => Some('³'),
                Key4 => Some('£'),
                Key5 => Some('¢'),
                Key6 => Some('¬'),
                OemPlus => Some('§'),
                Q => Some('/'),
                W => Some('?'),
                E => Some('°'),
                C => Some('₢'),
                Oem6 => Some('ª'),
                Oem7 => Some('º'),
                _ => None,
            };
            if let Some(c) = symbol {
                return Unicode(c);
            }
        }

        match keycode {
            Oem8 => pick('\'', '"'),
            Key2 => pick('2', '@'),
            Key6 => pick('6', '¨'),
            Oem4 => pick('´', '`'),
            Oem6 => pick('[', '{'),
            Oem1 => Unicode(if modifiers.is_caps() { 'Ç' } else { 'ç' }),
            Oem3 => pick('~', '^'),
            Oem7 => pick(']', '}'),
            Oem5 => pick('\\', '|'),
            Oem2 => pick(';', ':'),
            NumpadPeriod if modifiers.numlock => Unicode(','),
            other => Us104Key.map_keycode(other, modifiers, handle_ctrl),
        }
    }
}
