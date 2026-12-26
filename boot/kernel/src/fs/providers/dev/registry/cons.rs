use crate::cons;
use alloc::{
    collections::VecDeque,
    string::{String, ToString},
    sync::Arc,
};
use console::CursorShape;
use core::sync::atomic::{AtomicBool, Ordering};
use fsp::{POLL_IN, POLL_OUT};

use crate::{
    fs::{
        FileSystemError, Result,
        providers::dev::{
            Device,
            prot::{Control, ControlRequest},
            registry,
        },
    },
    input::{self, Key, Keyboard},
};

/// How the console reads, shared by `cons` and `consctl`.
struct Mode {
    echo: AtomicBool,
    /// Bytes are read as keys are pressed, without line editing.
    raw: AtomicBool,
    /// In raw mode, Enter reads as `\n` rather than `\r`.
    crnl: AtomicBool,
}

/// A line whose read a note interrupted, for the next read to go on with.
#[derive(Default)]
struct Unfinished {
    line: String,
    /// `input::interrupts()` when the line began: a Ctrl+C since then drops it.
    began: u64,
}

pub struct Cons {
    pending: spin::Mutex<VecDeque<u8>>,
    unfinished: spin::Mutex<Unfinished>,
    mode: Arc<Mode>,
}

/// `/dev/consctl`: `echo=on|off` shows or hides what is typed, as for passwords;
/// `raw=on|off` reads keys as they are pressed instead of edited lines;
/// `crnl=on|off` picks `\n` or `\r` for Enter in raw mode;
/// `sig=on|off` lets Ctrl+C interrupt, or be read as a key;
/// `cursor=off|block|line|underline` sets how the cursor is drawn;
/// `fg=G` makes Ctrl+C interrupt process group G, `fg=0` stops it.
///
/// Reading it gives those settings and the console's size, one `key=value` per line:
/// `rows` and `cols` in cells, `cell_width`, `cell_height`, `width` and `height` in pixels.
pub struct ConsCtl {
    mode: Arc<Mode>,
}

impl Cons {
    fn new(mode: Arc<Mode>) -> Self {
        Self {
            pending: spin::Mutex::new(VecDeque::new()),
            unfinished: spin::Mutex::default(),
            mode,
        }
    }

    /// Blocks until a key sends something, then takes whatever else is queued.
    fn read_keys(&self) -> Result<()> {
        let mut key = Keyboard::wait_for_key().map_err(|_| FileSystemError::Interrupted)?;
        loop {
            let mut buf = [0; 4];
            let mut bytes = key.bytes(&mut buf);
            if key == Key::Enter && self.mode.crnl.load(Ordering::Relaxed) {
                bytes = b"\n";
            }
            if self.mode.echo.load(Ordering::Relaxed) {
                cons::write_terminal(format_args!("{}", String::from_utf8_lossy(bytes)));
            }
            let mut pending = self.pending.lock();
            pending.extend(bytes);
            let empty = pending.is_empty();
            drop(pending);
            match Keyboard::try_key() {
                Some(next) => key = next,
                None if empty => {
                    key = Keyboard::wait_for_key().map_err(|_| FileSystemError::Interrupted)?
                }
                None => return Ok(()),
            }
        }
    }

    fn read_line(&self) -> Result<Option<String>> {
        let echo = self.mode.echo.load(Ordering::Relaxed);
        let began = input::interrupts();
        let unfinished = core::mem::take(&mut *self.unfinished.lock());
        let mut line = match unfinished.began == began {
            true => unfinished.line,
            false => String::new(),
        };
        loop {
            match Keyboard::wait_for_key() {
                Ok(Key::Enter) => {
                    cons::write_terminal(format_args!("\n"));
                    line.push('\n');
                    return Ok(Some(line));
                }
                Ok(Key::Backspace) => {
                    if line.pop().is_some() && echo {
                        cons::backspace_terminal();
                    }
                }
                Ok(Key::Control('d')) if line.is_empty() => return Ok(None),
                Err(_) => {
                    *self.unfinished.lock() = Unfinished { line, began };
                    return Err(FileSystemError::Interrupted);
                }
                // Only reaches here with no job in front: drops the line, as shells do.
                Ok(Key::Control('c')) => {
                    cons::write_terminal(format_args!("^C\n"));
                    return Ok(Some(String::from("\n")));
                }
                Ok(Key::Char(c)) => {
                    line.push(c);
                    if echo {
                        cons::write_terminal(format_args!("{}", c));
                    }
                }
                _ => {}
            }
        }
    }
}

