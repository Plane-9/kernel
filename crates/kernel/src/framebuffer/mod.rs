// SPDX-License-Identifier: MPL-2.0

mod color;
pub use color::Color;

use bootloader_api::info::{FrameBuffer, PixelFormat};
use noto_sans_mono_bitmap::{get_raster, get_raster_width};


#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum FontSize {
    Size16 = 16,
    Size20 = 20,
    Size24 = 24,
    Size32 = 32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum FontWeight {
    Light,
    Regular,
    Bold,
}

impl From<FontSize> for noto_sans_mono_bitmap::RasterHeight {
    fn from(size: FontSize) -> Self {
        match size {
            FontSize::Size16 => noto_sans_mono_bitmap::RasterHeight::Size16,
            FontSize::Size20 => noto_sans_mono_bitmap::RasterHeight::Size20,
            FontSize::Size24 => noto_sans_mono_bitmap::RasterHeight::Size24,
            FontSize::Size32 => noto_sans_mono_bitmap::RasterHeight::Size32,
        }
    }
}

impl From<FontWeight> for noto_sans_mono_bitmap::FontWeight {
    fn from(weight: FontWeight) -> Self {
        match weight {
            FontWeight::Light => noto_sans_mono_bitmap::FontWeight::Light,
            FontWeight::Regular => noto_sans_mono_bitmap::FontWeight::Regular,
            FontWeight::Bold => noto_sans_mono_bitmap::FontWeight::Bold,
        }
    }
}

pub struct FramebufferWriter {
    buffer: &'static mut [u8],
    width: usize,
    height: usize,
    stride: usize,
    bytes_per_pixel: usize,
    pixel_format: PixelFormat,

    font_weight: FontWeight,
    font_size: FontSize,
}

impl FramebufferWriter {
    pub fn new(framebuffer: &'static mut FrameBuffer) -> Self {
        let info = framebuffer.info();

        Self {
            buffer: framebuffer.buffer_mut(),
            width: info.width,
            height: info.height,
            stride: info.stride,
            bytes_per_pixel: info.bytes_per_pixel,
            pixel_format: info.pixel_format,

            font_weight: FontWeight::Regular,
            font_size: FontSize::Size16,
        }
    }

    pub fn clear(&mut self) {
        self.buffer.fill(0);
    }

    pub fn clear_with(&mut self, color: Color) {
        self.fill_rectangle(0, 0, self.width, self.height, color);
    }

    pub fn fill_rectangle(
        &mut self,
        x: usize,
        y: usize,
        width: usize,
        height: usize,
        color: Color,
    ) {
        for row in y..(y + height) {
            for col in x..(x + width) {
                self.write_pixel(col, row, color);
            }
        }
    }

    pub fn write_pixel(&mut self, x: usize, y: usize, color: Color) {
        if x >= self.width || y >= self.height {
            return;
        }

        let offset = (y * self.stride + x) * self.bytes_per_pixel;

        match self.pixel_format {
            PixelFormat::Rgb => {
                self.buffer[offset] = color.r;
                self.buffer[offset + 1] = color.g;
                self.buffer[offset + 2] = color.b;
            }
            PixelFormat::Bgr => {
                self.buffer[offset] = color.b;
                self.buffer[offset + 1] = color.g;
                self.buffer[offset + 2] = color.r;
            }
            _ => return,
        }
    }

    pub fn read_pixel(&self, x: usize, y: usize) -> Option<Color> {
        if x >= self.width || y >= self.height {
            return None;
        }

        let offset = (y * self.stride + x) * self.bytes_per_pixel;

        match self.pixel_format {
            PixelFormat::Rgb => Some(Color::new(
                self.buffer[offset],
                self.buffer[offset + 1],
                self.buffer[offset + 2],
            )),
            PixelFormat::Bgr => Some(Color::new(
                self.buffer[offset + 2],
                self.buffer[offset + 1],
                self.buffer[offset],
            )),
            _ => None,
        }
    }

    pub fn copy_pixel(&mut self, src_x: usize, src_y: usize, dest_x: usize, dest_y: usize) {
        if src_x >= self.width
            || src_y >= self.height
            || dest_x >= self.width
            || dest_y >= self.height
        {
            return;
        }

        let color = match self.read_pixel(src_x, src_y) {
            Some(c) => c,
            None => return,
        };

        self.write_pixel(dest_x, dest_y, color);
    }

    pub fn copy_rectangle(
        &mut self,
        src_x: usize,
        src_y: usize,
        width: usize,
        height: usize,
        dest_x: usize,
        dest_y: usize,
    ) {
        for y in 0..height {
            for x in 0..width {
                self.copy_pixel(src_x + x, src_y + y, dest_x + x, dest_y + y);
            }
        }
    }

    pub fn write_char(
        &mut self,
        x: usize,
        y: usize,
        c: char,
        foreground: Color,
        background: Color,
    ) {
        let Some(raster) = get_raster(c, self.font_weight.into(), self.font_size.into()) else {
            return;
        };

        for (row_idx, row) in raster.raster().iter().enumerate() {
            for (col_idx, intensity) in row.iter().enumerate() {
                let color = background.mix(&foreground, (*intensity as f32) / 255.0);
                self.write_pixel(x + col_idx, y + row_idx, color);
            }
        }
    }

    pub fn char_width(&self) -> usize {
        get_raster_width(self.font_weight.into(), self.font_size.into())
    }

    pub fn char_height(&self) -> usize {
        self.font_size as usize
    }

    pub fn write_string(
        &mut self,
        x: usize,
        y: usize,
        s: &str,
        foreground: Color,
        background: Color,
    ) {
        let mut curr_x = x;
        for c in s.chars() {
            self.write_char(curr_x, y, c, foreground, background);
            curr_x += self.char_width();
        }
    }

    pub fn set_font_weight(&mut self, weight: FontWeight) {
        self.font_weight = weight;
    }

    pub fn set_font_size(&mut self, size: FontSize) {
        self.font_size = size;
    }

    pub fn font_weight(&self) -> FontWeight {
        self.font_weight
    }

    pub fn font_size(&self) -> FontSize {
        self.font_size
    }

    pub fn width(&self) -> usize {
        self.width
    }

    pub fn height(&self) -> usize {
        self.height
    }

    pub fn stride(&self) -> usize {
        self.stride
    }

    pub fn bytes_per_pixel(&self) -> usize {
        self.bytes_per_pixel
    }

    pub fn pixel_format(&self) -> PixelFormat {
        self.pixel_format
    }
}
