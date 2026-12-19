use crate::cons;
use alloc::{collections::VecDeque, format, string::String, sync::Arc};
use console::CursorShape;
use core::sync::atomic::{AtomicBool, Ordering};

use crate::{
    fs::{
        FileSystemError, Result,
        providers::dev::{Device, registry},
    },
    input::{self, Key, Keyboard},
};

pub struct Cons {
    pending: spin::Mutex<VecDeque<u8>>,
    echo: Arc<AtomicBool>,
}

/// `/dev/consctl`: `echo on|off` shows or hides what is typed, as for passwords;
/// `cursor off|block|line|underline` sets how the cursor is drawn;
/// `fg G` makes Ctrl+C interrupt process group G, `fg 0` stops it.
pub struct ConsCtl {
    echo: Arc<AtomicBool>,
}

impl Cons {
    pub fn new(echo: Arc<AtomicBool>) -> Self {
        Self {
            pending: spin::Mutex::new(VecDeque::new()),
            echo,
        }
    }

    fn read_line(&self) -> Result<Option<String>> {
        let echo = self.echo.load(Ordering::Relaxed);
        let mut line = String::new();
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
                Err(_) => return Err(FileSystemError::Interrupted),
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
    fn read(&self, _file: usize, _offset: u64, buf: &mut [u8]) -> Result<usize> {
        // Never wait for keys while holding `pending`.
        if self.pending.lock().is_empty() {
            match self.read_line()? {
                Some(line) => self.pending.lock().extend(line.bytes()),
                None => return Ok(0),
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
        let echo = if self.echo.load(Ordering::Relaxed) {
            "on"
        } else {
            "off"
        };
        let cursor = SHAPES
            .iter()
            .find(|(_, shape)| *shape == cons::cursor_shape())
            .map_or("off", |(name, _)| name);
        let state = format!(
            "echo {}\ncursor {}\nfg {}\n",
            echo,
            cursor,
            input::foreground()
        );
        let rest = state.as_bytes().get(offset as usize..).unwrap_or_default();
        let n = rest.len().min(buf.len());
        buf[..n].copy_from_slice(&rest[..n]);
        Ok(n)
    }

    fn write(&self, _file: usize, _offset: u64, buf: &[u8]) -> Result<usize> {
        let command = core::str::from_utf8(buf).map_err(|_| FileSystemError::InvalidData)?;
        match command.trim().split_once(' ') {
            Some(("fg", group)) => input::set_foreground(
                group
                    .parse()
                    .map_err(|_| FileSystemError::InvalidArgument)?,
            ),
            None if command.trim() == "fg" => input::set_foreground(0),
            Some(("echo", "on")) => self.echo.store(true, Ordering::Relaxed),
            Some(("echo", "off")) => self.echo.store(false, Ordering::Relaxed),
            Some(("cursor", name)) => {
                let (_, shape) = SHAPES
                    .iter()
                    .find(|(shape, _)| *shape == name)
                    .ok_or(FileSystemError::InvalidArgument)?;
                cons::set_cursor_shape(*shape);
            }
            _ => return Err(FileSystemError::InvalidArgument),
        }
        Ok(buf.len())
    }
}

const SHAPES: [(&str, CursorShape); 4] = [
    ("off", CursorShape::Off),
    ("block", CursorShape::Block),
    ("line", CursorShape::Line),
    ("underline", CursorShape::Underline),
];

pub fn register() -> Result<()> {
    let echo = Arc::new(AtomicBool::new(true));
    registry::register("cons", Arc::new(Cons::new(echo.clone())))?;
    registry::register("consctl", Arc::new(ConsCtl { echo }))?;
    Ok(())
}
