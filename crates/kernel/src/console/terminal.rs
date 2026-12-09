// SPDX-License-Identifier: MPL-2.0

use core::cell::{Ref, RefCell, RefMut};

use crate::{
    console::ansi::{self, AnsiAction, AnsiParser}, framebuffer::{Color, FontSize, FontWeight, FramebufferWriter},
};

pub struct Terminal {
    inner: RefCell<TerminalInner>,
}

impl Terminal {
    pub fn new(writer: FramebufferWriter) -> Self {
        Self {
            inner: RefCell::new(TerminalInner::new(writer)),
        }
    }

    pub fn put_char(&self, c: char) {
        self.inner.borrow_mut().put_char(c);
    }

    pub fn write_string(&self, s: &str) {
        self.inner.borrow_mut().write_string(s);
    }

    pub fn clear(&self) {
        self.inner.borrow_mut().clear();
    }

    pub fn set_fg(&self, color: Color) {
        self.inner.borrow_mut().set_fg(color);
    }

    pub fn set_bg(&self, color: Color) {
        self.inner.borrow_mut().set_bg(color);
    }

    pub fn cols(&self) -> usize {
        self.inner.borrow().cols
    }

    pub fn rows(&self) -> usize {
        self.inner.borrow().rows
    }

    pub fn cursor_position(&self) -> (usize, usize) {
        let inner = self.inner.borrow();
        (inner.cursor_x, inner.cursor_y)
    }

    pub fn set_cursor_position(&self, x: usize, y: usize) {
        let mut inner = self.inner.borrow_mut();
        inner.cursor_x = x.min(inner.cols - 1);
        inner.cursor_y = y.min(inner.rows - 1);
    }

    pub fn set_font_size(&self, font_size: FontSize) {
        self.inner.borrow_mut().set_font_size(font_size);
    }

    pub fn writer(&self) -> Ref<'_, FramebufferWriter> {
        Ref::map(self.inner.borrow(), |inner| &inner.writer)
    }

    pub fn writer_mut(&self) -> RefMut<'_, FramebufferWriter> {
        RefMut::map(self.inner.borrow_mut(), |inner| &mut inner.writer)
    }
}

struct TerminalInner {
    pub writer: FramebufferWriter,
    pub cols: usize,
    pub rows: usize,
    pub cursor_x: usize,
    pub cursor_y: usize,
    foreground: Color,
    background: Color,

    ansi: AnsiParser,

    default_foreground: Color,
    default_background: Color,
}

impl TerminalInner {
    pub fn new(writer: FramebufferWriter) -> Self {
        let cols = writer.width() / writer.char_width();
        let rows = writer.height() / writer.char_height();

        Self {
            writer,
            cols,
            rows,
            cursor_x: 0,
            cursor_y: 0,

            foreground: Color::WHITE,
            background: Color::BLACK,

            default_foreground: Color::WHITE,
            default_background: Color::BLACK,

            ansi: AnsiParser::new(),
        }
    }

    fn put_char_raw(&mut self, c: char) {
        match c {
            '\n' => {
                self.cursor_x = 0;
                self.cursor_y += 1;
            }

            '\r' => {
                self.cursor_x = 0;
            }

            '\x08' => {
                self.cursor_x = self.cursor_x.saturating_sub(1);
            }

            _ => {
                if self.cursor_x >= self.cols {
                    self.cursor_x = 0;
                    self.cursor_y += 1;
                }

                if self.cursor_y >= self.rows {
                    self.scroll_up();
                    self.cursor_y = self.rows - 1;
                }

                let x = self.cursor_x * self.writer.char_width();
                let y = self.cursor_y * self.writer.char_height();

                self.writer
                    .write_char(x, y, c, self.foreground, self.background);

                self.cursor_x += 1;
            }
        }
    }

    pub fn put_char(&mut self, c: char) {
        match self.ansi.process(c) {
            AnsiAction::None => {}

            AnsiAction::Print(c) => {
                self.put_char_raw(c);
            }

            AnsiAction::Sgr => {
                ansi::apply_sgr(
                    self.ansi.params(),
                    &mut self.foreground,
                    &mut self.background,
                    self.default_foreground,
                    self.default_background,
                );
            }
        }
    }

    pub fn write_string(&mut self, s: &str) {
        for c in s.chars() {
            self.put_char(c);
        }
    }

    pub fn scroll_up(&mut self) {
        // Copy all lines up by one line
        self.writer.copy_rectangle(
            0,
            self.writer.char_height(),
            self.writer.width(),
            self.writer.height() - self.writer.char_height(),
            0,
            0,
        );
        // Clear the last line
        self.writer.fill_rectangle(
            0,
            self.writer.height() - self.writer.char_height(),
            self.writer.width(),
            self.writer.char_height(),
            self.background,
        );
    }

    pub fn clear(&mut self) {
        self.writer.clear_with(self.background);
        self.cursor_x = 0;
        self.cursor_y = 0;
    }

    pub fn set_fg(&mut self, color: Color) {
        self.foreground = color;
    }

    pub fn set_bg(&mut self, color: Color) {
        self.background = color;
    }

    pub fn writer(&self) -> &FramebufferWriter {
        &self.writer
    }

    pub fn set_font_size(&mut self, font_size: FontSize) {
        if self.writer.font_size() == font_size {
            return;
        }

        self.writer.set_font_size(font_size);
        self.cols = self.writer.width() / self.writer.char_width();
        self.rows = self.writer.height() / self.writer.char_height();
    }

    pub fn set_font_weight(&mut self, font_weight: FontWeight) {
        if self.writer.font_weight() == font_weight {
            return;
        }

        self.writer.set_font_weight(font_weight);
        self.cols = self.writer.width() / self.writer.char_width();
        self.rows = self.writer.height() / self.writer.char_height();
    }
}

impl core::fmt::Write for Terminal {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        self.write_string(s);
        Ok(())
    }
}
