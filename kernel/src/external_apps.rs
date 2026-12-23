// SPDX-License-Identifier: GPL-3.0-only

use core::cell::Cell;
use core::ops::Range;
use cortex_m::interrupt::Mutex;
use librecalc_abi::{Error, ExternalAppHeader};
use n0120_hardware::{
    EXTERNAL_FLASH_END, NWA_MAGIC, NWA_SECTOR, SLOT_B_START, STORAGE_START, firmware_at,
};

use crate::flash;

unsafe extern "C" {
    static __apps_end: u8;
}

const HEADER: usize = size_of::<ExternalAppHeader>();

#[derive(Clone, Copy)]
struct Install {
    owner: u32,
    address: u32,
    size: u32,
    header: [u8; HEADER],
    written: u32,
}

static INSTALL: Mutex<Cell<Option<Install>>> = Mutex::new(Cell::new(None));
static ERASE: Mutex<Cell<Range<u32>>> = Mutex::new(Cell::new(0..0));

pub fn regions() -> [Range<u32>; 2] {
    let firmware_end = &raw const __apps_end as u32;
    [
        firmware_end.next_multiple_of(NWA_SECTOR)..STORAGE_START,
        SLOT_B_START..EXTERNAL_FLASH_END,
    ]
}

pub fn slot_b_firmware() -> Option<(&'static str, [u8; 8])> {
    firmware_at(SLOT_B_START)
}

pub fn list(headers: &mut [u32]) -> u32 {
    let mut count = 0;
    for app in regions().into_iter().flat_map(apps) {
        if let Some(header) = headers.get_mut(count) {
            *header = app.address();
        }
        count += 1;
    }
    count as u32
}

pub fn region(app: &ExternalAppHeader) -> Range<u32> {
    let address = app.address();
    regions()
        .into_iter()
        .find(|region| region.contains(&address))
        .unwrap_or(address..address)
}

pub fn find(address: u32) -> Option<&'static ExternalAppHeader> {
    regions()
        .into_iter()
        .flat_map(apps)
        .find(|app| app.address() == address)
}

/// A region's free bytes, none when it holds a firmware, and its whole length.
pub fn usage(region: u32) -> Result<(u32, u32), Error> {
    let region = regions().get(region as usize).ok_or(Error::EINVAL)?.clone();
    let length = region.len() as u32;
    if region.start == SLOT_B_START && slot_b_firmware().is_some() {
        return Ok((0, length));
    }
    Ok((gaps(region).map(|gap| gap.len() as u32).sum(), length))
}

pub fn space(region: u32) -> Result<u32, Error> {
    let region = regions().get(region as usize).ok_or(Error::EINVAL)?.clone();
    Ok(gaps(region).map(|gap| gap.len() as u32).max().unwrap_or(0))
}

pub fn begin(owner: u32, region: u32, header: &[u8]) -> Result<u32, Error> {
    finish_erase();
    let region = regions().get(region as usize).ok_or(Error::EINVAL)?.clone();
    let header: [u8; HEADER] = header.try_into().map_err(|_| Error::EINVAL)?;
    let app: ExternalAppHeader = unsafe { core::ptr::read_unaligned(header.as_ptr().cast()) };
    if app.magic != NWA_MAGIC
        || app.magic_end != NWA_MAGIC
        || app.size < HEADER as u32
        || app.entry >= app.size
        || app.name >= app.size
    {
        return Err(Error::EINVAL);
    }
    let gap = gaps(region.clone())
        .find(|gap| gap.len() as u32 >= app.size)
        .ok_or(Error::ENOSPC)?;
    cortex_m::interrupt::free(|cs| INSTALL.borrow(cs).set(None));
    let address = gap.start;
    queue_erase(address, app.size);
    let install = Install {
        owner,
        address,
        size: app.size,
        header,
        written: HEADER as u32,
    };
    cortex_m::interrupt::free(|cs| INSTALL.borrow(cs).set(Some(install)));
    Ok(address)
}

