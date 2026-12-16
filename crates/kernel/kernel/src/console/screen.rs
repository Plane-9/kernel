// SPDX-License-Identifier: MPL-2.0

use alloc::{vec, vec::Vec};
use core::cell::{Ref, RefCell, RefMut};

use crate::{
    console::ansi::{self, AnsiAction, AnsiParser},
    drivers::framebuffer::{Color, FontSize, FontWeight, FramebufferWriter},
};

const TAB_WIDTH: usize = 8;

/// A single character cell of the console grid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cell {
    pub character: char,
    pub foreground: Color,
    pub background: Color,
}

impl Cell {
    pub const fn new(character: char, foreground: Color, background: Color) -> Self {
        Self {
            character,
            foreground,
            background,
        }
    }

    pub const fn blank(foreground: Color, background: Color) -> Self {
        Self::new(' ', foreground, background)
    }
}

pub struct Console {
    inner: RefCell<ConsoleInner>,
}

impl Console {
    pub fn new(writer: FramebufferWriter) -> Self {
        Self {
            inner: RefCell::new(ConsoleInner::new(writer)),
        }
    }

    // ---- Output -----------------------------------------------------------

    pub fn put_char(&self, c: char) {
        self.inner.borrow_mut().put_char(c);
    }

    pub fn write_string(&self, s: &str) {
        self.inner.borrow_mut().write_string(s);
    }

    /// Writes `s` starting at `(x, y)` without moving the cursor.
    /// ANSI sequences are not interpreted; text is clipped at the end of the row.
    pub fn write_at(&self, x: usize, y: usize, s: &str) {
        self.inner.borrow_mut().write_at(x, y, s);
    }

    // ---- Erasing ----------------------------------------------------------

    /// Clears the whole screen and moves the cursor to `(0, 0)`.
    pub fn clear(&self) {
        self.inner.borrow_mut().clear();
    }

    /// Clears the cursor's row and moves the cursor to its start.
    pub fn clear_line(&self) {
        let mut inner = self.inner.borrow_mut();
        let y = inner.cursor_y;
        inner.clear_row(y);
        inner.cursor_x = 0;
    }

    /// Clears from the cursor to the end of its row. The cursor does not move.
    pub fn clear_to_end_of_line(&self) {
        self.inner.borrow_mut().clear_to_end_of_line();
    }

    /// Clears row `y`. The cursor does not move.
    pub fn clear_row(&self, y: usize) {
        self.inner.borrow_mut().clear_row(y);
    }

    /// Moves the cursor back one cell (wrapping to the end of the previous
    /// row)
    pub fn backspace(&self) -> Option<char> {
        self.inner.borrow_mut().backspace()
    }

    // ---- Cells ------------------------------------------------------------

    pub fn get_cell(&self, x: usize, y: usize) -> Option<Cell> {
        self.inner.borrow().get_cell(x, y)
    }

    pub fn get_char(&self, x: usize, y: usize) -> Option<char> {
        self.get_cell(x, y).map(|cell| cell.character)
    }

    /// Replaces the cell at `(x, y)` and redraws it. Out-of-bounds writes are ignored.
    pub fn set_cell(&self, x: usize, y: usize, cell: Cell) {
        self.inner.borrow_mut().set_cell(x, y, cell);
    }

    // ---- Cursor -----------------------------------------------------------

    /// Returns the cursor position as `(x, y)`, always inside the grid.
    pub fn cursor_position(&self) -> (usize, usize) {
        self.inner.borrow().cursor_position()
    }

    /// Moves the cursor, clamped to the grid.
    pub fn set_cursor_position(&self, x: usize, y: usize) {
        self.inner.borrow_mut().set_cursor_position(x, y);
    }

    // ---- Colors -----------------------------------------------------------

    pub fn set_fg(&self, color: Color) {
        self.inner.borrow_mut().foreground = color;
    }

    pub fn set_bg(&self, color: Color) {
        self.inner.borrow_mut().background = color;
    }

    /// Returns the current `(foreground, background)` colors.
    pub fn colors(&self) -> (Color, Color) {
        let inner = self.inner.borrow();
        (inner.foreground, inner.background)
    }

    pub fn reset_colors(&self) {
        let mut inner = self.inner.borrow_mut();
        inner.foreground = inner.default_foreground;
        inner.background = inner.default_background;
    }

    // ---- Geometry / font --------------------------------------------------

    pub fn cols(&self) -> usize {
        self.inner.borrow().cols
    }

    pub fn rows(&self) -> usize {
        self.inner.borrow().rows
    }

    /// Returns `(cols, rows)`.
    pub fn dimensions(&self) -> (usize, usize) {
        let inner = self.inner.borrow();
        (inner.cols, inner.rows)
    }

