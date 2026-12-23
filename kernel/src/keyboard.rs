// SPDX-License-Identifier: GPL-3.0-only
use core::cell::{Cell, RefCell};
use cortex_m::interrupt::Mutex;
use librecalc_abi::Error;
use n0120_hardware::{
    Backlight,
    keyboard::{Key, wait_for_key_or_deadline},
    micros,
};

static STATE: Mutex<Cell<(u64, bool, u8, bool, bool)>> = Mutex::new(Cell::new((0, false, 0, false, false)));
static SCREEN: Mutex<RefCell<Option<Screen>>> = Mutex::new(RefCell::new(None));

const FORCE_CLOSE: u64 = 1 << Key::Shift as u8 | 1 << Key::Alpha as u8 | 1 << Key::Home as u8;
const DIM_AFTER: u64 = 30_000_000;
const DARK_AFTER: u64 = 60_000_000;
const DIM_LEVEL: u8 = 2;

#[derive(Clone, Copy, PartialEq)]
enum Shown {
    Bright,
    Dim,
    Dark,
}

struct Screen {
    backlight: Backlight,
    level: u8,
    active: u64,
    shown: Shown,
}

pub fn set_brightness(level: u32) {
    let level = if level == 0 {
        8
    } else {
        level.min(Backlight::MAX_LEVEL.into()) as u8
    };
    cortex_m::interrupt::free(|cs| {
        let mut screen = SCREEN.borrow(cs).borrow_mut();
        match screen.as_mut() {
            Some(screen) => {
                screen.backlight.set_level(level);
                (screen.level, screen.active, screen.shown) = (level, micros(), Shown::Bright);
            }
            None => {
                *screen = Some(Screen {
                    backlight: Backlight::new(level),
                    level,
                    active: micros(),
                    shown: Shown::Bright,
                })
            }
        }
    });
}

fn auto_off() -> Option<u64> {
    let stored = crate::storage::get(librecalc_abi::setting::AUTO_OFF);
    let minutes = match stored.map_or(0, |value| value.try_into().map_or(0, u32::from_le_bytes)) {
        0 => 5,
        u32::MAX => return None,
        minutes => u64::from(minutes),
    };
    Some(minutes * 60_000_000)
}

/// Dims and darkens the screen when idle, and lights it up again when a key is down.
pub fn screen_deadline(key_held: bool) -> (u64, bool) {
    let now = micros();
    let powered = n0120_hardware::usb_powered();
    cortex_m::interrupt::free(|cs| {
        let mut screen = SCREEN.borrow(cs).borrow_mut();
        let screen = screen.as_mut().unwrap();
        let mut woke = false;
        if key_held || powered {
            woke = key_held && screen.shown == Shown::Dark;
            if screen.shown != Shown::Bright {
                screen.backlight.set_level(screen.level);
                screen.shown = Shown::Bright;
            }
            screen.active = now;
        }
        let idle = now.saturating_sub(screen.active);
        if idle >= DARK_AFTER && screen.shown != Shown::Dark {
            screen.backlight.turn_off();
            screen.shown = Shown::Dark;
        } else if idle >= DIM_AFTER && screen.shown == Shown::Bright {
            screen.backlight.set_level(screen.level.min(DIM_LEVEL));
            screen.shown = Shown::Dim;
        }
        let deadline = match screen.shown {
            Shown::Bright => screen.active + DIM_AFTER,
            Shown::Dim => screen.active + DARK_AFTER,
            Shown::Dark => auto_off().map_or(u64::MAX, |after| screen.active + after),
        };
        (deadline, woke)
    })
}

fn sleepy() -> bool {
    let now = micros();
    let idle = cortex_m::interrupt::free(|cs| {
        let screen = SCREEN.borrow(cs).borrow();
        now.saturating_sub(screen.as_ref().unwrap().active)
    });
    auto_off().is_some_and(|after| idle >= after)
        && !n0120_hardware::usb_powered()
        && !crate::usb::computer()
}

fn wait_onoff_released() {
    while Key::OnOff.is_pressed(n0120_hardware::read_keyboard()) {}
    let end = micros() + 20_000;
    while micros() < end {}
}

fn standby(level: u8) -> Backlight {
    crate::power::suspend_led();
    let backlight = n0120_hardware::standby(level);
    crate::led::resume();
    backlight
}

/// Screen off while the charger LED stays alive: the CPU keeps running so the LED can blink,
/// turn solid when full, and go off when unplugged. Deep standby stops the timer and freezes it.
fn charging_sleep(level: u8) -> Backlight {
    wait_onoff_released();
    n0120_hardware::screen_off();
    loop {
        crate::power::check_battery();
        let keep_awake = crate::power::led_animation_active()
        || crate::power::data_led_active()
        || (crate::power::charging_led_enabled()
                && n0120_hardware::usb_powered()
                && (n0120_hardware::battery_is_charging() || n0120_hardware::battery_is_full()));
        if !keep_awake {
            // Unplugged (or indicator turned off): normal deep standby, LED already off.
            return standby(level);
        }
        if Key::OnOff.is_pressed(n0120_hardware::read_keyboard()) {
            wait_onoff_released();
            return n0120_hardware::screen_on(level);
        }
        let end = micros() + 20_000;
        while micros() < end {
            if Key::OnOff.is_pressed(n0120_hardware::read_keyboard()) {
                break;
            }
        }
    }
}

