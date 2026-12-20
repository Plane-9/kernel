// SPDX-License-Identifier: MPL-2.0

use alloc::{boxed::Box, vec, vec::Vec};
use core::{
    cell::{RefCell, RefMut},
    ops::{Deref, DerefMut},
};

use crate::{
    ansi::{self, AnsiAction, AnsiParser},
    color::Color,
    font::Font,
    screen::Screen,
};

const TAB_WIDTH: u64 = 8;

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

pub struct Console<S: Screen> {
    inner: RefCell<ConsoleInner<S>>,
}

impl<S: Screen> Console<S> {
    pub fn new(screen: S, font: Box<dyn Font>) -> Self {
        Self {
            inner: RefCell::new(ConsoleInner::new(screen, font)),
        }
    }

    /// The cursor is taken off the screen while it changes: scrolling would copy it.
    fn edit(&self) -> Edit<'_, S> {
        let mut inner = self.inner.borrow_mut();
        inner.hide_cursor();
        Edit(inner)
    }

    pub fn set_cursor_shape(&self, shape: CursorShape) {
        self.edit().cursor_shape = shape;
    }

    pub fn cursor_shape(&self) -> CursorShape {
        self.inner.borrow().cursor_shape
    }

    // ---- Output -----------------------------------------------------------

    pub fn put_char(&self, c: char) {
        self.edit().put_char(c);
    }

    pub fn write_string(&self, s: &str) {
        self.edit().write_string(s);
    }

    /// Writes `s` starting at `(x, y)` without moving the cursor.
    /// ANSI sequences are not interpreted; text is clipped at the end of the row.
    pub fn write_at(&self, x: u64, y: u64, s: &str) {
        self.edit().write_at(x, y, s);
    }

    // ---- Erasing ----------------------------------------------------------

    /// Clears the whole screen and moves the cursor to `(0, 0)`.
    pub fn clear(&self) {
        self.edit().clear();
    }

    /// Clears the cursor's row and moves the cursor to its start.
    pub fn clear_line(&self) {
        let mut inner = self.edit();
        let y = inner.cursor_y;
        inner.clear_row(y);
        inner.cursor_x = 0;
    }

    /// Clears from the cursor to the end of its row. The cursor does not move.
    pub fn clear_to_end_of_line(&self) {
        self.edit().clear_to_end_of_line();
    }

    /// Clears row `y`. The cursor does not move.
    pub fn clear_row(&self, y: u64) {
        self.edit().clear_row(y);
    }

    /// Moves the cursor back one cell (wrapping to the end of the previous
    /// row)
    pub fn backspace(&self) -> Option<char> {
        self.edit().backspace()
    }

    // ---- Cells ------------------------------------------------------------

    pub fn get_cell(&self, x: usize, y: usize) -> Option<Cell> {
        self.inner.borrow().get_cell(x, y)
    }

    pub fn get_char(&self, x: usize, y: usize) -> Option<char> {
        self.get_cell(x, y).map(|cell| cell.character)
    }

    /// Replaces the cell at `(x, y)` and redraws it. Out-of-bounds writes are ignored.
    pub fn set_cell(&self, x: u64, y: u64, cell: Cell) {
        self.edit().set_cell(x, y, cell);
    }

    // ---- Cursor -----------------------------------------------------------

    /// Returns the cursor position as `(x, y)`, always inside the grid.
    pub fn cursor_position(&self) -> (u64, u64) {
        self.inner.borrow().cursor_position()
    }

    /// Moves the cursor, clamped to the grid.
    pub fn set_cursor_position(&self, x: u64, y: u64) {
        self.edit().set_cursor_position(x, y);
    }

    // ---- Colors -----------------------------------------------------------

    pub fn set_fg(&self, color: Color) {
        self.edit().foreground = color;
    }

    pub fn set_bg(&self, color: Color) {
        self.edit().background = color;
    }

    /// Returns the current `(foreground, background)` colors.
    pub fn colors(&self) -> (Color, Color) {
        let inner = self.inner.borrow();
        (inner.foreground, inner.background)
    }

    pub fn reset_colors(&self) {
        let mut inner = self.edit();
        inner.foreground = inner.default_foreground;
        inner.background = inner.default_background;
    }

    // ---- Geometry / font --------------------------------------------------

    pub fn cols(&self) -> u64 {
        self.inner.borrow().cols
    }

    pub fn rows(&self) -> u64 {
        self.inner.borrow().rows
    }

    /// Returns `(cols, rows)`.
    pub fn dimensions(&self) -> (u64, u64) {
        let inner = self.inner.borrow();
        (inner.cols, inner.rows)
    }

    /// Returns the `(width, height)` of a cell, in pixels.
    pub fn cell_size(&self) -> (u64, u64) {
        let inner = self.inner.borrow();
        (inner.font.char_width(), inner.font.char_height())
    }

    /// Returns the `(width, height)` of the screen, in pixels.
    pub fn screen_size(&self) -> (u64, u64) {
        self.inner.borrow().screen.dimensions()
    }

    pub fn set_font_size(&self, font_size: u16) {
        self.edit().set_font_size(font_size);
    }

    pub fn set_font_weight(&self, font_weight: u16) {
        self.edit().set_font_weight(font_weight);
    }

    /// Redraws every cell from the grid.
    pub fn redraw(&self) {
        self.edit().redraw();
    }
}

