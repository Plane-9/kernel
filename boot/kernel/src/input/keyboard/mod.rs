mod abnt2;

use alloc::collections::VecDeque;

use lazy_static::lazy_static;
use pc_keyboard::{DecodedKey, HandleControl, KeyCode, ScancodeSet1};
use spin::Mutex;
use x86_64::instructions::interrupts::without_interrupts;

use crate::{
    input::keyboard::abnt2::Abnt2,
    task::{Interrupted, WaitQueue},
};

pub const KEYBOARD_BUFF_SIZE: usize = 16;

/// A decoded key press.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Char(char),
    /// Ctrl + a letter, as the lowercase letter: Ctrl+D is `Control('d')`.
    Control(char),

    Enter,
    Tab,
    Backspace,
    Escape,
    Delete,
    Insert,

    UpArrow,
    DownArrow,
    LeftArrow,
    RightArrow,
    Home,
    End,
    PageUp,
    PageDown,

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

    PrintScreen,
    SysRq,
    ScrollLock,
    PauseBreak,
    CapsLock,
    NumLock,

    Ctrl,
    Alt,
    Shift,
    Meta,
    Menu,

    Unknown,
}

impl Key {
    /// The character this key types, if it is printable.
    pub const fn as_char(self) -> Option<char> {
        match self {
            Self::Char(c) => Some(c),
            _ => None,
        }
    }

    /// The bytes a VT100-style terminal sends for this key, in raw mode. Enter is `\r`;
    /// modifiers and other keys without a code send nothing. `buf` holds a typed character.
    pub fn bytes(self, buf: &mut [u8; 4]) -> &[u8] {
        match self {
            Self::Char(c) => c.encode_utf8(buf).as_bytes(),
            Self::Control(c) => {
                buf[0] = c as u8 - b'a' + 1;
                &buf[..1]
            }
            Self::Enter => b"\r",
            Self::Tab => b"\t",
            Self::Backspace => b"\x7f",
            Self::Escape => b"\x1b",
            Self::UpArrow => b"\x1b[A",
            Self::DownArrow => b"\x1b[B",
            Self::RightArrow => b"\x1b[C",
            Self::LeftArrow => b"\x1b[D",
            Self::Home => b"\x1b[H",
            Self::End => b"\x1b[F",
            Self::Insert => b"\x1b[2~",
            Self::Delete => b"\x1b[3~",
            Self::PageUp => b"\x1b[5~",
            Self::PageDown => b"\x1b[6~",
            Self::F1 => b"\x1bOP",
            Self::F2 => b"\x1bOQ",
            Self::F3 => b"\x1bOR",
            Self::F4 => b"\x1bOS",
            Self::F5 => b"\x1b[15~",
            Self::F6 => b"\x1b[17~",
            Self::F7 => b"\x1b[18~",
            Self::F8 => b"\x1b[19~",
            Self::F9 => b"\x1b[20~",
            Self::F10 => b"\x1b[21~",
            Self::F11 => b"\x1b[23~",
            Self::F12 => b"\x1b[24~",
            _ => b"",
        }
    }

    /// Whether this key produces a visible character (space included).
    pub const fn is_printable(self) -> bool {
        matches!(self, Self::Char(_))
    }
}

static KEYBOARD_CONFIG: Mutex<pc_keyboard::Keyboard<Abnt2, ScancodeSet1>> =
    Mutex::new(pc_keyboard::Keyboard::new(
        ScancodeSet1::new(),
        Abnt2,
        HandleControl::MapLettersToUnicode,
    ));

impl core::fmt::Display for Key {
    /// Printable keys show their character; the others show their name.
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Char(character) => write!(formatter, "{character}"),
            _ => write!(formatter, "{self:?}"),
        }
    }
}

/// Maps a character produced by the layout to a key.
fn key_from_char(character: char) -> Key {
    match character {
        '\n' | '\r' => Key::Enter,
        '\t' => Key::Tab,
        '\u{8}' => Key::Backspace,
        '\u{1b}' => Key::Escape,
        '\u{7f}' => Key::Delete,
        c @ '\u{1}'..='\u{1a}' => Key::Control((b'a' + c as u8 - 1) as char),
        c if c.is_control() => Key::Unknown,
        c => Key::Char(c),
    }
}