fn sleep() {
    let level = cortex_m::interrupt::free(|cs| SCREEN.borrow(cs).borrow().as_ref().unwrap().level);
    let charging = n0120_hardware::battery_is_charging();
    let full = n0120_hardware::battery_is_full();
    let backlight = if crate::power::charging_led_enabled() && (charging || full) {
        charging_sleep(level)
    } else {
        standby(level)
    };
    cortex_m::interrupt::free(|cs| {
        SCREEN.borrow(cs).replace(Some(Screen {
            backlight,
            level,
            active: micros(),
            shown: Shown::Bright,
        }));
    });
}

pub fn wait_event(owner: u32, next: &mut Option<usize>, previous: u64, timeout_us: u32) -> u64 {
    let end = micros() + u64::from(timeout_us);
    loop {
        let mut raw = n0120_hardware::read_keyboard();
        if Key::OnOff.is_pressed(raw) || raw == 0 && sleepy() {
            sleep();
            raw = n0120_hardware::read_keyboard();
        }
        crate::power::check_battery();
        let (screen_deadline, woke) = screen_deadline(raw != 0);
        if woke {
            // The key that lit the screen up isn't typed.
            while n0120_hardware::read_keyboard() != 0 {}
            raw = 0;
        }
        let keys = update_keys(raw, owner, next);
        if keys != previous || next.is_some() || micros() >= end {
            return keys;
        }
        cortex_m::interrupt::free(|_| {
            if crate::usb::computer() == Key::Computer.is_pressed(keys) {
                wait_for_key_or_deadline(
                    end.min(screen_deadline).min(crate::power::next_check()),
                    raw != 0,
                );
            }
        });
    }
}

/// Waits until `end` like `wait_event`, so that OnOff, auto-off and force-close still work.
pub fn sleep_until(owner: u32, next: &mut Option<usize>, end: u64) {
    let mut keys = u64::MAX;
    while next.is_none() && micros() < end {
        let timeout = (end - micros()).min(u32::MAX.into()) as u32;
        keys = wait_event(owner, next, keys, timeout);
    }
}

/// Whether SHIFT, ALPHA and HOME were just pressed together, read straight from the keys for an
/// app that isn't waiting for them. They then count as seen, so the next app isn't closed too.
pub fn force_close_pressed() -> bool {
    let keys = n0120_hardware::read_keyboard();
    cortex_m::interrupt::free(|cs| {
        let state = STATE.borrow(cs);
        let pressed = keys & !state.get().0;
        let close = keys & FORCE_CLOSE == FORCE_CLOSE && pressed & FORCE_CLOSE != 0;
        if close {
            state.set((keys, false, 0, false, false));
        }
        close
    })
}

fn update_keys(keys: u64, owner: u32, next: &mut Option<usize>) -> u64 {
    let (keys, force_close) = cortex_m::interrupt::free(|cs| {
        let state = STATE.borrow(cs);
        let (previous, mut shift, mut alpha, mut shift_used, mut alpha_used) = state.get();
        let pressed = keys & !previous;
        let shift_down = Key::Shift.is_pressed(keys);
        let alpha_down = Key::Alpha.is_pressed(keys);
        if Key::Shift.is_pressed(pressed) {
            shift = !shift;
        }
        if Key::Alpha.is_pressed(pressed) {
            alpha = (alpha + 1) % 3;
        }
        let shown = keys
            | u64::from(crate::usb::computer()) << Key::Computer as u8
            | u64::from(shift) << Key::ShiftOn as u8
            | u64::from(alpha) << Key::AlphaOn as u8;
        if pressed & !(1 << Key::Shift as u8 | 1 << Key::Alpha as u8) != 0 {
            // A modifier held through another key stays active until released;
            // a toggled one is consumed after a single key.
            if shift_down {
                shift_used = true;
            } else {
                shift = false;
                shift_used = false;
            }
            if alpha_down {
                alpha_used = true;
            } else {
                if alpha != 2 {
                    alpha = 0;
                }
                alpha_used = false;
            }
        }
        if !shift_down && shift_used {
            shift = false;
            shift_used = false;
        }
        if !alpha_down && alpha_used {
            if alpha != 2 {
                alpha = 0;
            }
            alpha_used = false;
        }
        let force_close = keys & FORCE_CLOSE == FORCE_CLOSE && pressed & FORCE_CLOSE != 0;
        if force_close {
            (shift, alpha, shift_used, alpha_used) = (false, 0, false, false);
        }
        state.set((keys, shift, alpha, shift_used, alpha_used));
        (shown, force_close)
    });
    if force_close {
        *next = Some(crate::process::exit(owner, Err(Error::EINTR)));
    }
    keys
}
