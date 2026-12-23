// SPDX-License-Identifier: GPL-3.0-only
use core::cell::Cell;
use cortex_m::interrupt::Mutex;
use librecalc_abi::{Error, STORE_KEYS as MAX_KEYS};
use n0120_hardware::{STORAGE_SIZE, STORAGE_START};

use crate::flash::{self, BLOCK, program};

const HALF: u32 = STORAGE_SIZE / 2;
const MAGIC: &[u8; 4] = b"LCST";
const HEADER: u32 = 8;
const RECORD: u32 = 8;
const MAX_KEY: usize = 64;
pub const MAX_VALUE: usize = 32 * 1024;

#[derive(Clone, Copy)]
struct Store {
    half: u32,
    generation: u32,
    cursor: u32,
    records: [u32; MAX_KEYS],
    count: usize,
}

static STORE: Mutex<Cell<Option<Store>>> = Mutex::new(Cell::new(None));

pub fn get(key: &[u8]) -> Result<&'static [u8], Error> {
    with(|store| Ok(parts(store.records[find(store, key).ok_or(Error::ENOENT)?]).1))
}

pub fn set(key: &[u8], value: &[u8]) -> Result<(), Error> {
    if !(1..=MAX_KEY).contains(&key.len()) {
        return Err(Error::EINVAL);
    }
    if value.len() > MAX_VALUE {
        return Err(Error::EMSGSIZE);
    }
    with(|store| {
        let slot = find(store, key);
        match slot {
            // Writing what is already there would only wear the flash.
            Some(slot) if parts(store.records[slot]).1 == value => return Ok(()),
            None if store.count == MAX_KEYS => return Err(Error::ENOSPC),
            _ => {}
        }
        let at = append(store, key, false, value)?;
        match slot {
            Some(slot) => store.records[slot] = at,
            None => {
                store.records[store.count] = at;
                store.count += 1;
            }
        }
        Ok(())
    })
}

pub fn del(key: &[u8]) -> Result<(), Error> {
    with(|store| {
        let slot = find(store, key).ok_or(Error::ENOENT)?;
        store.count -= 1;
        store.records.copy_within(slot + 1..=store.count, slot);
        // A record marks the deletion. Without room for one, moving to the other half without
        // the key deletes it.
        if store.cursor + RECORD + key.len() as u32 <= store.half + HALF {
            append(store, key, true, &[])?;
        } else {
            compact(store);
        }
        Ok(())
    })
}

/// The `index`th key that starts with `prefix`.
pub fn keys(prefix: &[u8], index: u32) -> Result<&'static [u8], Error> {
    with(|store| {
        let keys = store.records[..store.count].iter().map(|&at| parts(at).0);
        keys.filter(|key| key.starts_with(prefix))
            .nth(index as usize)
            .ok_or(Error::ENOENT)
    })
}

/// Bytes of the live records (their header, key and value), and the room for them in one half.
pub fn stats() -> (u32, u32) {
    with(|store| {
        let used = store.records[..store.count]
            .iter()
            .map(|&at| parts(at).3 - at)
            .sum();
        Ok((used, HALF - HEADER))
    })
    .unwrap_or((0, HALF - HEADER))
}

/// Works on a copy, so that interrupts stay on between flash operations. The first call finds the
/// half in use, or starts an empty store.
fn with<R>(operation: impl FnOnce(&mut Store) -> Result<R, Error>) -> Result<R, Error> {
    let loaded = cortex_m::interrupt::free(|cs| STORE.borrow(cs).get());
    let mut store = loaded.unwrap_or_else(|| {
        let mut store = Store {
            half: STORAGE_START + HALF,
            generation: 0,
            cursor: 0,
            records: [0; MAX_KEYS],
            count: 0,
        };
        let newest = [STORAGE_START, STORAGE_START + HALF]
            .into_iter()
            .filter(|&half| bytes(half, 4) == MAGIC)
            .map(|half| {
                (
                    u32::from_le_bytes(bytes(half + 4, 4).try_into().unwrap()),
                    half,
                )
            })
            .max();
        // Moving to the other half starts an empty store when there is none, and leaves behind
        // the record a power cut left half written.
        if !newest.is_some_and(|(generation, half)| load(&mut store, half, generation)) {
            compact(&mut store);
        }
        store
    });
    let result = operation(&mut store);
    cortex_m::interrupt::free(|cs| STORE.borrow(cs).set(Some(store)));
    result
}

