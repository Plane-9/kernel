use crate::color::Color;

pub trait Screen {
    fn dimensions(&self) -> (u64, u64);
    fn clear(&self, color: Color);

    fn fill_rect(&self, x: u64, y: u64, width: u64, height: u64, color: Color);
    fn copy_rect(&self, src_x: u64, src_y: u64, width: u64, height: u64, dest_x: u64, dest_y: u64);

    fn put_pixel(&self, x: u64, y: u64, color: Color) {
        self.fill_rect(x, y, 1, 1, color);
    }
}
