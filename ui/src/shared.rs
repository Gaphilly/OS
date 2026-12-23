// SPDX-License-Identifier: GPL-3.0-only
//! A variable is kept as text, in the calculation app's syntax (`3/4`, `√2`, `[1,2]`), under the
//! store key `var/<name>`. COPY is SHIFT + x,n,t and PASTE is SHIFT + toolbox, in every app.

use alloc::{string::String, vec, vec::Vec};
use core::sync::atomic::{AtomicBool, Ordering};
use librecalc_shared::shared;
use n0120_hardware::keyboard::Key;

const PREFIX: &str = "var/";

pub const VARIABLES: [&str; 27] = [
    "Ans", "A", "B", "C", "D", "E", "F", "G", "H", "I", "J", "K", "L", "M", "N", "O", "P", "Q",
    "R", "S", "T", "U", "V", "W", "X", "Y", "Z",
];

static SAVE_FAILED: AtomicBool = AtomicBool::new(false);

/// Stores an app's data. When it can't be stored, `run` tells the user.
#[shared("librecalc_save")]
pub fn save(key: &[u8], value: &[u8]) {
    saved(librecalc_abi::store_set(key, value));
}

/// Has `run` tell the user when `result` is an error, for data stored without `save`.
#[shared("librecalc_saved")]
pub fn saved(result: Result<(), librecalc_abi::Error>) {
    if result.is_err() {
        SAVE_FAILED.store(true, Ordering::Relaxed);
    }
}

#[shared("librecalc_save_failed")]
pub(crate) fn save_failed() -> bool {
    SAVE_FAILED.load(Ordering::Relaxed)
}

fn read(read: impl Fn(&mut [u8]) -> Result<u32, librecalc_abi::Error>) -> Option<String> {
    let mut buffer = vec![0; 256];
    let length = read(&mut buffer).ok()? as usize;
    if length > buffer.len() {
        buffer.resize(length, 0);
        read(&mut buffer).ok()?;
    }
    buffer.truncate(length);
    String::from_utf8(buffer).ok()
}

#[shared("librecalc_var_get")]
pub fn variable(name: &str) -> Option<String> {
    let value = librecalc_abi::store_get(alloc::format!("{PREFIX}{name}").as_bytes()).ok()?;
    String::from_utf8(value.into()).ok()
}

/// Stores `value` in the variable `name`, for every app.
#[shared("librecalc_var_set")]
pub fn set_variable(name: &str, value: &str) {
    save(
        alloc::format!("{PREFIX}{name}").as_bytes(),
        value.as_bytes(),
    );
}

#[shared("librecalc_var_del")]
pub fn delete_variable(name: &str) {
    let _ = librecalc_abi::store_del(alloc::format!("{PREFIX}{name}").as_bytes());
}

#[shared("librecalc_vars")]
pub fn variables() -> Vec<(String, String)> {
    let mut names: Vec<String> = (0..)
        .map_while(|index| librecalc_abi::store_keys(PREFIX.as_bytes(), index).ok())
        .filter_map(|key| {
            core::str::from_utf8(&key[PREFIX.len()..])
                .ok()
                .map(String::from)
        })
        .collect();
    let rank = |name: &str| {
        VARIABLES
            .iter()
            .position(|&known| known == name)
            .unwrap_or(usize::MAX)
    };
    names.sort_by(|a, b| rank(a).cmp(&rank(b)).then(a.cmp(b)));
    names
        .into_iter()
        .filter_map(|name| Some((variable(&name)?, name)).map(|(value, name)| (name, value)))
        .collect()
}

#[shared("librecalc_copy")]
pub fn copy(text: &str) {
    let mut end = text.len().min(librecalc_abi::CLIPBOARD_SIZE);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let _ = librecalc_abi::clipboard_write(&text.as_bytes()[..end]);
}

#[shared("librecalc_paste")]
pub fn paste() -> Option<String> {
    read(librecalc_abi::clipboard_read).filter(|text| !text.is_empty())
}

impl crate::Ui {
    #[shared("librecalc_take_cut", crate::Ui)]
    pub fn take_cut(&mut self) -> bool {
        self.held(Key::ShiftOn) && self.take(Key::XNT)
    }

    #[shared("librecalc_take_copy", crate::Ui)]
    pub fn take_copy(&mut self) -> bool {
        self.held(Key::ShiftOn) && self.take(Key::Var)
    }

    #[shared("librecalc_take_paste", crate::Ui)]
    pub fn take_paste(&mut self) -> Option<String> {
        (self.held(Key::ShiftOn) && self.take(Key::Toolbox))
            .then(paste)
            .flatten()
    }
}
