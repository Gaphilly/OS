// SPDX-License-Identifier: GPL-3.0-only

use crate::{Align, Font, Icon, Response, Theme, Ui, text_size};
use alloc::string::String;
use librecalc_shared::shared;
use n0120_hardware::keyboard::{InputMode, Key};

pub(crate) struct MathInput {
    pub field: usize,
    pub layer: usize,
    pub value: String,
    pub editor: crate::editor::Editor,
    pub dirty: bool,
}

#[derive(Default)]
pub struct Tabs {
    pub selected: usize,
    pub active: bool,
}

pub struct Change<T>(pub Option<T>);

impl<T> Change<T> {
    pub fn on_change(self, change: impl FnOnce(T)) {
        self.0.map(change);
    }
}

impl Response {
    pub fn on_click(self, click: impl FnOnce()) {
        if self.clicked {
            click();
        }
    }
}

impl Ui {
    #[shared("librecalc_ui_status_bar", Ui)]
    pub fn status_bar(&mut self, title: &str) {
        let raw_time = librecalc_abi::get_time().unwrap_or(0);
        let hours = (raw_time >> 16) & 0xFF;
        let minutes = (raw_time >> 8) & 0xFF;
        let clock = alloc::format!("{:02}:{:02}", hours, minutes);
        let status = librecalc_abi::battery().unwrap_or(0);
        let (percent, charging) = (status & 0xFF, status >> 8 & 1 != 0);
        let battery = alloc::format!("{percent}%");
        let Theme {
            secondary, accent, ..
        } = self.theme;
        let lock = Key::AlphaLock.is_pressed(self.held);
        let modifier = match (
            Key::ShiftOn.is_pressed(self.held),
            lock || Key::AlphaOn.is_pressed(self.held),
        ) {
            (false, false) => "",
            (true, false) => "shift",
            (false, true) => "alpha",
            (true, true) => "ALPHA",
        };
        // A title too long for the bar is cut short. Its room is the bar less its padding, what
        // sits on the right (the battery icon, and the lock's), and a 4-pixel gap before each.
        let width = |text: &str| text_size(text, Font::SmallStrong).width;
        let right = [modifier, &clock, "|", &battery].into_iter();
        let right: i16 = right
            .filter(|text| !text.is_empty())
            .map(|text| width(text) + 4)
            .sum();
        let room = 296 - 4 - right - 20 * (1 + i16::from(lock));
        let mut title = String::from(title);
        if width(&title) > room {
            while !title.is_empty() && width(&title) + width("...") > room {
                title.pop();
            }
            title.push_str("...");
        }
        self.row()
            .height(22)
            .padding(12, 3)
            .gap(4)
            .align(Align::Center)
            .show(|ui| {
                ui.text(&title).font(Font::SmallStrong).color(secondary);
                ui.spacer();
                if !modifier.is_empty() {
                    ui.text(modifier).font(Font::SmallStrong).color(accent);
                }
                if lock {
                    ui.icon(Icon::Lock).size(16).color(accent);
                }
                ui.text(&clock).font(Font::SmallStrong).color(secondary);
                ui.text("|").font(Font::SmallStrong).color(secondary);
                ui.text(&battery).font(Font::SmallStrong).color(secondary);
                let (icon, color) = match percent {
                    _ if charging => (Icon::BatteryCharging, accent),
                    0..=20 => (Icon::BatteryLow, crate::color::RED_500),
                    21..=60 => (Icon::BatteryMedium, secondary),
                    _ => (Icon::BatteryFull, secondary),
                };
                ui.icon(icon).size(16).color(color);
            });
    }

    pub fn hints(&mut self, hints: &[(&str, &str)]) {
        let Theme {
            track, secondary, ..
        } = self.theme;
        self.row()
            .padding(12, 5)
            .gap(12)
            .align(Align::Center)
            .show(|ui| {
                for &(key, action) in hints {
                    ui.row()
                        .background(track)
                        .radius(4)
                        .padding(5, 1)
                        .show(|ui| {
                            ui.text(key).font(Font::SmallStrong);
                        });
                    ui.text(action).font(Font::Small).color(secondary);
                }
            });
    }

