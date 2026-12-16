use alloc::{collections::VecDeque, string::String, sync::Arc};

use crate::{
    console,
    fs::{
        Result,
        providers::dev::{Device, registry},
    },
    input::{Key, Keyboard},
    print, println,
};

pub struct Cons {
    pending: spin::Mutex<VecDeque<u8>>,
}

impl Cons {
    pub fn new() -> Self {
        Self {
            pending: spin::Mutex::new(VecDeque::new()),
        }
    }

    fn read_line(&self) -> Option<String> {
        let mut line = String::new();
        loop {
            match Keyboard::wait_for_key() {
                Ok(Key::Enter) => {
                    println!();
                    line.push('\n');
                    return Some(line);
                }
                Ok(Key::Backspace) => {
                    if line.pop().is_some() {
                        console::backspace();
                    }
                }
                Ok(Key::Control('d')) if line.is_empty() => return None,
                // Only reaches here with no job in front: drops the line, as shells do.
                Ok(Key::Control('c')) => {
                    println!("^C");
                    return Some(String::from("\n"));
                }
                Ok(Key::Char(c)) => {
                    line.push(c);
                    print!("{}", c);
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
            match self.read_line() {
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
        print!("{}", String::from_utf8_lossy(buf));
        Ok(buf.len())
    }
}

pub fn register() -> Result<()> {
    let cons = Arc::new(Cons::new());
    registry::register("cons", cons)?;
    Ok(())
}
