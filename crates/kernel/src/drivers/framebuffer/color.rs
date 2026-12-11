// SPDX-License-Identifier: MPL-2.0

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Color {
    pub const BLACK: Color = Color { r: 0, g: 0, b: 0 };
    pub const WHITE: Color = Color {
        r: 255,
        g: 255,
        b: 255,
    };
    pub const RED: Color = Color { r: 255, g: 0, b: 0 };
    pub const GREEN: Color = Color { r: 0, g: 255, b: 0 };
    pub const BLUE: Color = Color { r: 0, g: 0, b: 255 };

    pub fn new(r: u8, g: u8, b: u8) -> Self {
        Color { r, g, b }
    }

    pub fn from_array(arr: [u8; 3]) -> Self {
        Color {
            r: arr[0],
            g: arr[1],
            b: arr[2],
        }
    }

    pub fn mix(&self, other: &Color, factor: f32) -> Color {
        let r = (self.r as f32 * (1.0 - factor) + other.r as f32 * factor) as u8;
        let g = (self.g as f32 * (1.0 - factor) + other.g as f32 * factor) as u8;
        let b = (self.b as f32 * (1.0 - factor) + other.b as f32 * factor) as u8;
        Color { r, g, b }
    }

    /// Integer blend: `amount` 0 gives `self`, 255 gives `other`.
    /// Avoids floats, which are software-emulated on the kernel target.
    pub fn lerp(&self, other: &Color, amount: u8) -> Color {
        let a = amount as u16;
        let blend =
            |from: u8, to: u8| ((from as u16 * (255 - a) + to as u16 * a + 127) / 255) as u8;
        Color {
            r: blend(self.r, other.r),
            g: blend(self.g, other.g),
            b: blend(self.b, other.b),
        }
    }

    pub fn to_array(&self) -> [u8; 3] {
        [self.r, self.g, self.b]
    }
}
