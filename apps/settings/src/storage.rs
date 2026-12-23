// SPDX-License-Identifier: GPL-3.0-only

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::cmp::Reverse;
use graphite_ui::{Font, Icon, Ui, text_size};
use librecalc_abi::ExternalAppHeader;
use librecalc_i18n::Lang;
use n0120_hardware::{NWA_SECTOR, SLOT_B_START, keyboard::Key};

use crate::{Page, info};

const SETTINGS: &[u8] = b"settings";
const EXTERNAL: &[u8] = b"nwa";
const PYTHON: &[u8] = b"python";

/// What a file's page shows at once, in `Font::CodeSmall`.
const COLUMNS: usize = 42;
const ROWS: usize = 10;
/// The files listed at once: all 256 would take more memory than an app has.
const FILES: usize = 5;
const HEX_BYTES: usize = 8;

enum Prompt {
    Reset,
    DeleteApps,
    DeleteFile,
    InUse(&'static str),
}

#[derive(Default)]
pub struct Storage {
    /// The file picked in the list, and the first one listed.
    row: usize,
    top: usize,
    /// The key `Page::StorageFile` shows, and its first line shown.
    file: Vec<u8>,
    line: usize,
    prompt: Option<Prompt>,
}

/// What a key belongs to: an app's data is under `<app>/`, an external app's files under `nwa/`
/// and `nwx/`.
fn group_of(key: &[u8]) -> &[u8] {
    match key.split(|&byte| byte == b'/').next() {
        Some(b"nwx") => EXTERNAL,
        group => group.unwrap_or(key),
    }
}

fn records() -> impl Iterator<Item = (&'static [u8], &'static [u8])> {
    (0..)
        .map_while(|index| librecalc_abi::store_keys(b"", index).ok())
        .filter_map(|key| Some((key, librecalc_abi::store_get(key).ok()?)))
}

fn is_app_data(group: &[u8]) -> bool {
    !matches!(group, SETTINGS | EXTERNAL)
}

fn delete_all(matches: impl Fn(&[u8]) -> bool) {
    let mut index = 0;
    while let Ok(key) = librecalc_abi::store_keys(b"", index) {
        if !matches(group_of(key)) {
            index += 1;
        } else if librecalc_abi::store_del(&key.to_vec()).is_err() {
            break;
        }
    }
}

/// An open built-in app whose group `matches`: it would store its data again.
fn open_app(matches: impl Fn(&[u8]) -> bool) -> Option<&'static str> {
    let mut headers = [0; 32];
    let count = librecalc_abi::apps(&mut headers).unwrap_or(0) as usize;
    headers.iter().take(count).find_map(|&address| {
        let name = librecalc_abi::app::app_name(address);
        let group = name.strip_prefix("apps.")?;
        let data = !matches!(group, "home" | "settings") && matches(group.as_bytes());
        (data && librecalc_abi::app_in_use(address) == Ok(1)).then_some(name)
    })
}

/// `rows` lines of `value` from `first` on, and how many there are: its text, or a hex dump when
/// it isn't text.
fn lines(value: &[u8], first: usize, rows: usize) -> (Vec<String>, usize) {
    let text = core::str::from_utf8(value).ok().filter(|text| {
        !text.contains(|c: char| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
    });
    let Some(text) = text else {
        let shown = value.chunks(HEX_BYTES).enumerate().skip(first).take(rows);
        let shown = shown.map(|(row, bytes)| {
            let mut line = format!("{:04x} ", row * HEX_BYTES);
            for index in 0..HEX_BYTES {
                line += &bytes
                    .get(index)
                    .map_or("   ".into(), |byte| format!(" {byte:02x}"));
            }
            line += "  ";
            line.extend(bytes.iter().map(|&byte| match byte {
                b' '..=b'~' => char::from(byte),
                _ => '.',
            }));
            line
        });
        return (shown.collect(), value.len().div_ceil(HEX_BYTES));
    };
    let (mut shown, mut count) = (Vec::new(), 0);
    let mut push = |line: &mut String| {
        if (first..first + rows).contains(&count) {
            shown.push(core::mem::take(line));
        }
        line.clear();
        count += 1;
    };
    for source in text.lines() {
        let (mut line, mut width) = (String::new(), 0);
        for c in source.chars() {
            let (c, repeat) = if c == '\t' { (' ', 4) } else { (c, 1) };
            for _ in 0..repeat {
                if width == COLUMNS {
                    push(&mut line);
                    width = 0;
                }
                line.push(c);
                width += 1;
            }
        }
        push(&mut line);
    }
    (shown, count)
}

fn fit(key: &[u8], font: Font, width: i16) -> String {
    let mut name = String::from_utf8_lossy(key).into_owned();
    if text_size(&name, font).width > width {
        while text_size(&format!("{name}..."), font).width > width && name.pop().is_some() {}
        name += "...";
    }
    name
}

fn external_apps(slot: u32) -> Vec<&'static ExternalAppHeader> {
    let mut headers = [0; 64];
    let count = librecalc_abi::external_apps(&mut headers).unwrap_or(0) as usize;
    let mut apps: Vec<_> = headers
        .iter()
        .take(count)
        .filter(|&&address| (address >= SLOT_B_START) == (slot == 1))
        .map(|&address| unsafe { &*(address as *const ExternalAppHeader) })
        .collect();
    apps.sort_by_key(|app| Reverse(app.size));
    apps
}