/// Adds a record at the end of the log, after moving to the other half when this one is full.
fn append(store: &mut Store, key: &[u8], deleted: bool, value: &[u8]) -> Result<u32, Error> {
    let size = RECORD + (key.len() + value.len()) as u32;
    if store.cursor + size > store.half + HALF {
        let live: u32 = store.records[..store.count]
            .iter()
            .map(|&at| parts(at).3 - at)
            .sum();
        if HEADER + live + size > HALF {
            return Err(Error::ENOSPC);
        }
        compact(store);
    }
    let at = store.cursor;
    let mut header = [key.len() as u8, deleted.into(), 0, 0, 0, 0, 0, 0];
    header[2..4].copy_from_slice(&(value.len() as u16).to_le_bytes());
    let sum = crc(crc(crc(!0, &header[..4]), key), value);
    header[4..].copy_from_slice(&sum.to_le_bytes());
    program(at, &header);
    program(at + RECORD, key);
    program(at + RECORD + key.len() as u32, value);
    store.cursor = at + size;
    Ok(at)
}

/// Copies the live records into the other half, erased first, and moves there. The header goes
/// last, its magic last of all: until then, a power cut leaves this half in use.
fn compact(store: &mut Store) {
    let target = if store.half == STORAGE_START {
        STORAGE_START + HALF
    } else {
        STORAGE_START
    };
    for block in (target..target + HALF).step_by(BLOCK as usize) {
        flash::erase_block(block);
    }
    let mut cursor = target + HEADER;
    for &at in &store.records[..store.count] {
        let size = parts(at).3 - at;
        program(cursor, bytes(at, size));
        cursor += size;
    }
    let generation = store.generation + 1;
    program(target + 4, &generation.to_le_bytes());
    program(target, MAGIC);
    load(store, target, generation);
}

fn load(store: &mut Store, half: u32, generation: u32) -> bool {
    (store.half, store.generation, store.cursor, store.count) =
        (half, generation, half + HEADER, 0);
    while store.cursor + RECORD <= half + HALF && bytes(store.cursor, RECORD) != [0xFF; 8] {
        let at = store.cursor;
        let header = bytes(at, RECORD);
        let (key, value, deleted, end) = parts(at);
        if end > half + HALF
            || crc(crc(crc(!0, &header[..4]), key), value).to_le_bytes() != header[4..]
        {
            return false;
        }
        match (find(store, key), deleted) {
            (Some(slot), false) => store.records[slot] = at,
            (Some(slot), true) => {
                store.count -= 1;
                store.records.copy_within(slot + 1..=store.count, slot);
            }
            (None, false) if store.count < MAX_KEYS => {
                store.records[store.count] = at;
                store.count += 1;
            }
            _ => {}
        }
        store.cursor = end;
    }
    true
}

fn find(store: &Store, key: &[u8]) -> Option<usize> {
    store.records[..store.count]
        .iter()
        .position(|&at| parts(at).0 == key)
}

fn parts(at: u32) -> (&'static [u8], &'static [u8], bool, u32) {
    let header = bytes(at, RECORD);
    let key = u32::from(header[0]);
    let value = u32::from(u16::from_le_bytes([header[2], header[3]]));
    let end = at + RECORD + key + value;
    (
        bytes(at + RECORD, key),
        bytes(at + RECORD + key, value),
        header[1] == 1,
        end,
    )
}

fn bytes(address: u32, length: u32) -> &'static [u8] {
    unsafe { core::slice::from_raw_parts(address as *const u8, length as usize) }
}

fn crc(mut sum: u32, data: &[u8]) -> u32 {
    for &byte in data {
        sum ^= u32::from(byte);
        for _ in 0..8 {
            sum = (sum >> 1) ^ (0xEDB8_8320 & (sum & 1).wrapping_neg());
        }
    }
    sum
}
