// SPDX-License-Identifier: MPL-2.0

//! Providers that need kernel services, so they cannot live in `plane9-fs`.

pub mod backed;
pub mod dev;
pub mod ext4;
pub mod keys;
pub mod proc;
pub mod users;