    pub fn set_font_size(&self, font_size: FontSize) {
        self.inner.borrow_mut().set_font_size(font_size);
    }

    pub fn set_font_weight(&self, font_weight: FontWeight) {
        self.inner.borrow_mut().set_font_weight(font_weight);
    }

    /// Redraws every cell from the grid.
    pub fn redraw(&self) {
        self.inner.borrow_mut().redraw();
    }

    pub fn writer(&self) -> Ref<'_, FramebufferWriter> {
        Ref::map(self.inner.borrow(), |inner| &inner.writer)
    }

    /// Direct framebuffer access. Anything drawn here bypasses the cell grid
    /// and will be overwritten by the next `redraw` or scroll.
    pub fn writer_mut(&self) -> RefMut<'_, FramebufferWriter> {
        RefMut::map(self.inner.borrow_mut(), |inner| &mut inner.writer)
    }
}

struct ConsoleInner {
    writer: FramebufferWriter,
    cols: usize,
    rows: usize,
    /// May equal `cols`: a "pending wrap" after writing the last column.
    /// The wrap happens when the next printable character arrives.
    cursor_x: usize,
    cursor_y: usize,
    lines: Vec<Vec<Cell>>,

    ansi: AnsiParser,

    foreground: Color,
    background: Color,
    default_foreground: Color,
    default_background: Color,
}

impl ConsoleInner {
    fn new(writer: FramebufferWriter) -> Self {
        let cols = writer.width() / writer.char_width();
        let rows = writer.height() / writer.char_height();
        let foreground = Color::WHITE;
        let background = Color::BLACK;

        Self {
            writer,
            cols,
            rows,
            cursor_x: 0,
            cursor_y: 0,
            lines: vec![vec![Cell::blank(foreground, background); cols]; rows],

            ansi: AnsiParser::new(),

            foreground,
            background,
            default_foreground: foreground,
            default_background: background,
        }
    }

    fn blank(&self) -> Cell {
        Cell::blank(self.foreground, self.background)
    }

    // ---- Drawing ----------------------------------------------------------

    fn draw_cell(&mut self, x: usize, y: usize) {
        let cell = self.lines[y][x];
        let width = self.writer.char_width();
        let height = self.writer.char_height();
        let (px, py) = (x * width, y * height);

        if cell.character.is_whitespace() {
            self.writer
                .fill_rectangle(px, py, width, height, cell.background);
        } else {
            self.writer
                .write_char(px, py, cell.character, cell.foreground, cell.background);
        }
    }

    fn redraw(&mut self) {
        self.writer.clear_with(self.default_background);
        for y in 0..self.rows {
            for x in 0..self.cols {
                self.draw_cell(x, y);
            }
        }
    }

    // ---- Cells ------------------------------------------------------------

    fn get_cell(&self, x: usize, y: usize) -> Option<Cell> {
        self.lines.get(y)?.get(x).copied()
    }

    fn set_cell(&mut self, x: usize, y: usize, cell: Cell) {
        if x >= self.cols || y >= self.rows || self.lines[y][x] == cell {
            return;
        }
        self.lines[y][x] = cell;
        self.draw_cell(x, y);
    }

    fn write_at(&mut self, x: usize, y: usize, s: &str) {
        if y >= self.rows {
            return;
        }
        for (i, c) in s.chars().enumerate() {
            let x = x + i;
            if x >= self.cols {
                break;
            }
            self.set_cell(x, y, Cell::new(c, self.foreground, self.background));
        }
    }

    // ---- Cursor -----------------------------------------------------------

    fn cursor_position(&self) -> (usize, usize) {
        (self.cursor_x.min(self.cols - 1), self.cursor_y)
    }

    fn set_cursor_position(&mut self, x: usize, y: usize) {
        self.cursor_x = x.min(self.cols - 1);
        self.cursor_y = y.min(self.rows - 1);
    }

    fn newline(&mut self) {
        self.cursor_x = 0;
        self.cursor_y += 1;
        if self.cursor_y >= self.rows {
            self.scroll_up();
            self.cursor_y = self.rows - 1;
        }
    }

    // ---- Output -----------------------------------------------------------

    fn put_char_raw(&mut self, c: char) {
        match c {
            '\n' => self.newline(),

            '\r' => self.cursor_x = 0,

            // Non-destructive cursor left, like a real terminal.
            // Use `backspace()` for the destructive variant.
            '\x08' => {
                self.cursor_x = self.cursor_x.min(self.cols - 1).saturating_sub(1);
            }

            '\t' => {
                let next = (self.cursor_x / TAB_WIDTH + 1) * TAB_WIDTH;
                self.cursor_x = next.min(self.cols);
            }

            c if c.is_control() => {}

            _ => {
                if self.cursor_x >= self.cols {
                    self.newline();
                }

                let cell = Cell::new(c, self.foreground, self.background);
                self.set_cell(self.cursor_x, self.cursor_y, cell);
                self.cursor_x += 1;
            }
        }
    }