/// Maps a key the layout did not turn into a character.
fn key_from_code(code: KeyCode) -> Key {
    match code {
        KeyCode::Escape => Key::Escape,
        KeyCode::Backspace => Key::Backspace,
        KeyCode::Tab => Key::Tab,
        KeyCode::Return | KeyCode::NumpadEnter => Key::Enter,
        KeyCode::Spacebar => Key::Char(' '),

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

        // With Num Lock off the numpad acts as the navigation cluster.
        KeyCode::Insert | KeyCode::Numpad0 => Key::Insert,
        KeyCode::Delete | KeyCode::NumpadPeriod => Key::Delete,
        KeyCode::Home | KeyCode::Numpad7 => Key::Home,
        KeyCode::End | KeyCode::Numpad1 => Key::End,
        KeyCode::PageUp | KeyCode::Numpad9 => Key::PageUp,
        KeyCode::PageDown | KeyCode::Numpad3 => Key::PageDown,
        KeyCode::ArrowUp | KeyCode::Numpad8 => Key::UpArrow,
        KeyCode::ArrowDown | KeyCode::Numpad2 => Key::DownArrow,
        KeyCode::ArrowLeft | KeyCode::Numpad4 => Key::LeftArrow,
        KeyCode::ArrowRight | KeyCode::Numpad6 => Key::RightArrow,

        KeyCode::PrintScreen => Key::PrintScreen,
        KeyCode::SysRq => Key::SysRq,
        KeyCode::ScrollLock => Key::ScrollLock,
        KeyCode::PauseBreak => Key::PauseBreak,
        KeyCode::CapsLock => Key::CapsLock,
        KeyCode::NumpadLock => Key::NumLock,

        KeyCode::LShift | KeyCode::RShift => Key::Shift,
        KeyCode::LControl | KeyCode::RControl => Key::Ctrl,
        KeyCode::LAlt | KeyCode::RAltGr => Key::Alt,
        KeyCode::LWin | KeyCode::RWin => Key::Meta,
        KeyCode::Apps => Key::Menu,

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

    /// Decodes queued scancodes until one makes a key; a Shift press alone makes none.
    pub(super) fn next_key(&mut self) -> Option<Result<Key, pc_keyboard::Error>> {
        while let Some(scan_code) = self.pop_scan_code() {
            match self.process_scan_code(scan_code) {
                Ok(None) => continue,
                result => return result.transpose(),
            }
        }
        None
    }

    /// Blocks the current task until the input service hands over a key.
    pub fn wait_for_key() -> Result<Key, Interrupted> {
        KEYS_WAIT.wait_until(|| {
            // Keys pressed after a Ctrl+C are for the next read.
            if crate::task::interrupted() {
                return None;
            }
            Self::try_key()
        })
    }

    pub fn has_key() -> bool {
        without_interrupts(|| !KEYS.lock().is_empty())
    }

    /// The next queued key, if one is already there.
    pub fn try_key() -> Option<Key> {
        without_interrupts(|| KEYS.lock().pop_front())
    }

    fn process_scan_code(&self, scancode: u8) -> Result<Option<Key>, pc_keyboard::Error> {
        let mut keyboard = KEYBOARD_CONFIG.lock();

        // ABNT2 only
        match scancode {
            0x73 => {
                let shifted = keyboard.get_modifiers().is_shifted();
                return Ok(Some(Key::Char(if shifted { '?' } else { '/' })));
            }
            0x7E => return Ok(Some(Key::Char('.'))),
            0xF3 | 0xFE => return Ok(None), // their releases
            _ => {}
        }

        let Some(key_event) = keyboard.add_byte(scancode)? else {
            return Ok(None);
        };
        let Some(key) = keyboard.process_keyevent(key_event) else {
            return Ok(None);
        };

        let key = match key {
            DecodedKey::Unicode(character) => key_from_char(character),
            DecodedKey::RawKey(code) => key_from_code(code),
        };

        Ok(Some(key))
    }
}

/// The input service waiting for scancodes; the keyboard IRQ wakes it.
pub static KEYBOARD_WAIT: WaitQueue = WaitQueue::new();

/// Decoded keys, for `wait_for_key`. Only locked with interrupts off.
static KEYS: Mutex<VecDeque<Key>> = Mutex::new(VecDeque::new());
static KEYS_WAIT: WaitQueue = WaitQueue::new();
/// Keys past this are dropped, like scancodes past `KEYBOARD_BUFF_SIZE`.
const KEYS_CAPACITY: usize = 64;

/// Queues a decoded key for readers of the console.
pub(super) fn push_key(key: Key) {
    without_interrupts(|| {
        let mut keys = KEYS.lock();
        if keys.len() < KEYS_CAPACITY {
            keys.push_back(key);
        }
    });
    KEYS_WAIT.wake_all();
}

/// Drops the keys nobody has read yet.
pub(super) fn clear_keys() {
    without_interrupts(|| KEYS.lock().clear());
}

lazy_static! {
    pub static ref KEYBOARD_HANDLER: spin::Mutex<Keyboard> = spin::Mutex::new(Keyboard::new());
}
