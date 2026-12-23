// SPDX-License-Identifier: GPL-3.0-only

use embedded_graphics::{pixelcolor::Rgb565, prelude::IntoStorage};

use crate::mcu::{GPIOB, GPIOC, ahb_frequency, set_alternate_function, set_field};

const PERIOD: u16 = 58;
/// Slow blink: 0.5 s on, then 1 s off.
const SLOW_PERIOD: u16 = 15_000;
const SLOW_ON: u16 = 5_000;
const PINS: [(usize, u32); 3] = [(GPIOB, 4), (GPIOB, 5), (GPIOC, 8)];

pub struct Led {
    enabled: bool,
    slow: bool,
}

impl Led {
    fn configure_timer(slow: bool) {
        let timer = unsafe { &*stm32h7::stm32h725::TIM3::ptr() };
        let frequency = ahb_frequency();
        let psc = if slow {
            frequency / 10_000 - 1
        } else {
            2048 * (frequency / 1_000_000) / 135 - 1
        };
        timer.psc().write(|w| unsafe { w.bits(psc) });
        timer
            .arr()
            .write(|w| unsafe { w.bits(u32::from(if slow { SLOW_PERIOD } else { PERIOD }) - 1) });
        timer.egr().write(|w| w.ug().update());
    }

    #[allow(clippy::new_without_default)]
    pub fn new() -> Self {
        let rcc = unsafe { &*stm32h7::stm32h725::RCC::ptr() };
        let timer = unsafe { &*stm32h7::stm32h725::TIM3::ptr() };

        rcc.ahb4enr()
            .modify(|_, w| w.gpioben().enabled().gpiocen().enabled());
        rcc.apb1lenr().modify(|_, w| w.tim3en().enabled());
        let _ = rcc.apb1lenr().read().bits();
        rcc.apb1lrstr().modify(|_, w| w.tim3rst().set_bit());
        rcc.apb1lrstr().modify(|_, w| w.tim3rst().clear_bit());

        Self::configure_timer(false);
        timer
            .ccmr1_output()
            .write(|w| w.oc1m().pwm_mode2().oc2m().pwm_mode2());
        timer.ccmr2_output().write(|w| w.oc3m().pwm_mode2());
        for channel in 0..3 {
            timer
                .ccr(channel)
                .write(|w| unsafe { w.bits(u32::from(PERIOD)) });
        }
        timer.sr().write(|w| unsafe { w.bits(0) });

        for (port, pin) in PINS {
            set_field(port, 0x04, pin, 1, 0);
            set_field(port, 0x08, pin * 2, 2, 0);
            set_field(port, 0x0C, pin * 2, 2, 0);
            set_alternate_function(port, pin, 2);
            set_field(port, 0x00, pin * 2, 2, 3);
        }

        Self {
            enabled: false,
            slow: false,
        }
    }

    pub fn set_color(&mut self, color: Rgb565) {
        if self.slow {
            Self::configure_timer(false);
            self.slow = false;
        }
        self.show(color, u32::from(PERIOD), u32::from(PERIOD));
    }

    pub fn blink(&mut self, color: Rgb565) {
        if !self.slow {
            Self::configure_timer(true);
            self.slow = true;
        }
        self.show(color, u32::from(SLOW_PERIOD), u32::from(SLOW_ON));
    }

    /// Lights each channel for `on` of every `period` ticks at full component.
    fn show(&mut self, color: Rgb565, period: u32, on: u32) {
        let bits = color.into_storage();
        let timer = unsafe { &*stm32h7::stm32h725::TIM3::ptr() };
        if bits == 0 {
            if self.enabled {
                timer.ccer().write(|w| unsafe { w.bits(0) });
                timer.cr1().write(|w| w.cen().disabled());
                for (port, pin) in PINS {
                    set_field(port, 0x00, pin * 2, 2, 3);
                }
                self.enabled = false;
            }
            return;
        }

        for (channel, component, maximum) in [
            (0, (bits >> 11) & 31, 31),
            (1, (bits >> 5) & 63, 63),
            (2, bits & 31, 31),
        ] {
            let compare = period - u32::from(component) * on / maximum;
            timer.ccr(channel).write(|w| unsafe { w.bits(compare) });
        }
        if !self.enabled {
            for (port, pin) in PINS {
                set_field(port, 0x00, pin * 2, 2, 2);
            }
            timer
                .ccer()
                .write(|w| w.cc1e().enabled().cc2e().enabled().cc3e().enabled());
            timer.cr1().write(|w| w.cen().enabled());
            self.enabled = true;
        }
    }
}