impl Device for Cons {
    /// Without raw mode, a read may still wait for the rest of the line.
    fn poll(&self, _file: usize) -> u32 {
        let typed = !self.pending.lock().is_empty() || Keyboard::has_key();
        if typed { POLL_IN | POLL_OUT } else { POLL_OUT }
    }

    fn read(&self, _file: usize, _offset: u64, buf: &mut [u8]) -> Result<usize> {
        // Never wait for keys while holding `pending`.
        if buf.is_empty() {
            return Ok(0);
        }
        if self.pending.lock().is_empty() {
            if self.mode.raw.load(Ordering::Relaxed) {
                self.read_keys()?;
            } else {
                match self.read_line()? {
                    Some(line) => self.pending.lock().extend(line.bytes()),
                    None => return Ok(0),
                }
            }
        }

        let mut pending = self.pending.lock();
        let n = buf.len().min(pending.len());
        for (dst, src) in buf.iter_mut().zip(pending.drain(..n)) {
            *dst = src;
        }
        Ok(n)
    }

    fn write(&self, _file: usize, _offset: u64, buf: &[u8]) -> Result<usize> {
        cons::write_terminal(format_args!("{}", String::from_utf8_lossy(buf)));
        Ok(buf.len())
    }
}

impl Device for ConsCtl {
    fn read(&self, _file: usize, offset: u64, buf: &mut [u8]) -> Result<usize> {
        let on = |flag: bool| if flag { "on" } else { "off" };
        let cursor = SHAPES
            .iter()
            .find(|(_, shape)| *shape == cons::cursor_shape())
            .map_or("off", |(name, _)| name);
        let size = cons::geometry();
        let mut state = Control::new();
        state.add("echo", Some(on(self.mode.echo.load(Ordering::Relaxed))));
        state.add("raw", Some(on(self.mode.raw.load(Ordering::Relaxed))));
        state.add("crnl", Some(on(self.mode.crnl.load(Ordering::Relaxed))));
        state.add("sig", Some(on(input::signals())));
        state.add("cursor", Some(cursor));
        state.add("fg", Some(&input::foreground().to_string()));
        state.add("rows", Some(&size.rows.to_string()));
        state.add("cols", Some(&size.cols.to_string()));
        state.add("cell_width", Some(&size.cell_width.to_string()));
        state.add("cell_height", Some(&size.cell_height.to_string()));
        state.add("width", Some(&size.width.to_string()));
        state.add("height", Some(&size.height.to_string()));
        let state = state.build();
        let rest = state.as_bytes().get(offset as usize..).unwrap_or_default();
        let n = rest.len().min(buf.len());
        buf[..n].copy_from_slice(&rest[..n]);
        Ok(n)
    }

    fn write(&self, _file: usize, _offset: u64, buf: &[u8]) -> Result<usize> {
        let command = core::str::from_utf8(buf).map_err(|_| FileSystemError::InvalidData)?;
        for request in ControlRequest::parse(command) {
            let value = request.value.as_deref().unwrap_or_default();
            match request.key.as_str() {
                "fg" if value.is_empty() => input::set_foreground(0),
                "fg" => input::set_foreground(
                    value
                        .parse()
                        .map_err(|_| FileSystemError::InvalidArgument)?,
                ),
                "echo" => self.mode.echo.store(switch(value)?, Ordering::Relaxed),
                "raw" => self.mode.raw.store(switch(value)?, Ordering::Relaxed),
                "crnl" => self.mode.crnl.store(switch(value)?, Ordering::Relaxed),
                "sig" => input::set_signals(switch(value)?),
                "cursor" => {
                    let (_, shape) = SHAPES
                        .iter()
                        .find(|(shape, _)| *shape == value)
                        .ok_or(FileSystemError::InvalidArgument)?;
                    cons::set_cursor_shape(*shape);
                }
                _ => return Err(FileSystemError::InvalidArgument),
            }
        }
        Ok(buf.len())
    }
}

fn switch(value: &str) -> Result<bool> {
    match value {
        "on" => Ok(true),
        "off" => Ok(false),
        _ => Err(FileSystemError::InvalidArgument),
    }
}

const SHAPES: [(&str, CursorShape); 4] = [
    ("off", CursorShape::Off),
    ("block", CursorShape::Block),
    ("line", CursorShape::Line),
    ("underline", CursorShape::Underline),
];

pub fn register() -> Result<()> {
    let mode = Arc::new(Mode {
        echo: AtomicBool::new(true),
        raw: AtomicBool::new(false),
        crnl: AtomicBool::new(true),
    });
    registry::register("cons", Arc::new(Cons::new(mode.clone())))?;
    registry::register("consctl", Arc::new(ConsCtl { mode }))?;
    Ok(())
}