    pub fn tabs(&mut self, labels: &[&str], tabs: &mut Tabs) -> Change<usize> {
        let count = labels.len();
        if count == 0 {
            return Change(None);
        }
        let selected = tabs.selected;
        let mut next = selected.min(count - 1);
        if tabs.active {
            if self.take(Key::Back) || self.focus == 0 && self.take(Key::Up) {
                tabs.active = false;
                self.set_focus(0);
            }
        } else {
            self.focus = 0;
            if self.take(Key::Back) {
                self.exit(0);
            }
            for (key, step) in [(Key::Right, 1), (Key::Left, count - 1)] {
                if self.take(key) {
                    next = (next + step) % count;
                }
            }
            if self.take(Key::Down) || self.take(Key::OK) || self.take(Key::EXE) {
                tabs.active = true;
                self.set_focus(0);
            }
            self.take(Key::Up);
        }
        tabs.selected = next;
        let Theme {
            accent,
            background,
            surface,
            secondary,
            ..
        } = self.theme;
        let accent = if tabs.active { secondary } else { accent };
        let bar = self.row().padding(12, 4).gap(8).align(Align::Center);
        let bar = if tabs.active { bar } else { bar.focusable() };
        bar.show(|ui| {
            for (index, label) in labels.iter().enumerate() {
                let (bg, fg) = if index == next {
                    (accent, background)
                } else {
                    (surface, secondary)
                };
                ui.row()
                    .background(bg)
                    .radius(8)
                    .padding(10, 4)
                    .align(Align::Center)
                    .show(|ui| {
                        ui.text(label).font(Font::SmallStrong).color(fg);
                    });
            }
        });
        Change((next != selected).then_some(next))
    }

    pub fn card(&mut self, title: &str, color: u16, content: impl FnOnce(&mut Ui)) {
        let surface = self.theme.surface;
        self.column()
            .focusable()
            .background(surface)
            .radius(10)
            .padding(10, 8)
            .gap(4)
            .show(|ui| {
                ui.text(title).font(Font::SmallStrong).color(color);
                content(ui);
            });
    }

    #[shared("librecalc_ui_button", Ui)]
    pub fn button(&mut self, label: &str) -> Response {
        self.item(|ui| {
            ui.spacer();
            ui.text(label).font(Font::BodyStrong);
            ui.spacer();
        })
    }

    #[shared("librecalc_ui_list_row", Ui)]
    pub fn list_row(&mut self, icon: Icon, label: &str, value: &str) -> Response {
        let secondary = self.theme.secondary;
        self.item(|ui| {
            ui.icon(icon);
            ui.text(label);
            ui.spacer();
            ui.text(value).color(secondary);
            ui.icon(Icon::ChevronRight).size(16).color(secondary);
        })
    }

    /// A list row like `list_row`, with a colour dot instead of an icon.
    pub fn color_row(&mut self, label: &str, color: u16, value: &str) -> Response {
        let secondary = self.theme.secondary;
        self.item(|ui| {
            ui.row()
                .width(20)
                .height(20)
                .align(Align::Center)
                .show(|ui| {
                    ui.column().width(16).height(16).radius(8).background(color);
                });
            ui.text(label);
            ui.spacer();
            ui.text(value).color(secondary);
            ui.icon(Icon::ChevronRight).size(16).color(secondary);
        })
    }

    pub fn toggle(&mut self, label: &str, on: bool) -> Change<bool> {
        let Theme { track, accent, .. } = self.theme;
        let left = self.animate(if on { 100 } else { 0 }, 150);
        let color = if left >= 50 { accent } else { track };
        let response = self.item(|ui| {
            ui.text(label);
            ui.spacer();
            ui.row()
                .width(34)
                .height(20)
                .padding(2, 2)
                .radius(10)
                .background(color)
                .show(|ui| {
                    ui.column().grow(left);
                    ui.column()
                        .width(16)
                        .height(16)
                        .radius(8)
                        .background(crate::color::WHITE);
                    ui.column().grow(100 - left);
                });
        });
        Change(response.clicked.then_some(!on))
    }

    pub fn slider(&mut self, label: &str, value: i16, max: i16) -> Change<i16> {
        let Theme { track, accent, .. } = self.theme;
        let response = self.item(|ui| {
            ui.text(label);
            ui.spacer();
            let shown = ui.animate(value * 100 / max.max(1), 130);
            ui.row().width(120).height(20).align(Align::Center).show(|ui| {
                ui.column()
                    .height(4)
                    .radius(2)
                    .background(accent)
                    .grow(shown);
                ui.column()
                    .width(12)
                    .height(12)
                    .radius(6)
                    .background(accent);
                ui.column()
                    .height(4)
                    .radius(2)
                    .background(track)
                    .grow(100 - shown);
            });
        });
        let step = i16::from(response.focused && self.take(Key::Right))
            - i16::from(response.focused && self.take(Key::Left));
        let next = (value + step).clamp(0, max);
        Change((next != value).then_some(next))
    }

    pub fn divider(&mut self) {
        let track = self.theme.track;
        self.column().height(1).background(track);
    }

