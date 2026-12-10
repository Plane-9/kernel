use lazy_static::lazy_static;
use pc_keyboard::{DecodedKey, HandleControl, KeyCode, ScancodeSet1, layouts};
use spin::Mutex;

pub const KEYBOARD_BUFF_SIZE: usize = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    A,
    B,
    C,
    D,
    E,
    F,
    G,
    H,
    I,
    J,
    K,
    L,
    M,
    N,
    O,
    P,
    Q,
    R,
    S,
    T,
    U,
    V,
    W,
    X,
    Y,
    Z,

    Digit0,
    Digit1,
    Digit2,
    Digit3,
    Digit4,
    Digit5,
    Digit6,
    Digit7,
    Digit8,
    Digit9,

    F1,
    F2,
    F3,
    F4,
    F5,
    F6,
    F7,
    F8,
    F9,
    F10,
    F11,
    F12,

    Space,

    Backspace,
    Enter,
    Tab,
    Escape,
    UpArrow,
    DownArrow,
    LeftArrow,
    RightArrow,
    Home,
    End,
    PageUp,
    PageDown,
    Insert,
    Delete,
    PrintScreen,
    SysRq,
    ScrollLock,
    PauseBreak,
    CapsLock,
    NumLock,
    NumpadAdd,
    NumpadSubtract,
    NumpadMultiply,
    NumpadDivide,
    NumpadDecimal,
    Numpad0,
    Numpad1,
    Numpad2,
    Numpad3,
    Numpad4,
    Numpad5,
    Numpad6,
    Numpad7,
    Numpad8,
    Numpad9,
    Ctrl,
    Alt,
    Shift,
    Meta,
    Menu,
    Character(char),
    Unknown,
}

static KEYBOARD_CONFIG: Mutex<pc_keyboard::Keyboard<layouts::Us104Key, ScancodeSet1>> =
    Mutex::new(pc_keyboard::Keyboard::new(
        ScancodeSet1::new(),
        layouts::Us104Key,
        HandleControl::Ignore,
    ));

impl core::fmt::Display for Key {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Character(character) => write!(formatter, "{character}"),
            Self::Digit0 => formatter.write_str("0"),
            Self::Digit1 => formatter.write_str("1"),
            Self::Digit2 => formatter.write_str("2"),
            Self::Digit3 => formatter.write_str("3"),
            Self::Digit4 => formatter.write_str("4"),
            Self::Digit5 => formatter.write_str("5"),
            Self::Digit6 => formatter.write_str("6"),
            Self::Digit7 => formatter.write_str("7"),
            Self::Digit8 => formatter.write_str("8"),
            Self::Digit9 => formatter.write_str("9"),
            _ => write!(formatter, "{self:?}"),
        }
    }
}

fn uppercase_letter_key(character: char) -> Key {
    match character {
        'A' => Key::A,
        'B' => Key::B,
        'C' => Key::C,
        'D' => Key::D,
        'E' => Key::E,
        'F' => Key::F,
        'G' => Key::G,
        'H' => Key::H,
        'I' => Key::I,
        'J' => Key::J,
        'K' => Key::K,
        'L' => Key::L,
        'M' => Key::M,
        'N' => Key::N,
        'O' => Key::O,
        'P' => Key::P,
        'Q' => Key::Q,
        'R' => Key::R,
        'S' => Key::S,
        'T' => Key::T,
        'U' => Key::U,
        'V' => Key::V,
        'W' => Key::W,
        'X' => Key::X,
        'Y' => Key::Y,
        'Z' => Key::Z,
        _ => Key::Unknown,
    }
}

pub struct Keyboard {
    scan_queue: [Option<u8>; KEYBOARD_BUFF_SIZE],
    head: usize,
    tail: usize,
    len: usize,
}

impl Keyboard {
    pub fn new() -> Self {
        Self {
            scan_queue: [None; KEYBOARD_BUFF_SIZE],
            head: 0,
            tail: 0,
            len: 0,
        }
    }

    pub fn push_scan_code(&mut self, scan_code: u8) {
        if self.len == KEYBOARD_BUFF_SIZE {
            return; // Queue full
        }

        self.scan_queue[self.tail] = Some(scan_code);
        self.tail = (self.tail + 1) % KEYBOARD_BUFF_SIZE;
        self.len += 1;
    }

    pub fn pop_scan_code(&mut self) -> Option<u8> {
        if self.len == 0 {
            return None;
        }

        let scan_code = self.scan_queue[self.head].take();

        self.head = (self.head + 1) % KEYBOARD_BUFF_SIZE;
        self.len -= 1;

        scan_code
    }

    pub fn pop_key(&mut self) -> Result<Option<Key>, pc_keyboard::Error> {
        let Some(scan_code) = self.pop_scan_code() else {
            return Ok(None);
        };
        self.process_scan_code(scan_code)
    }

    pub fn wait_for_key() -> Result<Key, pc_keyboard::Error> {
        loop {
            let key = x86_64::instructions::interrupts::without_interrupts(|| {
                KEYBOARD_HANDLER.lock().pop_key()
            })?;

            if let Some(key) = key {
                return Ok(key);
            }
        }
    }

