// SPDX-License-Identifier: GPL-3.0-only
#![no_std]

mod storage;

use librecalc_i18n::Lang;
use n0120_hardware::keyboard::Key;

extern crate alloc;

mod clock;

use alloc::format;
use alloc::string::ToString;
use graphite_ui::{Align, Font, Icon, Ui};
use librecalc_abi::setting;

librecalc_abi::app!(
    "apps.settings",
    main,
    graphite_ui::app_icon(Icon::Settings, 0)
);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Main,
    Math,
    Display,
    System,
    Clock,
    Precision,
    Time,
    About,
    Contributors,
    Storage,
    StorageFiles,
    StorageFile,
    StorageSlot(u32),
}

fn get_precision() -> u32 {
    let raw = setting(setting::PRECISION).unwrap_or(10);
    if (1..=14).contains(&raw) { raw } else { 10 }
}

fn choice(ui: &mut Ui, key: &[u8], title: &str, options: &[&str]) {
    let index = setting(key).unwrap_or(0) as usize % options.len();
    if ui
        .list_row(Icon::CircleDashed, title, options[index])
        .clicked
    {
        set(key, ((index + 1) % options.len()) as u32);
    }
}

const AUTO_OFF: [u32; 6] = [1, 2, 0, 10, 30, u32::MAX];

fn auto_off(ui: &mut Ui, title: &str, never: &str) {
    let value = setting(setting::AUTO_OFF).unwrap_or(0);
    let index = AUTO_OFF
        .iter()
        .position(|&choice| choice == value)
        .unwrap_or(2);
    let shown = match AUTO_OFF[index] {
        u32::MAX => never.into(),
        0 => format!("5 min"),
        minutes => format!("{minutes} min"),
    };
    if ui.list_row(Icon::CircleDashed, title, &shown).clicked {
        let next = AUTO_OFF[(index + 1) % AUTO_OFF.len()];
        set(setting::AUTO_OFF, next);
    }
}

fn info(ui: &mut Ui, label: &str, value: &str) {
    let (surface, accent) = (ui.theme.surface, ui.theme.accent);
    ui.row()
        .focusable()
        .height(29)
        .background(surface)
        .radius(8)
        .padding(10, 6)
        .align(Align::Center)
        .show(|ui| {
            ui.text(label).font(Font::BodyStrong).grow(1);
            ui.text(value).font(Font::Body).color(accent);
        });
}

fn set(key: &[u8], value: u32) {
    graphite_ui::shared::saved(librecalc_abi::set_setting(key, value));
}

struct Contributor {
    github: &'static str,
    role: &'static str,
    avatar: &'static [u8],
}

const CONTRIBUTORS: &[Contributor] = &[
    Contributor {
        github: "@andr3i1010",
        role: "Lead Dev",
        avatar: include_bytes!("img/andr3i1010.p5"),
    },
    Contributor {
        github: "@Bjarnos",
        role: "Lead Dev",
        avatar: include_bytes!("img/bjarnos.p5"),
    },
    Contributor {
        github: "@404BugX",
        role: "Dev",
        avatar: include_bytes!("img/404bugx.p5"),
    },
    Contributor {
        github: "@InformatiquePro",
        role: "Dev",
        avatar: include_bytes!("img/ipro.p5"),
    },
];

/// How deep a page is, to slide forwards when going deeper and backwards when coming back.
fn depth(page: Page) -> u8 {
    match page {
        Page::Main => 0,
        Page::Math | Page::Display | Page::System | Page::Clock | Page::About | Page::Storage => 1,
        Page::Precision
        | Page::Time
        | Page::Contributors
        | Page::StorageFiles
        | Page::StorageSlot(_) => 2,
        Page::StorageFile => 3,
    }
}

