// SPDX-License-Identifier: GPL-3.0-only

#![no_std]
mod status;
pub use status::Error;

pub mod app;
pub use app::{AppAllocator, AppHeader, ExternalAppHeader};
pub mod syscalls;
use n0120_hardware::Rect;

pub mod setting;

pub const USB_PACKET_SIZE: usize = 64;
pub const USB_BLOCK_SIZE: usize = 2048;
pub const CLIPBOARD_SIZE: usize = 1024;
pub const STORE_KEYS: usize = 256;
pub const PYTHON_QUOTA: usize = 96 * 1024;

crate::syscall_definitions!(app_calls);

/// A setting's value, `ENOENT` while it was never set.
pub fn setting(key: &[u8]) -> Result<u32, Error> {
    store_get(key)?
        .try_into()
        .map(u32::from_le_bytes)
        .map_err(|_| Error::EINVAL)
}

pub fn set_setting(key: &[u8], value: u32) -> Result<(), Error> {
    store_set(key, &value.to_le_bytes())
}
