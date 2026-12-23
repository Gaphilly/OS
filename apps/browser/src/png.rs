// SPDX-License-Identifier: GPL-3.0-only
//! Chromium emits non-interlaced 8-bit RGB or RGBA PNGs. Inflate into a 32 KiB
//! sliding window, unfilter one row at a time, and convert to the LCD's RGB565.

use alloc::vec::Vec;
use miniz_oxide::inflate::{
    TINFLStatus,
    core::{DecompressorOxide, decompress, inflate_flags::*},
};
use n0120_hardware::Rect;

const MAX_WIDTH: usize = 320;
const MAX_HEIGHT: usize = 216;
const WINDOW: usize = 32 * 1024;

fn paeth(left: u8, above: u8, diagonal: u8) -> u8 {
    let (a, b, c) = (i16::from(left), i16::from(above), i16::from(diagonal));
    let p = a + b - c;
    let (pa, pb, pc) = ((p - a).abs(), (p - b).abs(), (p - c).abs());
    if pa <= pb && pa <= pc {
        left
    } else if pb <= pc {
        above
    } else {
        diagonal
    }
}

fn unfilter(filter: u8, row: &mut [u8], previous: &[u8], channels: usize) -> Option<()> {
    for index in 0..row.len() {
        let left = if index >= channels {
            row[index - channels]
        } else {
            0
        };
        let above = previous[index];
        let diagonal = if index >= channels {
            previous[index - channels]
        } else {
            0
        };
        let predictor = match filter {
            0 => 0,
            1 => left,
            2 => above,
            3 => ((u16::from(left) + u16::from(above)) / 2) as u8,
            4 => paeth(left, above, diagonal),
            _ => return None,
        };
        row[index] = row[index].wrapping_add(predictor);
    }
    Some(())
}

fn decode(data: &[u8], mut output: impl FnMut(usize, &[u16])) -> Option<()> {
    if !data.starts_with(b"\x89PNG\r\n\x1a\n") || data.get(12..16)? != b"IHDR" {
        return None;
    }
    let number = |bytes: &[u8]| -> Option<usize> {
        Some(u32::from_be_bytes(bytes.try_into().ok()?) as usize)
    };
    let width = number(data.get(16..20)?)?;
    let height = number(data.get(20..24)?)?;
    let channels = match data.get(24..29)? {
        [8, 2, 0, 0, 0] => 3,
        [8, 6, 0, 0, 0] => 4,
        _ => return None,
    };
    if width == 0 || width > MAX_WIDTH || height == 0 || height > MAX_HEIGHT {
        return None;
    }
    let row_len = width * channels + 1;
    let mut row = [0u8; MAX_WIDTH * 4 + 1];
    let mut previous = [0u8; MAX_WIDTH * 4];
    let mut pixels = [0u16; MAX_WIDTH];
    let (mut filled, mut y) = (0, 0);
    let mut window = Vec::new();
    window.try_reserve_exact(WINDOW).ok()?;
    window.resize(WINDOW, 0);
    let mut decoder = DecompressorOxide::new();
    let mut offset = 0;
    let mut done = false;
    let mut chunks = data.get(8..)?;
    while chunks.len() >= 12 {
        let length = number(chunks.get(..4)?)?;
        let end = length.checked_add(8)?;
        let mut input = chunks.get(8..end)?;
        let kind = chunks.get(4..8)?;
        chunks = chunks.get(end.checked_add(4)?..)?;
        if kind == b"IEND" {
            return (done && y == height && filled == 0).then_some(());
        }
        if kind != b"IDAT" || done {
            continue;
        }
        loop {
            let (status, consumed, written) = decompress(
                &mut decoder,
                input,
                &mut window,
                offset,
                TINFL_FLAG_PARSE_ZLIB_HEADER | TINFL_FLAG_HAS_MORE_INPUT,
            );
            input = &input[consumed..];
            for &byte in &window[offset..offset + written] {
                if y == height {
                    return None;
                }
                row[filled] = byte;
                filled += 1;
                if filled == row_len {
                    let filter = row[0];
                    let samples = &mut row[1..row_len];
                    unfilter(filter, samples, &previous[..row_len - 1], channels)?;
                    for (pixel, rgb) in pixels.iter_mut().zip(samples.chunks_exact(channels)) {
                        *pixel = u16::from(rgb[0] >> 3) << 11
                            | u16::from(rgb[1] >> 2) << 5
                            | u16::from(rgb[2] >> 3);
                    }
                    output(y, &pixels[..width]);
                    previous[..row_len - 1].copy_from_slice(samples);
                    filled = 0;
                    y += 1;
                }
            }
            offset = (offset + written) % WINDOW;
            match status {
                TINFLStatus::Done => {
                    done = true;
                    break;
                }
                TINFLStatus::NeedsMoreInput => break,
                TINFLStatus::HasMoreOutput if consumed != 0 || written != 0 => {}
                _ => return None,
            }
        }
    }
    None
}

