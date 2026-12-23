// SPDX-License-Identifier: GPL-3.0-only
//! Turns the calculator off before its battery runs flat: below about 3.5 V the voltage
//! collapses, and a brown-out in the middle of a flash write could corrupt saved data.
use core::{cell::Cell, fmt::Write, sync::atomic::{AtomicU8, Ordering}};
use cortex_m::interrupt::Mutex;
use embedded_graphics::{
    pixelcolor::Rgb565,
    prelude::{DrawTarget, Point, RgbColor, Size},
    primitives::Rectangle,
};
use n0120_hardware::{Console, Display, micros};

const CRITICAL_VOLTS: f32 = 3.5;
/// The voltage dips under load: it has to stay low for this many checks, a second apart.
const LOW_CHECKS: u8 = 10;
const CHECK_EVERY: u64 = 1_000_000;

/// (when to check next, how many checks in a row found it low)
static CHECK: Mutex<Cell<(u64, u8)>> = Mutex::new(Cell::new((0, 0)));

const ANIMATION_FRAME: u64 = 20_000;
const ANIMATION_PLUG: u64 = 400_000;
const ANIMATION_UNPLUG: u64 = 300_000;
const DATA_LED_HOLD: u64 = 1_000_000;
const GREEN: u16 = 0x07E0;
const OFF: u16 = 0;

#[derive(Clone, Copy)]
struct Animation {
    /// 1 = plugged, 2 = unplugged.
    kind: u8,
    start: u64,
    next: u64,
}

static ANIMATION: Mutex<Cell<Option<Animation>>> = Mutex::new(Cell::new(None));
/// Last USB data activity: blue stays on for a short hold after it.
static DATA_ACTIVITY: Mutex<Cell<Option<u64>>> = Mutex::new(Cell::new(None));
/// Last seen USB power state; 2 = not seen yet.
static LAST_PLUGGED: AtomicU8 = AtomicU8::new(2);

pub fn next_check() -> u64 {
    let normal = cortex_m::interrupt::free(|cs| CHECK.borrow(cs).get().0);
    let animated = cortex_m::interrupt::free(|cs| {
        ANIMATION.borrow(cs).get().map_or(u64::MAX, |animation| animation.next)
    });
    let now = micros();
    let data = cortex_m::interrupt::free(|cs| {
        DATA_ACTIVITY
            .borrow(cs)
            .get()
            .map_or(u64::MAX, |last| last.saturating_add(DATA_LED_HOLD))
    });
    let data = if now < data { data } else { u64::MAX };
    normal.min(animated).min(data)
}

pub fn led_animation_active() -> bool {
    cortex_m::interrupt::free(|cs| ANIMATION.borrow(cs).get().is_some())
}

pub fn data_led_active() -> bool {
    data_led_active_at(micros())
}

fn data_led_active_at(now: u64) -> bool {
    cortex_m::interrupt::free(|cs| {
        let cell = DATA_ACTIVITY.borrow(cs);
        let Some(last) = cell.get() else {
            return false;
        };
        if now < last.saturating_add(DATA_LED_HOLD) {
            true
        } else {
            cell.set(None);
            false
        }
    })
}

/// Called when bytes move over the USB bulk channel: full blue while data flows.
pub fn usb_activity() {
    let now = micros();
    stop_animation();
    cortex_m::interrupt::free(|cs| DATA_ACTIVITY.borrow(cs).set(Some(now)));
    crate::led::data();
}

fn mix(from: u16, to: u16, elapsed: u64, duration: u64) -> u16 {
    let mix_part = |from: u32, to: u32, max: u32| -> u32 {
        let value = from as i64 + (to as i64 - from as i64) * elapsed as i64 / duration as i64;
        value.clamp(0, max as i64) as u32
    };
    let red = mix_part(from as u32 >> 11 & 31, to as u32 >> 11 & 31, 31);
    let green = mix_part(from as u32 >> 5 & 63, to as u32 >> 5 & 63, 63);
    let blue = mix_part(from as u32 & 31, to as u32 & 31, 31);
    ((red << 11) | (green << 5) | blue) as u16
}

