// SPDX-License-Identifier: GPL-3.0-only

#![no_std]

mod backlight;
mod battery;
mod console;
#[cfg(target_os = "none")]
mod crash;
mod display;
mod flash;
pub mod keyboard;
mod led;
mod mcu;
pub mod mmio;
mod rtc;
mod spi;
mod timer;
mod usb;

pub use backlight::Backlight;
pub use battery::{
    battery_is_charging, battery_is_full, battery_percentage, battery_voltage,
    initialize_battery,
};
pub use console::Console;
#[cfg(target_os = "none")]
pub use crash::panic;
pub use display::{Display, Rect, fill_rect, pull_rect, push_rect, wait_for_vblank};
pub use flash::{
    EPSILON_MAGIC, TRAMPOLINE, Trampoline, erase_internal_flash, firmware_at, pcb_revision,
    program_internal_flash, restore_pcb_revision,
};
pub use keyboard::Key;
pub use keyboard::{KEYBOARD_COLUMNS, KEYBOARD_ROWS, initialize_keyboard, read_keyboard};
pub use led::Led;
pub use mcu::{
    EPSILON_CPU_MHZ, FAST_CPU_MHZ, STOCK_CPU_MHZ, initialize_system, power_off, reset,
    screen_off, screen_on, serial_number, standby, suspend,
};
pub use mmio::*;
pub use rtc::{get_time, initialize_rtc, set_time};
pub use spi::{erase_external_flash, initialize_spi, program_external_flash};
pub use timer::{initialize_timer, micros, sleep_until};
pub use usb::{UsbBus, initialize_usb, initialize_usb_hardware, usb_powered};
