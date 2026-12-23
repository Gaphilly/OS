// SPDX-License-Identifier: GPL-3.0-only

use alloc::format;
use graphite_ui::{Align, Font, Tabs, Ui};
use librecalc_i18n::Lang;
use n0120_hardware::keyboard::Key;

#[derive(Default)]
pub struct Clock {
    tab: Tabs,
    started_us: Option<u64>,
    accumulated_us: u64,
}

impl Clock {
    pub fn open(&mut self) {
        self.tab.active = false;
    }

    pub fn show(&mut self, ui: &mut Ui, s: Lang) {
        let now_us = librecalc_abi::uptime().unwrap_or(0);
        // Before the tabs, which would take OK to enter the tab.
        if self.tab.selected == 1 && (ui.take(Key::OK) || ui.take(Key::EXE)) {
            match self.started_us.take() {
                Some(start) => self.accumulated_us += now_us.saturating_sub(start),
                None => self.started_us = Some(now_us),
            }
        }
        ui.tabs(&[s.t("clock.clock"), s.t("clock.stopwatch")], &mut self.tab);

        let text_color = ui.theme.text;
        let secondary = ui.theme.secondary;

        ui.column().grow(1).align(Align::Center).show(|ui| {
            ui.spacer();
            if self.tab.selected == 0 {
                let raw = librecalc_abi::get_time().unwrap_or(0);
                let (h, m, sec) = ((raw >> 16) & 0xFF, (raw >> 8) & 0xFF, raw & 0xFF);
                ui.text(&format!("{h:02}:{m:02}:{sec:02}"))
                    .font(Font::DisplayStrong)
                    .color(text_color);
            } else {
                let running = self
                    .started_us
                    .map_or(0, |start| now_us.saturating_sub(start));
                let total_us = self.accumulated_us + running;
                let hundredths = total_us / 10_000;
                let secs = hundredths / 100;
                let time = format!(
                    "{:02}:{:02}.{:02}",
                    secs / 60 % 100,
                    secs % 60,
                    hundredths % 100
                );
                ui.text(&time).font(Font::DisplayStrong).color(text_color);

                ui.column().height(10).show(|_| {});
                let state = if self.started_us.is_some() {
                    ui.repaint_after(20);
                    s.t("clock.running")
                } else if total_us > 0 {
                    s.t("clock.paused")
                } else {
                    s.t("clock.ready")
                };
                ui.text(state).font(Font::SmallStrong).color(secondary);
            }
            ui.spacer();
        });
    }
}
