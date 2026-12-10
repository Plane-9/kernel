use alloc::{borrow::ToOwned, string::String};

use crate::{
    colored, console,
    fs::Path,
    input::{Key, Keyboard},
    print, println,
};

mod commands;

pub struct Shell {
    buffer: String,
    should_exit: bool,
    current_dir: Path,
}

impl Shell {
    pub fn new() -> Self {
        Self {
            buffer: String::new(),
            should_exit: false,
            current_dir: Path::root(),
        }
    }

    pub fn run(&mut self) {
        loop {
            self.render_line();
            let command = self.buffer.trim();

            if command == "exit" {
                break;
            }

            commands::exec(self, command.to_owned());
            self.buffer.clear();

            if self.should_exit {
                break;
            }
        }
    }

    pub fn exit(&mut self) {
        self.should_exit = true;
    }

    pub fn set_current_dir(&mut self, dir: Path) {
        self.current_dir = dir;
    }

    pub fn current_dir(&self) -> &Path {
        &self.current_dir
    }

    fn render_line(&mut self) {
        print!("{} {} ", self.current_dir, colored!(31, ">"));

        loop {
            let key = match Keyboard::wait_for_key() {
                Ok(key) => key,
                Err(error) => {
                    println!("\nKeyboard input error: {:?}", error);
                    continue;
                }
            };

            match key {
                Key::Enter => {
                    println!();
                    break;
                }
                Key::Backspace => {
                    if self.buffer.len() > 0 {
                        console::backspace();
                        self.buffer.pop();
                    }
                }
                k if k.is_printable() => {
                    self.buffer.push(k.as_char().unwrap());
                    print!("{}", k);
                }
                _ => {}
            }
        }
    }
}
