use alloc::{vec, vec::Vec};
use noto_sans_mono_bitmap::{FontWeight, RasterHeight, get_raster, get_raster_width};

use crate::font::{Font, RasterizedChar};

pub struct NotoSansMonoFont {
    size: RasterHeight,
    weight: FontWeight,
}

impl NotoSansMonoFont {
    pub fn new() -> Self {
        Self {
            size: RasterHeight::Size16,
            weight: FontWeight::Regular,
        }
    }
}

const POSSIBLE_SIZES: [u16; 4] = [16, 20, 24, 32];
const POSSIBLE_WEIGHTS: [u16; 3] = [300, 400, 700];

impl Font for NotoSansMonoFont {
    fn char_height(&self) -> u64 {
        self.size as usize as u64
    }

    fn char_width(&self) -> u64 {
        get_raster_width(self.weight, self.size) as u64
    }

    fn get_raster(&self, c: char) -> Option<super::RasterizedChar> {
        let Some(raster) = get_raster(c, self.weight, self.size) else {
            return None;
        };

        let mut bitmap = Vec::with_capacity(raster.width() as usize * raster.height() as usize);
        for y in 0..raster.height() {
            for x in 0..raster.width() {
                let pixel = raster.raster()[y as usize][x as usize];
                bitmap.push(pixel);
            }
        }

        Some(RasterizedChar {
            width: raster.width() as u64,
            height: raster.height() as u64,
            bitmap,
        })
    }

    fn unknown_char_raster(&self) -> super::RasterizedChar {
        self.get_raster('?').unwrap_or_else(|| RasterizedChar {
            width: self.char_width(),
            height: self.char_height(),
            bitmap: vec![0; (self.char_width() * self.char_height()) as usize],
        })
    }

    fn set_size(&mut self, size: u16) {
        let nearest_size = to_nearest(size, &POSSIBLE_SIZES);
        self.size = match nearest_size {
            16 => RasterHeight::Size16,
            20 => RasterHeight::Size20,
            24 => RasterHeight::Size24,
            32 => RasterHeight::Size32,
            _ => unreachable!(),
        };
    }

    fn set_weight(&mut self, weight: u16) {
        let nearest_weight = to_nearest(weight, &POSSIBLE_WEIGHTS);
        self.weight = match nearest_weight {
            300 => FontWeight::Light,
            400 => FontWeight::Regular,
            700 => FontWeight::Bold,
            _ => unreachable!(),
        };
    }
}

fn to_nearest(value: u16, possible_values: &[u16]) -> u16 {
    let mut nearest = possible_values[0];
    let mut min_diff = (value as i32 - nearest as i32).abs();

    for &v in possible_values.iter() {
        let diff = (value as i32 - v as i32).abs();
        if diff < min_diff {
            min_diff = diff;
            nearest = v;
        }
    }

    nearest
}