fn main() -> u32 {
    let mut page = Page::Main;
    let mut precision_input = get_precision().to_string();
    let mut precision_error = false;
    let mut storage = storage::Storage::default();
    let mut clock = clock::Clock::default();
    let mut shown = page;

    graphite_ui::run(|ui| {
        let s = Lang::current();

        if storage.dialog(ui, s, &mut page) {
            return;
        }

        if page == Page::Main && ui.take(Key::Back) {
            let _ = librecalc_abi::exit(0);
        }

        if page != Page::Main && ui.take(Key::Back) {
            page = match page {
                Page::Contributors => Page::About,
                Page::Precision => Page::Math,
                Page::Time => Page::System,
                Page::StorageFiles | Page::StorageSlot(_) => Page::Storage,
                Page::StorageFile => Page::StorageFiles,
                _ => Page::Main,
            };
            precision_error = false;
        }

        let title = match page {
            Page::Main => s.t("settings.title"),
            Page::Math => s.t("settings.math"),
            Page::Display => s.t("settings.display"),
            Page::System => s.t("settings.system"),
            Page::Clock => s.t("clock.title"),
            Page::Precision => s.t("settings.precision_title"),
            Page::Time => s.t("settings.set_time"),
            Page::About => s.t("settings.about"),
            Page::Contributors => s.t("settings.contributors"),
            Page::Storage => s.t("settings.storage"),
            Page::StorageFiles => &storage.files_title(s),
            Page::StorageFile => &storage.title(),
            Page::StorageSlot(slot) => storage::slot_name(s, slot),
        };
        ui.status_bar(title);

        if page == Page::Clock {
            clock.show(ui, s);
            return;
        }

        let surface = ui.theme.surface;
        let secondary = ui.theme.secondary;
        let accent = ui.theme.accent;
        let danger = 0xF800u16;

        ui.column()
            .scroll()
            .grow(1)
            .padding(10, 6)
            .gap(6)
            .show(|ui| match page {
                Page::Main => {
                    if ui
                        .list_row(Icon::CircleDashed, s.t("settings.math"), "5")
                        .clicked
                    {
                        page = Page::Math;
                    }

                    if ui
                        .list_row(Icon::CircleDashed, s.t("settings.display"), "4")
                        .clicked
                    {
                        page = Page::Display;
                    }

                    if ui
                        .list_row(Icon::CircleDashed, s.t("settings.system"), "4")
                        .clicked
                    {
                        page = Page::System;
                    }

                    if ui
                        .list_row(Icon::CircleDashed, s.t("settings.storage"), "")
                        .clicked
                    {
                        page = Page::Storage;
                    }

                    if ui
                        .list_row(Icon::CircleDashed, s.t("clock.title"), "2")
                        .clicked
                    {
                        clock.open();
                        page = Page::Clock;
                    }

                    if ui
                        .list_row(Icon::CircleDashed, s.t("settings.about"), "LibreCalc")
                        .clicked
                    {
                        page = Page::About;
                    }

                    if ui.button(s.t("settings.power_off")).clicked {
                        let _ = librecalc_abi::power_off();
                    }
                }

                Page::Storage => storage.main(ui, s, &mut page),
                Page::StorageFiles => storage.files(ui, &mut page),
                Page::StorageFile => storage.file(ui, s),
                Page::StorageSlot(slot) => storage::slot(ui, s, slot, &mut page),

                Page::Math => {
                    choice(
                        ui,
                        setting::ANGLE_UNIT,
                        s.t("settings.angle_unit"),
                        &[
                            s.t("settings.radians"),
                            s.t("settings.degrees"),
                            s.t("settings.gradians"),
                        ],
                    );

                    choice(
                        ui,
                        setting::DISPLAY_MODE,
                        s.t("settings.result_format"),
                        &[
                            s.t("settings.decimal"),
                            s.t("settings.scientific"),
                            s.t("settings.engineering"),
                        ],
                    );

                    let prec_val = get_precision().to_string();
                    if ui
                        .list_row(Icon::CircleDashed, s.t("settings.precision"), &prec_val)
                        .clicked
                    {
                        precision_input = prec_val;
                        precision_error = false;
                        page = Page::Precision;
                    }

                    choice(
                        ui,
                        setting::INPUT_FORMAT,
                        s.t("settings.input_format"),
                        &[s.t("settings.natural"), s.t("settings.linear")],
                    );

                    choice(
                        ui,
                        setting::COMPLEX_FORMAT,
                        s.t("settings.complex_format"),
                        &[
                            s.t("settings.real"),
                            s.t("settings.cartesian"),
                            s.t("settings.polar"),
                        ],
                    );

                    if ui.button(s.t("settings.back")).clicked {
                        page = Page::Main;
                    }
                }

                Page::Display => {
                    let light = librecalc_abi::setting(setting::THEME) == Ok(1);
                    ui.toggle(s.t("settings.light_theme"), light)
                        .on_change(|light| {
                            set(setting::THEME, light.into());
                        });

                    let accents = s.list("settings.accents");
                    let accent_index =
                        setting(setting::ACCENT).unwrap_or(0) as usize % accents.len();
                    if ui
                        .color_row(
                            s.t("settings.accent"),
                            graphite_ui::ACCENTS[accent_index].base,
                            accents[accent_index],
                        )
                        .clicked
                    {
                        set(setting::ACCENT, ((accent_index + 1) % accents.len()) as u32);
                    }

                    let raw = setting(setting::BRIGHTNESS).unwrap_or(8);
                    let bright = if raw == 0 { 8 } else { raw.min(15) as i16 };
                    ui.slider(s.t("settings.brightness"), bright, 15)
                        .on_change(|new_val| {
                            let clamped = new_val.clamp(1, 15) as u32;
                            set(setting::BRIGHTNESS, clamped);
                        });

                    choice(
                        ui,
                        setting::PYTHON_FONT,
                        s.t("settings.python_font"),
                        &[s.t("settings.large"), s.t("settings.small")],
                    );

                    if ui.button(s.t("settings.back")).clicked {
                        page = Page::Main;
                    }
                }

                Page::System => {
                    if ui
                        .list_row(
                            Icon::CircleDashed,
                            s.t("settings.language"),
                            s.native_name(),
                        )
                        .clicked
                    {
                        let next = (s as u32 + 1) % Lang::ALL.len() as u32;
                        set(setting::LANGUAGE, next);
                    }

                    let raw_time = librecalc_abi::get_time().unwrap_or(0);
                    let cur_h = (raw_time >> 16) & 0xFF;
                    let cur_m = (raw_time >> 8) & 0xFF;
                    let time_str = format!("{:02}:{:02}", cur_h, cur_m);
                    if ui
                        .list_row(Icon::CircleDashed, s.t("settings.time"), &time_str)
                        .clicked
                    {
                        page = Page::Time;
                    }

                    auto_off(ui, s.t("settings.auto_off"), s.t("settings.never"));

                    let charging_led =
                        librecalc_abi::setting(setting::CHARGING_LED) != Ok(0);
                    ui.toggle(s.t("settings.charging_led"), charging_led)
                        .on_change(|on| {
                            let _ = librecalc_abi::set_setting(
                                setting::CHARGING_LED,
                                u32::from(on),
                            );
                        });

                    if ui.button(s.t("settings.back")).clicked {
                        page = Page::Main;
                    }
                }

                Page::Precision => {
                    ui.text(s.t("settings.precision_prompt")).font(Font::Body);

                    ui.text_field("1..14", &precision_input)
                        .on_change(|new_text| {
                            precision_input = new_text;
                            precision_error = false;
                        });

                    if precision_error {
                        ui.text(s.t("settings.precision_invalid"))
                            .font(Font::Small)
                            .color(danger);
                    }

                    if ui.button(s.t("settings.confirm")).clicked {
                        match precision_input
                            .trim()
                            .parse::<i32>()
                            .ok()
                            .filter(|value| (1..=14).contains(value))
                        {
                            Some(valid) => {
                                set(setting::PRECISION, valid as u32);
                                page = Page::Math;
                            }
                            None => {
                                precision_error = true;
                            }
                        }
                    }

                    if ui.button(s.t("settings.cancel")).clicked {
                        precision_error = false;
                        page = Page::Math;
                    }
                }

                Page::Time => {
                    let raw_time = librecalc_abi::get_time().unwrap_or(0);
                    let h = (raw_time >> 16) & 0xFF;
                    let m = (raw_time >> 8) & 0xFF;
                    let sec = raw_time & 0xFF;
                    let full_time = format!("{:02}:{:02}:{:02}", h, m, sec);

                    ui.row()
                        .background(surface)
                        .radius(10)
                        .padding(12, 8)
                        .align(Align::Center)
                        .show(|ui| {
                            ui.text(s.t("settings.current_time"))
                                .font(Font::BodyStrong)
                                .grow(1);
                            ui.text(&full_time).font(Font::BodyStrong).color(accent);
                        });

                    for buttons in [
                        [("- 1 h", (h + 23) % 24, m), ("+ 1 h", (h + 1) % 24, m)],
                        [
                            ("- 10 min", h, (m + 50) % 60),
                            ("+ 10 min", h, (m + 10) % 60),
                        ],
                        [("- 1 min", h, (m + 59) % 60), ("+ 1 min", h, (m + 1) % 60)],
                    ] {
                        ui.row().gap(6).show(|ui| {
                            for (label, hours, minutes) in buttons {
                                ui.column().grow(1).show(|ui| {
                                    if ui.button(label).clicked {
                                        graphite_ui::shared::saved(librecalc_abi::set_time(
                                            hours, minutes, 0,
                                        ));
                                    }
                                });
                            }
                        });
                    }

                    if ui.button(s.t("settings.back")).clicked {
                        page = Page::System;
                    }
                }

                Page::About => {
                    if ui
                        .list_row(
                            Icon::CircleDashed,
                            s.t("settings.contributors"),
                            &format!("{}", CONTRIBUTORS.len()),
                        )
                        .clicked
                    {
                        page = Page::Contributors;
                    }

                    let mut os_buf = [0u8; 32];
                    let mut abi_buf = [0u8; 32];
                    let os_ver = librecalc_abi::os_version(&mut os_buf).unwrap_or("0.1.0");
                    let abi_ver = librecalc_abi::abi_version(&mut abi_buf).unwrap_or("1.0.0");

                    let bat_raw = librecalc_abi::battery().unwrap_or(0);
                    let bat_pct = bat_raw & 0xFF;
                    let charging = (bat_raw >> 8) != 0;
                    let bat_str = if charging {
                        format!("{bat_pct}% +")
                    } else {
                        format!("{bat_pct}%")
                    };

                    let uptime_s = librecalc_abi::uptime().unwrap_or(0) / 1_000_000;
                    let uptime_str = format!("{}m {}s", uptime_s / 60, uptime_s % 60);

                    let rows = [
                        ("LibreCalc OS", os_ver),
                        ("ABI", abi_ver),
                        (s.t("settings.hardware"), "NumWorks N0120"),
                        (s.t("settings.battery"), &bat_str),
                        (s.t("settings.uptime"), &uptime_str),
                    ];

                    for (k, v) in rows {
                        info(ui, k, v);
                    }

                    if ui.button(s.t("settings.back")).clicked {
                        page = Page::Main;
                    }
                }

                Page::Clock => {}

                Page::Contributors => {
                    for contrib in CONTRIBUTORS {
                        ui.row()
                            .background(surface)
                            .radius(10)
                            .padding(10, 8)
                            .gap(10)
                            .align(Align::Center)
                            .focusable()
                            .show(|ui| {
                                ui.image(contrib.avatar, 32, 32).radius(16);
                                ui.column().grow(1).gap(2).show(|ui| {
                                    ui.text(contrib.github).font(Font::BodyStrong).color(accent);
                                    ui.text(contrib.role).font(Font::Small).color(secondary);
                                });
                            });
                    }

                    if ui.button(s.t("settings.back")).clicked {
                        page = Page::About;
                    }
                }
            });
        // Each page opens at its first item, sliding in from the side it comes from.
        if page != shown {
            ui.transition(depth(page) > depth(shown));
            shown = page;
        }
    })
}