fn animation_color(kind: u8, elapsed: u64) -> u16 {
    if kind == 1 {
        mix(OFF, GREEN, elapsed, ANIMATION_PLUG)
    } else {
        mix(GREEN, OFF, elapsed, ANIMATION_UNPLUG)
    }
}

fn start_animation(kind: u8, now: u64) {
    crate::led::animate(animation_color(kind, 0));
    cortex_m::interrupt::free(|cs| {
        ANIMATION.borrow(cs).set(Some(Animation {
            kind,
            start: now,
            next: now + ANIMATION_FRAME,
        }));
    });
}

fn stop_animation() {
    cortex_m::interrupt::free(|cs| ANIMATION.borrow(cs).set(None));
}

pub fn charging_led_enabled() -> bool {
    match crate::storage::get(librecalc_abi::setting::CHARGING_LED) {
        Ok(value) => value.try_into().map_or(true, |bytes: [u8; 4]| u32::from_le_bytes(bytes) != 0),
        Err(_) => true,
    }
}

/// Advances the data light and the plug animation. `None` while either owns the LED, otherwise
/// whether one just ended and the battery state has to be shown again.
fn update_led(now: u64, plugged: bool, led_on: bool) -> Option<bool> {
    let previous = LAST_PLUGGED.swap(u8::from(plugged), Ordering::Relaxed);
    let had_data = cortex_m::interrupt::free(|cs| DATA_ACTIVITY.borrow(cs).get().is_some());
    if data_led_active_at(now) {
        crate::led::data();
        return None;
    }
    if led_on && previous != 2 && previous != u8::from(plugged) {
        start_animation(if plugged { 1 } else { 2 }, now);
        return None;
    }
    let Some(animation) = cortex_m::interrupt::free(|cs| ANIMATION.borrow(cs).get()) else {
        return Some(had_data);
    };
    let duration = if animation.kind == 1 {
        ANIMATION_PLUG
    } else {
        ANIMATION_UNPLUG
    };
    let elapsed = now.saturating_sub(animation.start);
    if !led_on || elapsed >= duration {
        stop_animation();
        return Some(true);
    }
    if now >= animation.next {
        crate::led::animate(animation_color(animation.kind, elapsed));
        cortex_m::interrupt::free(|cs| {
            ANIMATION.borrow(cs).set(Some(Animation {
                next: now + ANIMATION_FRAME,
                ..animation
            }));
        });
    }
    None
}

/// Standby freezes the LED in its current state, so it has to be off by then.
pub fn suspend_led() {
    stop_animation();
    cortex_m::interrupt::free(|cs| DATA_ACTIVITY.borrow(cs).set(None));
    crate::led::suspend();
}

pub fn check_battery() {
    let now = micros();
    let plugged = n0120_hardware::usb_powered();
    let charging = n0120_hardware::battery_is_charging();
    let led_on = charging_led_enabled();
    let (next, low) = cortex_m::interrupt::free(|cs| CHECK.borrow(cs).get());
    let due = now >= next;
    if update_led(now, plugged, led_on).is_some_and(|ended| ended || due) {
        let full = n0120_hardware::battery_is_full();
        crate::led::battery(led_on && charging, led_on && full);
    }
    if !due {
        return;
    }
    let empty = !charging
        && !plugged
        && n0120_hardware::battery_voltage().is_ok_and(|volts| volts < CRITICAL_VOLTS);
    let low = if empty { low + 1 } else { 0 };
    cortex_m::interrupt::free(|cs| CHECK.borrow(cs).set((now + CHECK_EVERY, low)));
    if low >= LOW_CHECKS {
        shut_down();
    }
}

fn shut_down() -> ! {
    let mut display = Display::new();
    display.clear(Rgb565::BLACK).unwrap();
    let area = Rectangle::new(Point::new(16, 100), Size::new(288, 40));
    let mut console = Console::new(&mut display, area, Rgb565::WHITE, Rgb565::BLACK);
    let _ = writeln!(console, "Battery empty: shutting down.");
    let _ = writeln!(console, "Charge the calculator.");
    let end = micros() + 3_000_000;
    while micros() < end {}
    n0120_hardware::power_off()
}
