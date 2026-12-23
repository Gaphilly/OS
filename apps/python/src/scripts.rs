// SPDX-License-Identifier: GPL-3.0-only

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use librecalc_abi::{Error, PYTHON_QUOTA};

const PREFIX: &str = "python/";
const EXTENSION: &str = ".py";
// Store keys are at most 64 bytes, with the prefix and the extension.
pub const MAX_NAME: usize = 40;
// The store's limit for one value.
pub const MAX_SIZE: usize = 32 * 1024;
pub const TEMPLATE: &str = "from math import *\n";

fn read(file: &str) -> Option<&'static [u8]> {
    let source = librecalc_abi::store_get(format!("{PREFIX}{file}").as_bytes()).ok();
    source.filter(|_| file.ends_with(EXTENSION))
}

pub fn size(file: &str) -> Option<usize> {
    read(file).map(<[u8]>::len)
}

pub fn load(file: &str) -> Option<String> {
    String::from_utf8(read(file)?.into()).ok()
}

pub fn save(file: &str, source: &str) -> Result<(), Error> {
    write(file, source, file)
}

pub fn rename(old: &str, new: &str) -> Result<(), Error> {
    write(new, &load(old).unwrap_or_default(), old)?;
    delete(old);
    Ok(())
}

fn write(file: &str, source: &str, replaced: &str) -> Result<(), Error> {
    if source.len() > MAX_SIZE {
        return Err(Error::EMSGSIZE);
    }
    let others: usize = list()
        .iter()
        .filter(|other| *other != replaced)
        .filter_map(|other| size(other))
        .sum();
    if others + source.len() > PYTHON_QUOTA {
        return Err(Error::ENOSPC);
    }
    librecalc_abi::store_set(format!("{PREFIX}{file}").as_bytes(), source.as_bytes())
}

pub fn error_message(error: Error) -> &'static str {
    if error == Error::EMSGSIZE {
        "python.script_too_large"
    } else {
        "python.storage_full"
    }
}

pub fn delete(file: &str) {
    let _ = librecalc_abi::store_del(format!("{PREFIX}{file}").as_bytes());
}

pub fn list() -> Vec<String> {
    let mut files: Vec<String> = (0..)
        .map_while(|index| librecalc_abi::store_keys(PREFIX.as_bytes(), index).ok())
        .filter_map(|key| core::str::from_utf8(&key[PREFIX.len()..]).ok())
        .filter(|file| file.ends_with(EXTENSION))
        .map(String::from)
        .collect();
    files.sort();
    files
}

pub fn file_name(name: &str) -> Option<String> {
    let name = name.strip_suffix(EXTENSION).unwrap_or(name);
    let valid = !name.is_empty()
        && name.len() <= MAX_NAME
        && !name.starts_with(|c: char| c.is_ascii_digit())
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    valid.then(|| alloc::format!("{name}{EXTENSION}"))
}
