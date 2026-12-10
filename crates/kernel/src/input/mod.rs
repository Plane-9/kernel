// SPDX-License-Identifier: MPL-2.0

//! Input devices, decoded into kernel-level events.

pub mod keyboard;

pub use keyboard::{Key, Keyboard};