pub fn draw(data: &[u8], area: Rect, mut paint: impl FnMut(Rect, &mut [u16])) -> Option<()> {
    const STRIP_ROWS: usize = 6;
    let mut strip = Vec::new();
    strip.try_reserve_exact(MAX_WIDTH * STRIP_ROWS).ok()?;
    let (mut width, mut top, mut rows) = (0usize, 0usize, 0usize);
    let mut flush = |strip: &mut Vec<u16>, width, top, rows| {
        let rect = Rect {
            x: area.x,
            y: area.y + top as i16,
            width: width as i16,
            height: rows as i16,
        };
        paint(rect, strip);
        strip.clear();
    };
    decode(data, |y, pixels| {
        if y >= area.height as usize {
            return;
        }
        width = pixels.len().min(area.width as usize);
        if rows == 0 {
            top = y;
        }
        strip.extend_from_slice(&pixels[..width]);
        rows += 1;
        if rows == STRIP_ROWS {
            flush(&mut strip, width, top, rows);
            rows = 0;
        }
    })?;
    if rows != 0 {
        flush(&mut strip, width, top, rows);
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    fn chunk(png: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
        png.extend_from_slice(&(data.len() as u32).to_be_bytes());
        png.extend_from_slice(kind);
        png.extend_from_slice(data);
        png.extend_from_slice(&[0; 4]); // The zlib checksum is verified by the inflater.
    }

    #[test]
    fn decodes_all_filters_across_chunks_and_window_wraps() {
        let (width, height, channels) = (320usize, 216usize, 3usize);
        let sample = |x: usize, y: usize, channel: usize| (x * 11 + y * 17 + channel * 71) as u8;
        let mut raw = Vec::new();
        for y in 0..height {
            let filter = (y % 5) as u8;
            raw.push(filter);
            for x in 0..width {
                for c in 0..channels {
                    let left = if x > 0 { sample(x - 1, y, c) } else { 0 };
                    let above = if y > 0 { sample(x, y - 1, c) } else { 0 };
                    let diagonal = if x > 0 && y > 0 {
                        sample(x - 1, y - 1, c)
                    } else {
                        0
                    };
                    let prediction = match filter {
                        0 => 0,
                        1 => left,
                        2 => above,
                        3 => ((u16::from(left) + u16::from(above)) / 2) as u8,
                        _ => paeth(left, above, diagonal),
                    };
                    raw.push(sample(x, y, c).wrapping_sub(prediction));
                }
            }
        }
        // Zlib with uncompressed deflate blocks and an Adler-32 trailer.
        let mut zlib = vec![0x78, 0x01];
        for (index, block) in raw.chunks(16384).enumerate() {
            zlib.push(u8::from(index + 1 == raw.len().div_ceil(16384)));
            let size = block.len() as u16;
            zlib.extend_from_slice(&size.to_le_bytes());
            zlib.extend_from_slice(&(!size).to_le_bytes());
            zlib.extend_from_slice(block);
        }
        let (a, b) = raw.iter().fold((1u32, 0u32), |(a, b), &value| {
            let a = (a + u32::from(value)) % 65521;
            (a, (a + b) % 65521)
        });
        zlib.extend_from_slice(&(b << 16 | a).to_be_bytes());
        let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
        let mut header = Vec::new();
        header.extend_from_slice(&(width as u32).to_be_bytes());
        header.extend_from_slice(&(height as u32).to_be_bytes());
        header.extend_from_slice(&[8, 2, 0, 0, 0]);
        chunk(&mut png, b"IHDR", &header);
        for part in zlib.chunks(4093) {
            chunk(&mut png, b"IDAT", part);
        }
        chunk(&mut png, b"IEND", &[]);
        let mut rows = 0;
        assert_eq!(
            decode(&png, |y, pixels| {
                rows += 1;
                assert_eq!(pixels.len(), width);
                for (x, &pixel) in pixels.iter().enumerate() {
                    let expected = u16::from(sample(x, y, 0) >> 3) << 11
                        | u16::from(sample(x, y, 1) >> 2) << 5
                        | u16::from(sample(x, y, 2) >> 3);
                    assert_eq!(pixel, expected);
                }
            }),
            Some(())
        );
        assert_eq!(rows, height);
        assert_eq!(decode(&png[..png.len() - 12], |_, _| {}), None);
    }
}