    pub fn text_field(&mut self, placeholder: &str, value: &str) -> Change<String> {
        let Theme {
            secondary, accent, ..
        } = self.theme;
        let focused = self.focusables == self.focus;
        let response = self.item(|ui| {
            ui.row().gap(1).align(Align::Center).show(|ui| {
                if !value.is_empty() {
                    ui.text(value);
                }
                if focused {
                    ui.column().width(1).height(16).background(accent);
                }
                if value.is_empty() {
                    ui.text(placeholder).color(secondary);
                }
            });
        });
        let mut next = String::from(value);
        if response.focused && self.take_copy() {
            crate::shared::copy(value);
        }
        if let Some(pasted) = response.focused.then(|| self.take_paste()).flatten() {
            next.push_str(&pasted);
            return Change(Some(next));
        }
        match response
            .focused
            .then(|| self.typed(InputMode::Text))
            .flatten()
        {
            Some(typed) => next.push_str(typed),
            None if response.focused && self.take(Key::Backspace) => _ = next.pop(),
            None => return Change(None),
        }
        Change(Some(next))
    }

    /// Calculation's structured editor, with cursor state retained for the focused field.
    #[shared("librecalc_ui_math_field", Ui)]
    pub fn math_field(&mut self, label: &str, placeholder: &str, value: &str) -> Change<String> {
        let field = self.focusables;
        if field != self.focus {
            self.math_editor(label, placeholder, &crate::editor::Editor::from(value));
            return Change(None);
        }
        let mut input = self
            .math_input
            .take()
            .filter(|input| {
                input.field == field && input.layer == self.layer && input.value == value
            })
            .unwrap_or_else(|| MathInput {
                field,
                layer: self.layer,
                value: value.into(),
                editor: crate::editor::Editor::from(value),
                dirty: false,
            });
        let before = input.editor.text();
        input.editor.keys(self);
        while let Some(text) = self.typed(InputMode::Math) {
            input.editor.type_str(text);
        }
        input.dirty |= input.editor.text() != before;
        self.math_editor(label, placeholder, &input.editor);
        let next = input
            .dirty
            .then(|| input.editor.text())
            .filter(|text| text != value);
        if let Some(text) = &next {
            input.value = text.clone();
        }
        input.dirty = false;
        self.math_seen = true;
        self.math_input = Some(input);
        Change(next)
    }

    pub fn dialog(&mut self, title: &str, message: &str, buttons: &[&str]) -> Change<usize> {
        let (secondary, mut picked) = (self.theme.secondary, None);
        let back = self.panel(Align::Center, |ui| {
            ui.text(title).font(Font::TitleStrong);
            ui.text(message).color(secondary);
            ui.grid(buttons.len() as i16).gap(8).show(|ui| {
                for (index, button) in buttons.iter().enumerate() {
                    ui.button(button).on_click(|| picked = Some(index));
                }
            });
        });
        Change(picked.or(back.then_some(0)))
    }

    pub fn menu(&mut self, title: &str, items: &[&str]) -> Change<Option<usize>> {
        let (secondary, mut picked) = (self.theme.secondary, None);
        const SHOWN: usize = 5;
        const GAP: i16 = 8;
        let item_height = text_size("A", Font::Body).height + 16;
        let shown = items.len().min(SHOWN) as i16;
        let back = self.panel(Align::End, |ui| {
            ui.text(title).font(Font::SmallStrong).color(secondary);
            let list = ui
                .column()
                .scroll()
                .gap(GAP)
                .height(shown * item_height + (shown - 1).max(0) * GAP);
            list.show(|ui| {
                for (index, item) in items.iter().enumerate() {
                    ui.item(|ui| _ = ui.text(item))
                        .on_click(|| picked = Some(Some(index)));
                }
            });
        });
        Change(picked.or(back.then_some(None)))
    }
    fn panel(&mut self, place: Align, content: impl FnOnce(&mut Ui)) -> bool {
        let Theme { surface, track, .. } = self.theme;
        let mut back = false;
        let panel = self
            .overlay(place)
            .width(260)
            .background(surface)
            .radius(16);
        panel.padding(14, 12).gap(8).show(|ui| {
            ui.theme.surface = track;
            content(ui);
            back = ui.take(Key::Back);
        });
        self.theme.surface = surface;
        back
    }

    pub(crate) fn item(&mut self, content: impl FnOnce(&mut Ui)) -> Response {
        let surface = self.theme.surface;
        let row = self.row().focusable().background(surface).radius(10);
        row.padding(10, 8)
            .gap(10)
            .align(Align::Center)
            .show(content)
    }
}
