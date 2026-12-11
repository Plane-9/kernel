// SPDX-License-Identifier: MPL-2.0

//! Providers that need kernel services, so they cannot live in `plane9-fs`.

pub mod dev;
pub mod proc;
