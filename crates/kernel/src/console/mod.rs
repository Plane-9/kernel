// SPDX-License-Identifier: MPL-2.0

mod ansi;
mod colorize;
mod terminal;
pub use terminal::{Cell, Terminal};

use core::fmt::Write;
use spin::Mutex;

use crate::framebuffer::Color;

static TERMINAL: Mutex<Option<Terminal>> = Mutex::new(None);

pub fn init(terminal: Terminal) {
    x86_64::instructions::interrupts::without_interrupts(|| {
        *TERMINAL.lock() = Some(terminal);
    });
}

/// Runs `f` with exclusive access to the global terminal, with interrupts
/// disabled. Returns `None` if the console has not been initialized.
///
/// Use this to batch several operations so they are not interleaved with
/// output from other contexts.
pub fn with_terminal<R>(f: impl FnOnce(&mut Terminal) -> R) -> Option<R> {
    x86_64::instructions::interrupts::without_interrupts(|| TERMINAL.lock().as_mut().map(f))
}

#[doc(hidden)]
pub fn _print(args: core::fmt::Arguments) {
    with_terminal(|terminal| terminal.write_fmt(args).unwrap());
}

// ---- Screen ---------------------------------------------------------------

/// Returns `(cols, rows)`, or `(0, 0)` before `init`.
pub fn dimensions() -> (usize, usize) {
    with_terminal(|t| t.dimensions()).unwrap_or((0, 0))
}

/// Clears the whole screen and moves the cursor to `(0, 0)`.
pub fn clear() {
    with_terminal(|t| t.clear());
}

/// Redraws every cell from the terminal's grid.
pub fn redraw() {
    with_terminal(|t| t.redraw());
}

// ---- Lines ----------------------------------------------------------------

/// Clears the cursor's row and moves the cursor to its start.
pub fn clear_line() {
    with_terminal(|t| t.clear_line());
}

/// Clears from the cursor to the end of its row. The cursor does not move.
pub fn clear_to_end_of_line() {
    with_terminal(|t| t.clear_to_end_of_line());
}

/// Clears row `y`. The cursor does not move.
pub fn clear_row(y: usize) {
    with_terminal(|t| t.clear_row(y));
}

/// Moves the cursor back one cell (wrapping to the previous row), erases that
/// cell and returns the character it held. `None` at `(0, 0)` or before `init`.
pub fn backspace() -> Option<char> {
    with_terminal(|t| t.backspace()).flatten()
}

// ---- Cursor ---------------------------------------------------------------

/// Returns the cursor position as `(x, y)`, or `(0, 0)` before `init`.
pub fn cursor_position() -> (usize, usize) {
    with_terminal(|t| t.cursor_position()).unwrap_or((0, 0))
}

/// Moves the cursor, clamped to the screen.
pub fn set_cursor_position(x: usize, y: usize) {
    with_terminal(|t| t.set_cursor_position(x, y));
}

// ---- Cells ----------------------------------------------------------------

pub fn get_cell(x: usize, y: usize) -> Option<Cell> {
    with_terminal(|t| t.get_cell(x, y)).flatten()
}

pub fn get_char(x: usize, y: usize) -> Option<char> {
    with_terminal(|t| t.get_char(x, y)).flatten()
}

/// Replaces the cell at `(x, y)` without moving the cursor.
pub fn set_cell(x: usize, y: usize, cell: Cell) {
    with_terminal(|t| t.set_cell(x, y, cell));
}

/// Writes `s` at `(x, y)` with the current colors, without moving the cursor.
/// ANSI sequences are not interpreted; text is clipped at the end of the row.
pub fn write_at(x: usize, y: usize, s: &str) {
    with_terminal(|t| t.write_at(x, y, s));
}

// ---- Colors ---------------------------------------------------------------

/// Returns the current `(foreground, background)` colors.
pub fn colors() -> Option<(Color, Color)> {
    with_terminal(|t| t.colors())
}

pub fn set_fg(color: Color) {
    with_terminal(|t| t.set_fg(color));
}

pub fn set_bg(color: Color) {
    with_terminal(|t| t.set_bg(color));
}

pub fn reset_colors() {
    with_terminal(|t| t.reset_colors());
}

#[macro_export]
macro_rules! print {
    ($($arg:tt)*) => {
        $crate::console::_print(core::format_args!($($arg)*))
    };
}

#[macro_export]
macro_rules! println {
    () => {
        $crate::print!("\n")
    };

    ($($arg:tt)*) => {
        $crate::print!("{}\n", core::format_args!($($arg)*))
    };
}