    fn put_char(&mut self, c: char) {
        match self.ansi.process(c) {
            AnsiAction::None => {}

            AnsiAction::Print(c) => self.put_char_raw(c),

            AnsiAction::Sgr => {
                ansi::apply_sgr(
                    self.ansi.params(),
                    &mut self.foreground,
                    &mut self.background,
                    self.default_foreground,
                    self.default_background,
                );
            }

            AnsiAction::EraseDisplay(mode) => {
                match mode {
                    0 => {
                        // Clear from cursor to end of screen.
                        self.clear_to_end_of_line();
                        for y in (self.cursor_y + 1)..self.rows {
                            self.clear_row(y);
                        }
                    }
                    1 => {
                        // Clear from start of screen to cursor.
                        for y in 0..self.cursor_y {
                            self.clear_row(y);
                        }
                        self.clear_range(self.cursor_y, 0);
                    }
                    2 => {
                        // Clear entire screen.
                        self.clear();
                    }
                    _ => {}
                }
            }
            AnsiAction::CursorPosition(x, y) => {
                self.set_cursor_position((x - 1) as usize, (y - 1) as usize);
            }
        }
    }

    fn write_string(&mut self, s: &str) {
        for c in s.chars() {
            self.put_char(c);
        }
    }

    // ---- Erasing ----------------------------------------------------------

    fn backspace(&mut self) -> Option<char> {
        if self.cursor_x >= self.cols {
            // Pending wrap: the last written cell is the final column.
            self.cursor_x = self.cols - 1;
        } else if self.cursor_x > 0 {
            self.cursor_x -= 1;
        } else if self.cursor_y > 0 {
            self.cursor_y -= 1;
            self.cursor_x = self.cols - 1;
        } else {
            return None;
        }

        let (x, y) = (self.cursor_x, self.cursor_y);
        let removed = self.lines[y][x].character;
        let blank = self.blank();
        self.set_cell(x, y, blank);
        Some(removed)
    }

    fn clear_range(&mut self, y: usize, from_x: usize) {
        if y >= self.rows {
            return;
        }
        let blank = self.blank();
        for x in from_x..self.cols {
            self.set_cell(x, y, blank);
        }
    }

    fn clear_row(&mut self, y: usize) {
        self.clear_range(y, 0);
    }

    fn clear_to_end_of_line(&mut self) {
        self.clear_range(self.cursor_y, self.cursor_x);
    }

    fn clear(&mut self) {
        let blank = self.blank();
        for line in &mut self.lines {
            line.fill(blank);
        }
        self.writer.clear_with(self.background);
        self.cursor_x = 0;
        self.cursor_y = 0;
    }

    fn scroll_up(&mut self) {
        let blank = self.blank();
        self.lines.remove(0);
        self.lines.push(vec![blank; self.cols]);

        // Only the text area is scrolled: the framebuffer height may not be
        // a multiple of the character height.
        let char_height = self.writer.char_height();
        let text_width = self.cols * self.writer.char_width();
        let last_row_y = (self.rows - 1) * char_height;

        self.writer
            .copy_rectangle(0, char_height, text_width, last_row_y, 0, 0);
        self.writer
            .fill_rectangle(0, last_row_y, text_width, char_height, self.background);
    }

    // ---- Font -------------------------------------------------------------

    fn set_font_size(&mut self, font_size: FontSize) {
        if self.writer.font_size() == font_size {
            return;
        }
        self.writer.set_font_size(font_size);
        self.resize();
    }

    fn set_font_weight(&mut self, font_weight: FontWeight) {
        if self.writer.font_weight() == font_weight {
            return;
        }
        self.writer.set_font_weight(font_weight);
        self.resize();
    }

    /// Rebuilds the grid for the current font metrics, keeping as much content
    /// as fits (the cursor's row stays visible), then redraws.
    fn resize(&mut self) {
        let cols = self.writer.width() / self.writer.char_width();
        let rows = self.writer.height() / self.writer.char_height();
        let blank = Cell::blank(self.default_foreground, self.default_background);

        let first_row = (self.cursor_y + 1).saturating_sub(rows);
        let mut lines = vec![vec![blank; cols]; rows];
        for (new, old) in lines.iter_mut().zip(self.lines.iter().skip(first_row)) {
            let n = cols.min(old.len());
            new[..n].copy_from_slice(&old[..n]);
        }

        self.lines = lines;
        self.cols = cols;
        self.rows = rows;
        self.cursor_y -= first_row;
        self.cursor_x = self.cursor_x.min(cols);
        self.redraw();
    }
}

impl core::fmt::Write for Console {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        self.write_string(s);
        Ok(())
    }
}
