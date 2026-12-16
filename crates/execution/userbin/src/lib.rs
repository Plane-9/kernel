#![no_std]

include!(concat!(env!("OUT_DIR"), "/programs.rs"));

pub fn get(name: &str) -> Option<&'static [u8]> {
    PROGRAMS.iter().find(|(n, _)| *n == name).map(|(_, b)| *b)
}
