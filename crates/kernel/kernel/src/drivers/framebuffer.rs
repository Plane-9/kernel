// SPDX-License-Identifier: MPL-2.0

use bootloader_api::info::{FrameBuffer, PixelFormat};
use console::Color;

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
        }
    }

    pub fn clear(&mut self) {
        self.buffer.fill(0);
    }

    pub fn clear_with(&mut self, color: Color) {
        self.fill_rectangle(0, 0, self.width, self.height, color);
    }

    /// Byte offset of pixel `(x, y)`. The caller checks bounds.
    #[inline]
    fn offset(&self, x: usize, y: usize) -> usize {
        (y * self.stride + x) * self.bytes_per_pixel
    }

    /// The bytes of one pixel in the framebuffer's format, or `None` for
    /// unsupported formats.
    #[inline]
    fn encode(&self, color: Color) -> Option<[u8; 4]> {
        match self.pixel_format {
            PixelFormat::Rgb => Some([color.r, color.g, color.b, 0]),
            PixelFormat::Bgr => Some([color.b, color.g, color.r, 0]),
            _ => None,
        }
    }

    /// Clips a rectangle to the framebuffer, returning its visible `(width, height)`.
    fn clip(&self, x: usize, y: usize, width: usize, height: usize) -> (usize, usize) {
        (
            width.min(self.width.saturating_sub(x)),
            height.min(self.height.saturating_sub(y)),
        )
    }

    pub fn fill_rectangle(
        &mut self,
        x: usize,
        y: usize,
        width: usize,
        height: usize,
        color: Color,
    ) {
        let (width, height) = self.clip(x, y, width, height);
        let Some(pixel) = self.encode(color) else {
            return;
        };
        if width == 0 || height == 0 {
            return;
        }

        let bpp = self.bytes_per_pixel;
        let row_len = width * bpp;

        // Fill the first row pixel by pixel, then memcpy it into the others.
        let first = self.offset(x, y);
        for chunk in self.buffer[first..first + row_len].chunks_exact_mut(bpp) {
            chunk.copy_from_slice(&pixel[..bpp]);
        }
        for row in 1..height {
            let dest = self.offset(x, y + row);
            self.buffer.copy_within(first..first + row_len, dest);
        }
    }

    pub fn write_pixel(&mut self, x: usize, y: usize, color: Color) {
        if x >= self.width || y >= self.height {
            return;
        }
        let Some(pixel) = self.encode(color) else {
            return;
        };
        let offset = self.offset(x, y);
        let bpp = self.bytes_per_pixel;
        self.buffer[offset..offset + bpp].copy_from_slice(&pixel[..bpp]);
    }

    pub fn read_pixel(&self, x: usize, y: usize) -> Option<Color> {
        if x >= self.width || y >= self.height {
            return None;
        }

        let offset = self.offset(x, y);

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
        self.copy_rectangle(src_x, src_y, 1, 1, dest_x, dest_y);
    }

    /// Copies a rectangle within the framebuffer. Overlapping source and
    /// destination are handled (each row is a `memmove`).
    pub fn copy_rectangle(
        &mut self,
        src_x: usize,
        src_y: usize,
        width: usize,
        height: usize,
        dest_x: usize,
        dest_y: usize,
    ) {
        let (src_w, src_h) = self.clip(src_x, src_y, width, height);
        let (dst_w, dst_h) = self.clip(dest_x, dest_y, width, height);
        let (width, height) = (src_w.min(dst_w), src_h.min(dst_h));
        if width == 0 || height == 0 {
            return;
        }

        let row_len = width * self.bytes_per_pixel;
        let mut copy_row = |row: usize| {
            let src = self.offset(src_x, src_y + row);
            let dest = self.offset(dest_x, dest_y + row);
            self.buffer.copy_within(src..src + row_len, dest);
        };

        // Moving up: copy top-down; moving down: bottom-up, so rows are
        // read before they are overwritten.
        if dest_y <= src_y {
            (0..height).for_each(&mut copy_row);
        } else {
            (0..height).rev().for_each(&mut copy_row);
        }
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
