// SPDX-License-Identifier: GPL-3.0-only
use core::cell::RefCell;
use core::sync::atomic::{AtomicU8, AtomicU16, Ordering};
use cortex_m::interrupt::Mutex;
use embedded_graphics::pixelcolor::{Rgb565, raw::RawU16};
use n0120_hardware::Led;

static LED: Mutex<RefCell<Option<Led>>> = Mutex::new(RefCell::new(None));
/// What the battery indicator currently owns: 0 none or app, 1 blinking, 2 solid, 3 animating,
/// 4 USB data transfer.
static BATTERY: AtomicU8 = AtomicU8::new(0);
/// The color an app set: it takes priority over the indicators until the app turns it off.
static APP: AtomicU16 = AtomicU16::new(0);
const GREEN: u16 = 0x07E0;
const BLUE: u16 = 0x239F;

/// Lights the LED in an RGB565 color; 0 turns it off.
pub fn set(color: u16) {
    APP.store(color, Ordering::Relaxed);
    BATTERY.store(0, Ordering::Relaxed);
    show(color);
}

pub fn suspend() {
    BATTERY.store(0, Ordering::Relaxed);
    show(0);
}

pub fn resume() {
    show(APP.load(Ordering::Relaxed));
}

fn app_owned() -> bool {
    APP.load(Ordering::Relaxed) != 0
}

fn show(color: u16) {
    cortex_m::interrupt::free(|cs| {
        let mut led = LED.borrow(cs).borrow_mut();
        if color != 0 || led.is_some() {
            led.get_or_insert_with(Led::new)
                .set_color(Rgb565::from(RawU16::new(color)));
        }
    })
}

/// Full blue while USB data is moving.
pub fn data() {
    if app_owned() || BATTERY.swap(4, Ordering::Relaxed) == 4 {
        return;
    }
    cortex_m::interrupt::free(|cs| {
        LED.borrow(cs)
            .borrow_mut()
            .get_or_insert_with(Led::new)
            .set_color(Rgb565::from(RawU16::new(BLUE)));
    });
}

/// Shows one colour of the battery animation (its final state is applied by `battery`).
pub fn animate(color: u16) {
    if app_owned() {
        return;
    }
    BATTERY.store(3, Ordering::Relaxed);
    show(color);
}

/// Green while the charger is charging (blinking) or done (solid); off otherwise.
pub fn battery(charging: bool, full: bool) {
    let mode = if full {
        2
    } else if charging {
        1
    } else {
        0
    };
    if app_owned() || BATTERY.swap(mode, Ordering::Relaxed) == mode {
        return;
    }
    cortex_m::interrupt::free(|cs| {
        let mut led = LED.borrow(cs).borrow_mut();
        match mode {
            0 => {
                if let Some(led) = led.as_mut() {
                    led.set_color(Rgb565::from(RawU16::new(0)));
                }
            }
            1 => led
                .get_or_insert_with(Led::new)
                .blink(Rgb565::from(RawU16::new(GREEN))),
            _ => led
                .get_or_insert_with(Led::new)
                .set_color(Rgb565::from(RawU16::new(GREEN))),
        }
    });
}