    fn process_scan_code(&self, scancode: u8) -> Result<Option<Key>, pc_keyboard::Error> {
        let mut keyboard = KEYBOARD_CONFIG.lock();

        let Some(key_event) = keyboard.add_byte(scancode)? else {
            return Ok(None);
        };
        let Some(key) = keyboard.process_keyevent(key_event) else {
            return Ok(None);
        };

        let key = match key {
            DecodedKey::Unicode(character) => match character {
                'a'..='z' => Key::Character(character),
                'A'..='Z' => uppercase_letter_key(character),
                '0' => Key::Digit0,
                '1' => Key::Digit1,
                '2' => Key::Digit2,
                '3' => Key::Digit3,
                '4' => Key::Digit4,
                '5' => Key::Digit5,
                '6' => Key::Digit6,
                '7' => Key::Digit7,
                '8' => Key::Digit8,
                '9' => Key::Digit9,
                ' ' => Key::Space,
                '\n' | '\r' => Key::Enter,
                '\t' => Key::Tab,
                '\u{8}' => Key::Backspace,
                '\u{1b}' => Key::Escape,
                character => Key::Character(character),
            },
            DecodedKey::RawKey(key) => match key {
                KeyCode::Escape => Key::Escape,
                KeyCode::F1 => Key::F1,
                KeyCode::F2 => Key::F2,
                KeyCode::F3 => Key::F3,
                KeyCode::F4 => Key::F4,
                KeyCode::F5 => Key::F5,
                KeyCode::F6 => Key::F6,
                KeyCode::F7 => Key::F7,
                KeyCode::F8 => Key::F8,
                KeyCode::F9 => Key::F9,
                KeyCode::F10 => Key::F10,
                KeyCode::F11 => Key::F11,
                KeyCode::F12 => Key::F12,
                KeyCode::PrintScreen => Key::PrintScreen,
                KeyCode::SysRq => Key::SysRq,
                KeyCode::ScrollLock => Key::ScrollLock,
                KeyCode::PauseBreak => Key::PauseBreak,
                KeyCode::Key0 => Key::Digit0,
                KeyCode::Key1 => Key::Digit1,
                KeyCode::Key2 => Key::Digit2,
                KeyCode::Key3 => Key::Digit3,
                KeyCode::Key4 => Key::Digit4,
                KeyCode::Key5 => Key::Digit5,
                KeyCode::Key6 => Key::Digit6,
                KeyCode::Key7 => Key::Digit7,
                KeyCode::Key8 => Key::Digit8,
                KeyCode::Key9 => Key::Digit9,
                KeyCode::Backspace => Key::Backspace,
                KeyCode::Insert => Key::Insert,
                KeyCode::Home => Key::Home,
                KeyCode::PageUp => Key::PageUp,
                KeyCode::NumpadLock => Key::NumLock,
                KeyCode::Tab => Key::Tab,
                KeyCode::Delete => Key::Delete,
                KeyCode::End => Key::End,
                KeyCode::PageDown => Key::PageDown,
                KeyCode::Numpad7 => Key::Numpad7,
                KeyCode::Numpad8 => Key::Numpad8,
                KeyCode::Numpad9 => Key::Numpad9,
                KeyCode::NumpadAdd => Key::NumpadAdd,
                KeyCode::NumpadDivide => Key::NumpadDivide,
                KeyCode::NumpadMultiply => Key::NumpadMultiply,
                KeyCode::NumpadSubtract => Key::NumpadSubtract,
                KeyCode::Numpad4 => Key::Numpad4,
                KeyCode::Numpad5 => Key::Numpad5,
                KeyCode::Numpad6 => Key::Numpad6,
                KeyCode::Numpad1 => Key::Numpad1,
                KeyCode::Numpad2 => Key::Numpad2,
                KeyCode::Numpad3 => Key::Numpad3,
                KeyCode::Numpad0 => Key::Numpad0,
                KeyCode::NumpadPeriod => Key::NumpadDecimal,
                KeyCode::CapsLock => Key::CapsLock,
                KeyCode::Return | KeyCode::NumpadEnter => Key::Enter,
                KeyCode::LShift | KeyCode::RShift => Key::Shift,
                KeyCode::LControl | KeyCode::RControl => Key::Ctrl,
                KeyCode::LAlt | KeyCode::RAltGr => Key::Alt,
                KeyCode::LWin | KeyCode::RWin => Key::Meta,
                KeyCode::Apps => Key::Menu,
                KeyCode::Spacebar => Key::Space,
                KeyCode::ArrowUp => Key::UpArrow,
                KeyCode::ArrowDown => Key::DownArrow,
                KeyCode::ArrowLeft => Key::LeftArrow,
                KeyCode::ArrowRight => Key::RightArrow,
                _ => Key::Unknown,
            },
        };

        Ok(Some(key))
    }
}

lazy_static! {
    pub static ref KEYBOARD_HANDLER: spin::Mutex<Keyboard> = spin::Mutex::new(Keyboard::new());
}
