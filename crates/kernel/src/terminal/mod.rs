use alloc::{borrow::ToOwned, string::String};

use crate::{colored, console, keyboard::Key, print, println};

mod shell;

pub struct Terminal {
    buffer: String,
    should_exit: bool,
    current_dir: String,
}

impl Terminal {
    pub fn new() -> Self {
        Self {
            buffer: String::new(),
            should_exit: false,
            current_dir: String::from("/"),
        }
    }

    pub fn open(&mut self) {
        loop {
            self.render_line();
            let command = self.buffer.trim();

            if command == "exit" {
                break;
            }

            shell::exec(self, command.to_owned());
            self.buffer.clear();

            if self.should_exit {
                break;
            }
        }
    }

    pub fn close(&mut self) {
        self.should_exit = true;
    }

    pub fn set_current_dir(&mut self, dir: String) {
        self.current_dir = dir;
    }

    pub fn get_current_dir(&self) -> &str {
        &self.current_dir
    }

    fn render_line(&mut self) {
        print!("{} {} ", self.current_dir, colored!(31, ">"));

        loop {
            let key = match crate::keyboard::Keyboard::wait_for_key() {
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
