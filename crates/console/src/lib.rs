#![no_std]
extern crate alloc;

mod ansi;
mod color;
mod colorize;
mod console;
pub mod font;
mod screen;

pub use crate::{
    console::{Console, CursorShape},
    screen::Screen,
};
pub use color::Color;