fn slot_usage(slot: u32) -> (u32, u32) {
    let raw = librecalc_abi::external_app_usage(slot).unwrap_or(0);
    ((raw >> 32) as u32, raw as u32)
}

pub fn slot_name(s: Lang, slot: u32) -> &'static str {
    s.t(["settings.slot_a", "settings.slot_b"][slot as usize])
}

fn byte_size(size: u32) -> String {
    const KIB: u64 = 1024;
    const MIB: u64 = 1024 * 1024;
    let size = u64::from(size);
    if size < KIB {
        format!("{size} B")
    } else {
        let (unit, step) = if size < MIB {
            ("KiB", KIB)
        } else {
            ("MiB", MIB)
        };
        let tenths = (size * 10 + step / 2) / step;
        if tenths % 10 == 0 {
            format!("{} {unit}", tenths / 10)
        } else {
            format!("{}.{} {unit}", tenths / 10, tenths % 10)
        }
    }
}

impl Storage {
    pub fn title(&self) -> String {
        fit(&self.file, Font::SmallStrong, 170)
    }

    pub fn files_title(&self, s: Lang) -> String {
        let count = records().count();
        let row = (self.row + 1).min(count);
        format!("{}  {row} / {count}", s.t("settings.storage_files"))
    }

    /// Shows the open dialog, if any, in place of the page.
    pub fn dialog(&mut self, ui: &mut Ui, s: Lang, page: &mut Page) -> bool {
        let Some(prompt) = &self.prompt else {
            return false;
        };
        ui.status_bar(s.t("settings.storage"));
        let (cancel, delete) = (s.t("settings.cancel"), s.t("settings.delete"));
        let picked = match prompt {
            Prompt::Reset => ui.dialog(
                s.t("settings.reset_title"),
                s.t("settings.reset_message"),
                &[cancel, s.t("settings.reset")],
            ),
            Prompt::DeleteApps => ui.dialog(
                s.t("settings.delete_apps_title"),
                s.t("settings.delete_apps_message"),
                &[cancel, delete],
            ),
            Prompt::DeleteFile => {
                let name = fit(&self.file, Font::TitleStrong, 150);
                let title = s.t("settings.delete_title").replace("{name}", &name);
                let message = s.t("settings.delete_message");
                ui.dialog(&title, message, &[cancel, delete])
            }
            Prompt::InUse(app) => {
                let title = s.t("settings.in_use_title").replace("{app}", s.t(app));
                ui.dialog(&title, s.t("settings.in_use_message"), &["OK"])
            }
        };
        let Some(choice) = picked.0 else {
            return true;
        };
        if choice == 1 {
            match prompt {
                Prompt::Reset => delete_all(|group| group == SETTINGS),
                Prompt::DeleteApps => delete_all(is_app_data),
                Prompt::DeleteFile => {
                    let _ = librecalc_abi::store_del(&self.file);
                    *page = Page::StorageFiles;
                }
                Prompt::InUse(_) => {}
            }
        }
        self.prompt = None;
        true
    }

    pub fn main(&mut self, ui: &mut Ui, s: Lang, page: &mut Page) {
        let raw = librecalc_abi::store_stats().unwrap_or(0);
        let (used, capacity) = ((raw >> 32) as u32, raw as u32);
        let (mut settings, mut apps, mut external, mut scripts, mut count) = (0, 0, 0, 0, 0);
        for (key, value) in records() {
            let size = (8 + key.len() + value.len()) as u32;
            match group_of(key) {
                SETTINGS => settings += size,
                EXTERNAL => external += size,
                group => {
                    apps += size;
                    if group == PYTHON {
                        scripts += value.len() as u32;
                    }
                }
            }
            count += 1;
        }
        let of = |used, total| format!("{} / {}", byte_size(used), byte_size(total));
        info(ui, s.t("settings.storage_internal"), &of(used, capacity));
        info(ui, s.t("settings.storage_apps"), &byte_size(apps));
        info(
            ui,
            s.t("settings.storage_scripts"),
            &of(scripts, librecalc_abi::PYTHON_QUOTA as u32),
        );
        info(ui, s.t("settings.storage_external"), &byte_size(external));
        info(ui, s.t("settings.storage_settings"), &byte_size(settings));

        let files = format!("{count} / {}", librecalc_abi::STORE_KEYS);
        if ui
            .list_row(Icon::CircleDashed, s.t("settings.storage_files"), &files)
            .clicked
        {
            (self.row, self.top) = (0, 0);
            *page = Page::StorageFiles;
        }
        for slot in [0, 1] {
            let value = if slot == 1 && !slot_b_firmware().is_empty() {
                s.t("settings.storage_firmware_short").into()
            } else {
                s.t("settings.storage_slot_free")
                    .replace("{free}", &byte_size(slot_usage(slot).0))
            };
            if ui
                .list_row(Icon::CircleDashed, slot_name(s, slot), &value)
                .clicked
            {
                *page = Page::StorageSlot(slot);
            }
        }

        if ui.button(s.t("settings.delete_apps")).clicked {
            self.prompt = Some(open_app(|_| true).map_or(Prompt::DeleteApps, Prompt::InUse));
        }
        if ui.button(s.t("settings.reset_settings")).clicked {
            self.prompt = Some(Prompt::Reset);
        }
        if ui.button(s.t("settings.back")).clicked {
            *page = Page::Main;
        }
    }