pub fn write(owner: u32, data: &[u8]) -> Result<(), Error> {
    let mut install = session(owner)?;
    finish_erase();
    let end = install
        .written
        .checked_add(data.len() as u32)
        .filter(|&end| end <= install.size);
    let end = end.ok_or(Error::EINVAL)?;
    let address = install.address + install.written;
    flash::program(address, data);
    if unsafe { core::slice::from_raw_parts(address as *const u8, data.len()) } != data {
        return Err(Error::EIO);
    }
    install.written = end;
    cortex_m::interrupt::free(|cs| INSTALL.borrow(cs).set(Some(install)));
    Ok(())
}

pub fn finish(owner: u32) -> Result<u32, Error> {
    let install = session(owner)?;
    cortex_m::interrupt::free(|cs| INSTALL.borrow(cs).set(None));
    finish_erase();
    if install.written != install.size {
        return Err(Error::EINVAL);
    }
    flash::program(install.address, &install.header);
    let region = regions()
        .into_iter()
        .find(|region| region.contains(&install.address));
    if region
        .and_then(|region| app_at(install.address, &region))
        .is_none()
    {
        flash::erase_block(install.address);
        return Err(Error::EIO);
    }
    Ok(install.address)
}

pub fn delete(address: u32) -> Result<(), Error> {
    finish_erase();
    let app = find(address).ok_or(Error::EINVAL)?;
    if crate::process::uses(address) {
        return Err(Error::EBUSY);
    }
    queue_erase(address, app.size);
    Ok(())
}

pub fn erase_next() -> u32 {
    let blocks = cortex_m::interrupt::free(|cs| ERASE.borrow(cs).take());
    if blocks.is_empty() {
        return 0;
    }
    flash::erase_block(blocks.start);
    let rest = blocks.start + NWA_SECTOR..blocks.end;
    let left = rest.len() as u32 / NWA_SECTOR;
    cortex_m::interrupt::free(|cs| ERASE.borrow(cs).set(rest));
    left
}

fn queue_erase(address: u32, size: u32) {
    let end = address + size.next_multiple_of(NWA_SECTOR);
    cortex_m::interrupt::free(|cs| ERASE.borrow(cs).set(address..end));
}

fn finish_erase() {
    while erase_next() > 0 {}
}

fn session(owner: u32) -> Result<Install, Error> {
    let install = cortex_m::interrupt::free(|cs| INSTALL.borrow(cs).get());
    install
        .filter(|install| install.owner == owner)
        .ok_or(Error::EINVAL)
}

fn apps(region: Range<u32>) -> impl Iterator<Item = &'static ExternalAppHeader> {
    let firmware = region.start == SLOT_B_START && slot_b_firmware().is_some();
    let mut address = if firmware { region.end } else { region.start };
    core::iter::from_fn(move || {
        while address < region.end {
            if let Some(app) = app_at(address, &region) {
                address = (address + app.size).next_multiple_of(NWA_SECTOR);
                return Some(app);
            }
            address += NWA_SECTOR;
        }
        None
    })
}

fn gaps(region: Range<u32>) -> impl Iterator<Item = Range<u32>> {
    let mut start = region.start;
    let mut apps = apps(region.clone());
    core::iter::from_fn(move || {
        while start < region.end {
            let (end, next) = match apps.next() {
                Some(app) => (
                    app.address(),
                    (app.address() + app.size).next_multiple_of(NWA_SECTOR),
                ),
                None => (region.end, region.end),
            };
            let gap = start..end;
            start = next;
            if !gap.is_empty() {
                return Some(gap);
            }
        }
        None
    })
}

fn app_at(address: u32, region: &Range<u32>) -> Option<&'static ExternalAppHeader> {
    let room = region.end.checked_sub(address)?;
    if !region.contains(&address) || room < HEADER as u32 {
        return None;
    }
    let app = unsafe { &*(address as *const ExternalAppHeader) };
    let valid = app.magic == NWA_MAGIC
        && app.magic_end == NWA_MAGIC
        && (HEADER as u32..=room).contains(&app.size)
        && app.entry < app.size
        && app.name < app.size;
    let name = || unsafe {
        core::slice::from_raw_parts(
            (address + app.name) as *const u8,
            (app.size - app.name) as usize,
        )
    };
    (valid && name().contains(&0)).then_some(app)
}
