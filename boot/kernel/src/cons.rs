use core::{cell::RefCell, fmt::Write};

use alloc::boxed::Box;
use console::{Color, Console, CursorShape, font::NotoSansMonoFont};
use spin::Mutex;

use crate::{
    drivers::{debugcon, framebuffer::FramebufferWriter},
    input,
    params::{self, Serial},
    task,
};

static CONSOLE: Mutex<Option<Console<FramebufferScreen>>> = Mutex::new(None);

struct FramebufferScreen {
    writer: RefCell<FramebufferWriter>,
}

impl console::Screen for FramebufferScreen {
    fn dimensions(&self) -> (u64, u64) {
        (
            self.writer.borrow().width() as u64,
            self.writer.borrow().height() as u64,
        )
    }

    fn clear(&self, color: Color) {
        if color.r == 0 && color.g == 0 && color.b == 0 {
            self.writer.borrow_mut().clear();
        } else {
            self.writer.borrow_mut().clear_with(color);
        }
    }

    fn copy_rect(&self, src_x: u64, src_y: u64, width: u64, height: u64, dest_x: u64, dest_y: u64) {
        self.writer.borrow_mut().copy_rectangle(
            src_x as usize,
            src_y as usize,
            width as usize,
            height as usize,
            dest_x as usize,
            dest_y as usize,
        );
    }

    fn fill_rect(&self, x: u64, y: u64, width: u64, height: u64, color: Color) {
        self.writer.borrow_mut().fill_rectangle(
            x as usize,
            y as usize,
            width as usize,
            height as usize,
            color,
        );
    }

    fn put_pixel(&self, x: u64, y: u64, color: Color) {
        self.writer
            .borrow_mut()
            .write_pixel(x as usize, y as usize, color);
    }
}

pub fn init(writer: FramebufferWriter) {
    let screen = FramebufferScreen {
        writer: RefCell::new(writer),
    };
    let font = Box::new(NotoSansMonoFont::new());
    let console = Console::new(screen, font);
    *CONSOLE.lock() = Some(console);
}

/// Runs `f` with exclusive access to the global console, with interrupts
/// disabled. Returns `None` if the console has not been initialized.
///
/// Use this to batch several operations so they are not interleaved with
/// output from other contexts.
pub fn with_console<R>(f: impl FnOnce(&mut Console<FramebufferScreen>) -> R) -> Option<R> {
    x86_64::instructions::interrupts::without_interrupts(|| CONSOLE.lock().as_mut().map(f))
}

pub fn backspace() {
    with_console(|console| {
        console.backspace();
    });
}

pub fn set_cursor_shape(shape: CursorShape) {
    with_console(|console| console.set_cursor_shape(shape));
}

pub fn cursor_shape() -> CursorShape {
    with_console(|console| console.cursor_shape()).unwrap_or(CursorShape::Off)
}

/// The text grid and its sizes in pixels.
#[derive(Default)]
pub struct Geometry {
    pub rows: u64,
    pub cols: u64,
    pub cell_width: u64,
    pub cell_height: u64,
    pub width: u64,
    pub height: u64,
}

pub fn geometry() -> Geometry {
    with_console(|console| {
        let (cols, rows) = console.dimensions();
        let (cell_width, cell_height) = console.cell_size();
        let (width, height) = console.screen_size();
        Geometry {
            rows,
            cols,
            cell_width,
            cell_height,
            width,
            height,
        }
    })
    .unwrap_or_default()
}

pub fn set_font_size(size: u16) {
    change_grid(|console| console.set_font_size(size));
}

pub fn set_font_weight(weight: u16) {
    change_grid(|console| console.set_font_weight(weight));
}

/// Runs `change`, and tells the foreground group if the text grid is another size after it.
fn change_grid(change: impl FnOnce(&mut Console<FramebufferScreen>)) {
    let resized = with_console(|console| {
        let before = console.dimensions();
        change(console);
        console.dimensions() != before
    });
    let group = input::foreground();
    if resized == Some(true) && group != 0 {
        task::note::post_group(group, "winch");
    }
}

/// Writes to the screen and the serial port, so the console works from either.
pub fn write_terminal(args: core::fmt::Arguments) {
    copy_terminal(args);
    _print(args);
}

/// Like `backspace`, also on the serial port.
pub fn backspace_terminal() {
    copy_terminal(format_args!("\x08"));
    backspace();
}

/// Copies terminal output to the ports that the parameters choose.
fn copy_terminal(args: core::fmt::Arguments) {
    let params = params::get();
    if params.serial == Serial::All {
        crate::serial_print!("{}", args);
    }
    if params.debugcon {
        debugcon::print(args);
    }
}

#[doc(hidden)]
pub fn _print(args: core::fmt::Arguments) {
    with_console(|console| {
        console.write_fmt(args).unwrap();
    });
}

#[macro_export]
macro_rules! print {
    ($($arg:tt)*) => {
        $crate::cons::_print(core::format_args!($($arg)*))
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