    pub fn files(&mut self, ui: &mut Ui, page: &mut Page) {
        let mut files: Vec<_> = records().collect();
        files.sort_unstable_by_key(|&(key, _)| key);
        if ui.take(Key::Up) {
            self.row = self.row.saturating_sub(1);
        }
        if ui.take(Key::Down) {
            self.row += 1;
        }
        self.row = self.row.min(files.len().saturating_sub(1));
        self.top = self
            .top
            .min(files.len().saturating_sub(FILES))
            .clamp((self.row + 1).saturating_sub(FILES), self.row);
        ui.focus = self.row - self.top;
        for (key, value) in files.into_iter().skip(self.top).take(FILES) {
            let size = byte_size(value.len() as u32);
            let name = fit(key, Font::Body, 200 - text_size(&size, Font::Body).width);
            if ui.list_row(Icon::CircleDashed, &name, &size).clicked {
                (self.file, self.line) = (key.into(), 0);
                *page = Page::StorageFile;
            }
        }
    }

    pub fn file(&mut self, ui: &mut Ui, s: Lang) {
        let value = librecalc_abi::store_get(&self.file).unwrap_or(&[]);
        let secondary = ui.theme.secondary;
        // The status bar has no room for a long name.
        let long = self.title().as_bytes() != self.file;
        let rows = if long { ROWS - 2 } else { ROWS };
        let (up, down) = (ui.take(Key::Up), ui.take(Key::Down));
        let (mut shown, count) = lines(value, self.line, rows);
        let line = if up {
            self.line.saturating_sub(1)
        } else if down && self.line + rows < count {
            self.line + 1
        } else {
            self.line
        };
        if line != self.line {
            self.line = line;
            shown = lines(value, line, rows).0;
        }
        if long {
            let name: Vec<char> = String::from_utf8_lossy(&self.file).chars().collect();
            ui.column().show(|ui| {
                for part in name.chunks(COLUMNS) {
                    ui.text(&part.iter().collect::<String>())
                        .font(Font::CodeSmall)
                        .color(secondary);
                }
            });
        }
        ui.column().show(|ui| {
            for line in &shown {
                ui.text(line).font(Font::CodeSmall);
            }
        });
        ui.spacer();
        let group = group_of(&self.file);
        let mut hints = Vec::new();
        if count > rows {
            hints.push(("^ v", s.t("settings.scroll")));
        }
        if is_app_data(group) {
            hints.push(("Backspace", s.t("settings.delete")));
            if ui.take(Key::Backspace) {
                let open = open_app(|app| app == group);
                self.prompt = Some(open.map_or(Prompt::DeleteFile, Prompt::InUse));
            }
        }
        if !hints.is_empty() {
            ui.hints(&hints);
        }
    }
}

fn slot_b_firmware() -> String {
    let mut buffer = [0; 24];
    librecalc_abi::slot_b_firmware(&mut buffer)
        .unwrap_or("")
        .into()
}

pub fn slot(ui: &mut Ui, s: Lang, slot: u32, page: &mut Page) {
    let secondary = ui.theme.secondary;
    let firmware = if slot == 1 {
        slot_b_firmware()
    } else {
        String::new()
    };
    if firmware.is_empty() {
        let (free, total) = slot_usage(slot);
        let free = s
            .t("settings.storage_free")
            .replace("{free}", &byte_size(free))
            .replace("{total}", &byte_size(total));
        info(ui, s.t("settings.storage"), &free);
        let largest = librecalc_abi::external_app_space(slot).unwrap_or(0);
        info(ui, s.t("settings.storage_largest"), &byte_size(largest));
    } else {
        let text = s
            .t("settings.storage_firmware")
            .replace("{firmware}", &firmware);
        info(ui, &text, "");
    }

    let apps = external_apps(slot);
    for app in &apps {
        let size = app.size.next_multiple_of(NWA_SECTOR);
        info(ui, app.name(), &byte_size(size));
    }
    if !apps.is_empty() {
        ui.text(s.t("settings.storage_delete_hint"))
            .font(Font::Small)
            .color(secondary);
    }
    if ui.button(s.t("settings.back")).clicked {
        *page = Page::Storage;
    }
}