struct Edit<'a, S: Screen>(RefMut<'a, ConsoleInner<S>>);

impl<S: Screen> Drop for Edit<'_, S> {
    fn drop(&mut self) {
        self.0.show_cursor();
    }
}

impl<S: Screen> Deref for Edit<'_, S> {
    type Target = ConsoleInner<S>;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl<S: Screen> DerefMut for Edit<'_, S> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CursorShape {
    Off,
    Block,
    Line,
    Underline,
}

struct ConsoleInner<S: Screen> {
    screen: S,
    font: Box<dyn Font>,

    cols: u64,
    rows: u64,
    cursor_x: u64,
    cursor_y: u64,
    cursor_shape: CursorShape,
    drawn_cursor: Option<(u64, u64)>,
    lines: Vec<Vec<Cell>>,

    ansi: AnsiParser,

    foreground: Color,
    background: Color,
    default_foreground: Color,
    default_background: Color,
}

impl<S: Screen> ConsoleInner<S> {
    fn new(screen: S, font: Box<dyn Font>) -> Self {
        let (width, height) = screen.dimensions();
        let cols = width / font.char_width();
        let rows = height / font.char_height();
        let foreground = Color::WHITE;
        let background = Color::BLACK;

        Self {
            screen,
            font,

            cols,
            rows,
            cursor_x: 0,
            cursor_y: 0,
            cursor_shape: CursorShape::Off,
            drawn_cursor: None,
            lines: vec![vec![Cell::blank(foreground, background); cols as usize]; rows as usize],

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

    fn draw_cell(&mut self, x: u64, y: u64) {
        let cell = self.lines[y as usize][x as usize];
        let width = self.font.char_width();
        let height = self.font.char_height();
        let (px, py) = (x * width, y * height);

        if cell.character.is_whitespace() {
            self.screen
                .fill_rect(px, py, width, height, cell.background);
            return;
        }

        let raster = self
            .font
            .get_raster(cell.character)
            .unwrap_or_else(|| self.font.unknown_char_raster());

        for ry in 0..raster.height {
            for rx in 0..raster.width {
                let pixel = raster.bitmap[(ry * raster.width + rx) as usize];
                let color = cell.background.mix(&cell.foreground, pixel as f32 / 255.0);

                self.screen.put_pixel(px + rx, py + ry, color);
            }
        }
    }

    fn redraw(&mut self) {
        self.screen.clear(self.default_background);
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

    fn set_cell(&mut self, x: u64, y: u64, cell: Cell) {
        if x >= self.cols || y >= self.rows || self.lines[y as usize][x as usize] == cell {
            return;
        }
        self.lines[y as usize][x as usize] = cell;
        self.draw_cell(x, y);
    }

    fn write_at(&mut self, x: u64, y: u64, s: &str) {
        if y >= self.rows {
            return;
        }
        for (i, c) in s.chars().enumerate() {
            let x = x + i as u64;
            if x >= self.cols {
                break;
            }
            self.set_cell(x, y, Cell::new(c, self.foreground, self.background));
        }
    }

    // ---- Cursor -----------------------------------------------------------

    fn cursor_position(&self) -> (u64, u64) {
        (self.cursor_x.min(self.cols - 1), self.cursor_y)
    }

    fn set_cursor_position(&mut self, x: u64, y: u64) {
        self.cursor_x = x.min(self.cols - 1);
        self.cursor_y = y.min(self.rows - 1);
    }

    fn hide_cursor(&mut self) {
        if let Some((x, y)) = self.drawn_cursor.take()
            && x < self.cols
            && y < self.rows
        {
            self.draw_cell(x, y);
        }
    }

    fn show_cursor(&mut self) {
        let (x, y) = self.cursor_position();
        let cell = self.lines[y as usize][x as usize];
        let (width, height) = (self.font.char_width(), self.font.char_height());
        let (px, py) = (x * width, y * height);
        let thickness = (height / 8).max(1);
        match self.cursor_shape {
            CursorShape::Off => return,
            CursorShape::Block => {
                let inverse = Cell::new(cell.character, cell.background, cell.foreground);
                self.lines[y as usize][x as usize] = inverse;
                self.draw_cell(x, y);
                self.lines[y as usize][x as usize] = cell;
            }
            CursorShape::Line => self
                .screen
                .fill_rect(px, py, thickness, height, cell.foreground),
            CursorShape::Underline => self.screen.fill_rect(
                px,
                py + height - thickness,
                width,
                thickness,
                cell.foreground,
            ),
        }
        self.drawn_cursor = Some((x, y));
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
                        self.erase_line(1);
                    }
                    2 => {
                        // Clear entire screen.
                        self.clear();
                    }
                    _ => {}
                }
            }
            AnsiAction::EraseLine(mode) => self.erase_line(mode),

            AnsiAction::CursorPosition(row, col) => {
                self.set_cursor_position((col - 1) as u64, (row - 1) as u64);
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
        let removed = self.lines[y as usize][x as usize].character;
        let blank = self.blank();
        self.set_cell(x, y, blank);
        Some(removed)
    }

    fn clear_range(&mut self, y: u64, from_x: u64) {
        if y >= self.rows {
            return;
        }
        let blank = self.blank();
        for x in from_x..self.cols {
            self.set_cell(x, y, blank);
        }
    }

    fn clear_row(&mut self, y: u64) {
        self.clear_range(y, 0);
    }

    fn clear_to_end_of_line(&mut self) {
        self.clear_range(self.cursor_y, self.cursor_x);
    }

    /// `ESC[K`: 0 erases from the cursor to the end of its row, 1 from the start of
    /// the row through the cursor, 2 the whole row. The cursor does not move.
    fn erase_line(&mut self, mode: u16) {
        // A pending wrap leaves the cursor past the grid, but it shows on the last column.
        let (x, y) = self.cursor_position();
        let columns = match mode {
            0 => x..self.cols,
            1 => 0..x + 1,
            2 => 0..self.cols,
            _ => return,
        };
        let blank = self.blank();
        for x in columns {
            self.set_cell(x, y, blank);
        }
    }

    fn clear(&mut self) {
        let blank = self.blank();
        for line in &mut self.lines {
            line.fill(blank);
        }
        self.screen.clear(self.background);
        self.cursor_x = 0;
        self.cursor_y = 0;
    }

    fn scroll_up(&mut self) {
        let blank = self.blank();
        self.lines.remove(0);
        self.lines.push(vec![blank; self.cols as usize]);

        // Only the text area is scrolled: the framebuffer height may not be
        // a multiple of the character height.
        let char_height = self.font.char_height();
        let text_width = self.cols * self.font.char_width();
        let last_row_y = (self.rows - 1) * char_height;

        self.screen
            .copy_rect(0, char_height, text_width, last_row_y, 0, 0);
        self.screen
            .fill_rect(0, last_row_y, text_width, char_height, self.background);
    }

    // ---- Font -------------------------------------------------------------

    fn set_font_size(&mut self, size: u16) {
        self.font.set_size(size);
        self.resize();
    }

    fn set_font_weight(&mut self, weight: u16) {
        self.font.set_weight(weight);
        self.resize();
    }

    /// Rebuilds the grid for the current font metrics, keeping as much content
    /// as fits (the cursor's row stays visible), then redraws.
    fn resize(&mut self) {
        let (width, height) = self.screen.dimensions();
        let cols = width / self.font.char_width();
        let rows = height / self.font.char_height();
        let blank = Cell::blank(self.default_foreground, self.default_background);

        let first_row = (self.cursor_y + 1).saturating_sub(rows);
        let mut lines = vec![vec![blank; cols as usize]; rows as usize];
        for (new, old) in lines
            .iter_mut()
            .zip(self.lines.iter().skip(first_row as usize))
        {
            let n = cols.min(old.len() as u64);
            new[..n as usize].copy_from_slice(&old[..n as usize]);
        }

        self.lines = lines;
        self.cols = cols;
        self.rows = rows;
        self.cursor_y -= first_row;
        self.cursor_x = self.cursor_x.min(cols);
        self.redraw();
    }
}

impl<S: Screen> core::fmt::Write for Console<S> {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        self.write_string(s);
        Ok(())
    }
}
