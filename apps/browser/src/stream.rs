// SPDX-License-Identifier: GPL-3.0-only
//! Bounded, acknowledged gateway frames. A complete keyframe is ninety lossless
//! tiles or one full JPEG. Delta frames contain only changed, non-overlapping tiles.
use n0120_hardware::Rect;

const HEADER: usize = 18;
const PATCH: usize = 13;
const TILES: usize = 90;
const TILE_BYTES: usize = 32 * 24 * 2;

fn number(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(data.get(at..at + 4)?.try_into().ok()?))
}
fn short(data: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(data.get(at..at + 2)?.try_into().ok()?))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Frame {
    pub epoch: u32,
    pub sequence: u32,
    pub base: u32,
    count: usize,
}

impl Frame {
    pub fn parse(data: &[u8]) -> Option<Self> {
        if !data.starts_with(b"LCF1") {
            return None;
        }
        let frame = Self {
            epoch: number(data, 4)?,
            sequence: number(data, 8)?,
            base: number(data, 12)?,
            count: short(data, 16)? as usize,
        };
        (frame.sequence != 0 && frame.count <= TILES).then_some(frame)
    }

    pub fn is_jpeg(self, data: &[u8]) -> bool {
        self.count == 1 && data.get(HEADER + 8) == Some(&2)
    }

    pub fn draw(
        self,
        data: &[u8],
        page: Rect,
        mut paint: impl FnMut(Rect, &mut [u16]),
    ) -> Option<usize> {
        // Validate the entire patch layout before touching the display.
        let mut seen = 0u128;
        let mut offset = HEADER;
        let mut jpeg = false;
        for _ in 0..self.count {
            let (rect, codec, payload, end) = patch(data, offset)?;
            offset = end;
            if codec == 2 {
                if self.base != 0
                    || self.count != 1
                    || rect.x != 0
                    || rect.y != 0
                    || rect.width != 320
                    || rect.height != 216
                    || !payload.starts_with(b"\xff\xd8")
                {
                    return None;
                }
                jpeg = true;
            } else {
                if !(codec == 0 || codec == 1)
                    || rect.width <= 0
                    || rect.height <= 0
                    || rect.width > 32
                    || rect.height > 24
                    || rect.x < 0
                    || rect.y < 0
                    || rect.x >= 320
                    || rect.y >= 216
                    || i32::from(rect.x) + i32::from(rect.width) > 320
                    || i32::from(rect.y) + i32::from(rect.height) > 216
                    || rect.x % 32 + rect.width > 32
                    || rect.y % 24 + rect.height > 24
                    || (self.base == 0 && (rect.width != 32 || rect.height != 24))
                {
                    return None;
                }
                let bit = 1u128 << ((rect.y / 24 * 10 + rect.x / 32) as usize);
                let size = rect.width as usize * rect.height as usize * 2;
                if seen & bit != 0 || (codec == 0 && payload.len() != size) {
                    return None;
                }
                seen |= bit;
            }
        }
        if offset != data.len() || (self.base == 0 && !jpeg && self.count != TILES) {
            return None;
        }
        let mut offset = HEADER;
        let mut raw = [0u8; TILE_BYTES];
        let mut pixels = [0u16; TILE_BYTES / 2];
        for _ in 0..self.count {
            let (mut rect, codec, payload, end) = patch(data, offset)?;
            offset = end;
            rect.x += page.x;
            rect.y += page.y;
            if codec == 2 {
                crate::jpeg::draw(payload, rect, &mut paint)?;
            } else {
                let size = rect.width as usize * rect.height as usize * 2;
                let bytes = if codec == 1 {
                    let written = miniz_oxide::inflate::decompress_slice_iter_to_slice(
                        &mut raw[..size],
                        core::iter::once(payload),
                        true,
                        false,
                    )
                    .ok()?;
                    if written != size {
                        return None;
                    }
                    &raw[..size]
                } else {
                    payload
                };
                for (pixel, pair) in pixels.iter_mut().zip(bytes.chunks_exact(2)) {
                    *pixel = u16::from_le_bytes([pair[0], pair[1]]);
                }
                paint(rect, &mut pixels[..size / 2]);
            }
        }
        Some(if jpeg { TILES } else { self.count })
    }
}

fn patch(data: &[u8], offset: usize) -> Option<(Rect, u8, &[u8], usize)> {
    let rect = Rect {
        x: i16::try_from(short(data, offset)?).ok()?,
        y: i16::try_from(short(data, offset + 2)?).ok()?,
        width: i16::try_from(short(data, offset + 4)?).ok()?,
        height: i16::try_from(short(data, offset + 6)?).ok()?,
    };
    let codec = *data.get(offset + 8)?;
    let length = number(data, offset + 9)? as usize;
    let start = offset.checked_add(PATCH)?;
    let end = start.checked_add(length)?;
    Some((rect, codec, data.get(start..end)?, end))
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::{vec, vec::Vec};
    fn make(base: u32, coords: &[(u16, u16)]) -> Vec<u8> {
        let mut bytes = b"LCF1".to_vec();
        for value in [1u32, 2, base] {
            bytes.extend(value.to_le_bytes());
        }
        bytes.extend((coords.len() as u16).to_le_bytes());
        for &(x, y) in coords {
            for value in [x, y, 32, 24] {
                bytes.extend(value.to_le_bytes());
            }
            bytes.push(0);
            bytes.extend((TILE_BYTES as u32).to_le_bytes());
            bytes.extend(vec![0x34; TILE_BYTES]);
        }
        bytes
    }
    #[test]
    fn decompresses_cropped_rgb565_patch() {
        let mut bytes = b"LCF1".to_vec();
        for value in [1u32, 2, 1] {
            bytes.extend(value.to_le_bytes());
        }
        bytes.extend(1u16.to_le_bytes());
        for value in [3u16, 4, 2, 1] {
            bytes.extend(value.to_le_bytes());
        }
        bytes.push(1);
        let payload = [120, 156, 51, 17, 170, 8, 3, 0, 2, 80, 1, 21];
        bytes.extend((payload.len() as u32).to_le_bytes());
        bytes.extend(payload);
        assert_eq!(
            Frame::parse(&bytes)
                .unwrap()
                .draw(&bytes, crate::PAGE, |rect, pixels| {
                    assert_eq!((rect.x, rect.y, rect.width, rect.height), (3, 28, 2, 1));
                    assert_eq!(pixels, &[0x1234, 0x5678]);
                }),
            Some(1)
        );
    }
    #[test]
    fn accepts_tiles_and_rejects_invalid_or_duplicate_patches() {
        let data = make(1, &[(0, 0), (288, 192)]);
        let mut count = 0;
        assert_eq!(
            Frame::parse(&data)
                .unwrap()
                .draw(&data, crate::PAGE, |rect, pixels| {
                    assert!(rect.y >= 24);
                    assert_eq!(pixels[0], 0x3434);
                    count += 1;
                }),
            Some(2)
        );
        assert_eq!(count, 2);
        for bad in [
            make(1, &[(0, 0), (0, 0)]),
            make(0, &[(0, 0)]),
            make(1, &[(320, 0)]),
        ] {
            assert_eq!(
                Frame::parse(&bad)
                    .unwrap()
                    .draw(&bad, crate::PAGE, |_, _| panic!("invalid layout painted")),
                None
            );
        }
    }
}
