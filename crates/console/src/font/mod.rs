mod noto_sans_mono;
pub use noto_sans_mono::NotoSansMonoFont;

use alloc::vec::Vec;

pub struct RasterizedChar {
    pub width: u64,
    pub height: u64,
    pub bitmap: Vec<u8>,
}

pub trait Font: Send + Sync {
    fn char_width(&self) -> u64;
    fn char_height(&self) -> u64;

    fn get_raster(&self, c: char) -> Option<RasterizedChar>;
    fn unknown_char_raster(&self) -> RasterizedChar;

    fn set_size(&mut self, size: u16);
    fn set_weight(&mut self, weight: u16);
}

