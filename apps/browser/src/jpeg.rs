// SPDX-License-Identifier: GPL-3.0-only
// Baseline JPEG, the kind Chromium's screencast sends, drawn straight to the screen one row of
// blocks at a time: the picture never has to fit in memory.

use alloc::vec::Vec;
use n0120_hardware::Rect;

/// Where each coefficient, in the order a block stores them, goes in the 8 × 8 block.
const NATURAL: [u8; 64] = [
    0, 1, 8, 16, 9, 2, 3, 10, 17, 24, 32, 25, 18, 11, 4, 5, 12, 19, 26, 33, 40, 48, 41, 34, 27, 20,
    13, 6, 7, 14, 21, 28, 35, 42, 49, 56, 57, 50, 43, 36, 29, 22, 15, 23, 30, 37, 44, 51, 58, 59,
    52, 45, 38, 31, 39, 46, 53, 60, 61, 54, 47, 55, 62, 63,
];

#[derive(Clone, Copy)]
struct Huffman {
    /// Per code length, the last code of that length (-1 for none), and what to add to a code to
    /// find its value.
    last: [i32; 17],
    offset: [i32; 17],
    values: [u8; 256],
}

#[derive(Clone, Copy, Default)]
struct Component {
    id: u8,
    h: usize,
    v: usize,
    quant: usize,
    dc: usize,
    ac: usize,
}

struct Bits<'a> {
    data: &'a [u8],
    at: usize,
    byte: u32,
    left: u32,
}

impl Bits<'_> {
    fn bit(&mut self) -> i32 {
        if self.left == 0 {
            // 0xFF is followed by a stuffed 0, or by a marker that ends the data.
            let byte = self.data.get(self.at).copied().unwrap_or(0);
            let marker = byte == 0xFF && self.data.get(self.at + 1) != Some(&0);
            self.byte = if marker { 0 } else { byte.into() };
            self.at += if marker {
                0
            } else if byte == 0xFF {
                2
            } else {
                1
            };
            self.left = 8;
        }
        self.left -= 1;
        (self.byte >> self.left & 1) as i32
    }

    fn decode(&mut self, table: &Huffman) -> Option<u8> {
        let mut code = 0;
        for length in 1..17 {
            code = code << 1 | self.bit();
            if code <= table.last[length] {
                return table
                    .values
                    .get((code + table.offset[length]) as usize)
                    .copied();
            }
        }
        None
    }

    /// The next `size` bits as a signed coefficient.
    fn value(&mut self, size: u8) -> i32 {
        let value = (0..size).fold(0, |value, _| value << 1 | self.bit());
        if size > 0 && value < 1 << (size - 1) {
            value - (1 << size) + 1
        } else {
            value
        }
    }
}

/// cos(kπ/16)
fn cos16(k: usize) -> f32 {
    const COS: [f32; 9] = [
        1.0,
        0.980_785_3,
        0.923_879_5,
        0.831_469_6,
        core::f32::consts::FRAC_1_SQRT_2,
        0.555_570_2,
        0.382_683_4,
        0.195_090_3,
        0.0,
    ];
    let k = k % 32;
    let k = if k > 16 { 32 - k } else { k };
    if k > 8 { -COS[16 - k] } else { COS[k] }
}

/// Draws the picture with its top left corner at `area`'s, cut to `area`. None if it isn't a
/// baseline JPEG.
pub fn draw(data: &[u8], area: Rect, mut paint: impl FnMut(Rect, &mut [u16])) -> Option<()> {
    let mut tables = [[None::<Huffman>; 4]; 2];
    let mut quant = [[0u16; 64]; 4];
    let mut components = [Component::default(); 3];
    // Each component's samples for the whole picture: its scans can come one after the other.
    let mut planes: [Vec<u8>; 3] = Default::default();
    let (mut width, mut height, mut count, mut h, mut v) = (0, 0, 0, 1, 1);
    let mut at = 2;
    while let Some(&0xFF) = data.get(at) {
        let marker = *data.get(at + 1)?;
        if marker == 0xFF {
            at += 1;
            continue;
        }
        if marker == 0xD9 {
            break;
        }
        let length = usize::from(u16::from_be_bytes([*data.get(at + 2)?, *data.get(at + 3)?]));
        let segment = data.get(at + 4..at + 2 + length)?;
        match marker {
            0xC0 | 0xC1 => {
                height = usize::from(u16::from_be_bytes([segment[1], segment[2]]));
                width = usize::from(u16::from_be_bytes([segment[3], segment[4]]));
                count = usize::from(segment[5]);
                if segment[0] != 8
                    || !(count == 1 || count == 3)
                    || width == 0
                    || width > area.width as usize
                    || height == 0
                    || height > area.height as usize
                {
                    return None;
                }
                for (index, component) in components[..count].iter_mut().enumerate() {
                    let fields = segment.get(6 + index * 3..9 + index * 3)?;
                    let (h, v) = (usize::from(fields[1] >> 4), usize::from(fields[1] & 15));
                    if !(1..=2).contains(&h) || !(1..=2).contains(&v) {
                        return None;
                    }
                    *component = Component {
                        id: fields[0],
                        h,
                        v,
                        quant: usize::from(fields[2] & 3),
                        ..Component::default()
                    };
                }
                h = components[..count]
                    .iter()
                    .map(|component| component.h)
                    .max()?;
                v = components[..count]
                    .iter()
                    .map(|component| component.v)
                    .max()?;
                let (columns, rows) = (width.div_ceil(8 * h), height.div_ceil(8 * v));
                for (plane, component) in planes.iter_mut().zip(&components[..count]) {
                    let size = columns * component.h * 8 * rows * component.v * 8;
                    plane.try_reserve_exact(size).ok()?;
                    plane.resize(size, 0);
                }
            }
            0xC4 => {
                let mut rest = segment;
                while rest.len() >= 17 {
                    let total: usize = rest[1..17].iter().map(|&count| usize::from(count)).sum();
                    let values = rest.get(17..17 + total)?;
                    let mut table = Huffman {
                        last: [-1; 17],
                        offset: [0; 17],
                        values: [0; 256],
                    };
                    table.values[..total.min(256)].copy_from_slice(&values[..total.min(256)]);
                    let (mut code, mut index) = (0, 0);
                    let lengths = table.offset[1..].iter_mut().zip(&mut table.last[1..]);
                    for (&count, (offset, last)) in rest[1..17].iter().zip(lengths) {
                        let count = i32::from(count);
                        *offset = index - code;
                        (code, index) = (code + count, index + count);
                        if count > 0 {
                            *last = code - 1;
                        }
                        code <<= 1;
                    }
                    tables[usize::from(rest[0] >> 4 & 1)][usize::from(rest[0] & 3)] = Some(table);
                    rest = &rest[17 + total..];
                }
            }
            0xDB => {
                let mut rest = segment;
                while let Some(&kind) = rest.first() {
                    let wide = kind >> 4 != 0;
                    let values = rest.get(1..if wide { 129 } else { 65 })?;
                    for (index, value) in quant[usize::from(kind & 3)].iter_mut().enumerate() {
                        *value = if wide {
                            u16::from_be_bytes([values[index * 2], values[index * 2 + 1]])
                        } else {
                            values[index].into()
                        };
                    }
                    rest = &rest[values.len() + 1..];
                }
            }
            0xDA => {
                let mut scanned = [0; 3];
                let scanned = &mut scanned[..usize::from(*segment.first()?).min(3)];
                for (index, scanned) in scanned.iter_mut().enumerate() {
                    let fields = segment.get(1 + index * 2..3 + index * 2)?;
                    *scanned = components[..count]
                        .iter()
                        .position(|component| component.id == fields[0])?;
                    let component = &mut components[*scanned];
                    (component.dc, component.ac) =
                        (usize::from(fields[1] >> 4 & 3), usize::from(fields[1] & 3));
                }
                let start = at + 2 + length;
                let bits = Bits {
                    data: data.get(start..)?,
                    at: 0,
                    byte: 0,
                    left: 0,
                };
                let size = (width, height, h, v);
                scan(
                    bits,
                    scanned,
                    &components,
                    &tables,
                    &quant,
                    size,
                    &mut planes,
                )?;
                // The scan's data ends at the next marker: an 0xFF that isn't a stuffed byte.
                let end = data[start..]
                    .windows(2)
                    .position(|pair| pair[0] == 0xFF && pair[1] != 0);
                at = start + end.unwrap_or(data.len() - start);
                continue;
            }
            _ => {}
        }
        at += 2 + length;
    }
    if width == 0 {
        return None;
    }
    let columns = width.div_ceil(8 * h);
    let (shown_width, shown_height) = (
        width.min(area.width.max(0) as usize),
        height.min(area.height.max(0) as usize),
    );
    let mut pixels = Vec::new();
    pixels.try_reserve_exact(shown_width * 16).ok()?;
    pixels.resize(shown_width * 16, 0u16);
    for top in (0..shown_height).step_by(16) {
        let rows = 16.min(shown_height - top);
        for (index, pixel) in pixels[..shown_width * rows].iter_mut().enumerate() {
            let (y, x) = (top + index / shown_width, index % shown_width);
            let sample = |c: usize| {
                let Component { h: ch, v: cv, .. } = components[c];
                let at = (y >> (v - cv)) * columns * ch * 8 + (x >> (h - ch));
                f32::from(planes[c][at])
            };
            let (luma, blue, red) = match count {
                3 => (sample(0), sample(1) - 128.0, sample(2) - 128.0),
                _ => (sample(0), 0.0, 0.0),
            };
            let red_value = (luma + 1.402 * red) as u8;
            let green = (luma - 0.344_136 * blue - 0.714_136 * red) as u8;
            let blue_value = (luma + 1.772 * blue) as u8;
            *pixel = u16::from(red_value >> 3) << 11
                | u16::from(green >> 2) << 5
                | u16::from(blue_value >> 3);
        }
        let rect = Rect {
            x: area.x,
            y: area.y + top as i16,
            width: shown_width as i16,
            height: rows as i16,
        };
        paint(rect, &mut pixels[..shown_width * rows]);
    }
    Some(())
}

/// Decodes one scan into `planes`: either every component, interleaved block by block in MCUs,
/// or one component on its own, over its own blocks.
fn scan(
    mut bits: Bits,
    scanned: &[usize],
    components: &[Component; 3],
    tables: &[[Option<Huffman>; 4]; 2],
    quant: &[[u16; 64]; 4],
    (width, height, h, v): (usize, usize, usize, usize),
    planes: &mut [Vec<u8>; 3],
) -> Option<()> {
    let mut cosines = [[0f32; 8]; 8];
    for (x, row) in cosines.iter_mut().enumerate() {
        for (u, cosine) in row.iter_mut().enumerate() {
            *cosine = cos16((2 * x + 1) * u)
                * if u == 0 {
                    core::f32::consts::FRAC_1_SQRT_2 / 2.0
                } else {
                    0.5
                };
        }
    }
    let alone = scanned.len() == 1;
    let (columns, rows) = match scanned {
        &[c] => (
            (width * components[c].h).div_ceil(8 * h),
            (height * components[c].v).div_ceil(8 * v),
        ),
        _ => (width.div_ceil(8 * h), height.div_ceil(8 * v)),
    };
    let mut predictions = [0; 3];
    for row in 0..rows {
        for column in 0..columns {
            for &c in scanned {
                let component = components[c];
                let (dc, ac) = (
                    tables[0][component.dc].as_ref()?,
                    tables[1][component.ac].as_ref()?,
                );
                let quant = &quant[component.quant];
                let stride = width.div_ceil(8 * h) * component.h * 8;
                for block in 0..if alone { 1 } else { component.h * component.v } {
                    let mut coefficients = [0f32; 64];
                    let size = bits.decode(dc)?;
                    predictions[c] += bits.value(size);
                    coefficients[0] = (predictions[c] * i32::from(quant[0])) as f32;
                    // The rows of coefficients that aren't all zero: most blocks of a page are
                    // flat, with nothing but the first.
                    let (mut used, mut k) = (1u8, 1);
                    while k < 64 {
                        let symbol = bits.decode(ac)?;
                        if symbol & 15 == 0 && symbol != 0xF0 {
                            break;
                        }
                        k += usize::from(symbol >> 4);
                        let value = bits.value(symbol & 15) * i32::from(*quant.get(k)?);
                        coefficients[usize::from(NATURAL[k])] = value as f32;
                        used |= 1 << (NATURAL[k] / 8);
                        k += 1;
                    }
                    // The inverse DCT, rows then columns, skipping the rows that are zero.
                    let used = |row: &usize| used >> row & 1 != 0;
                    let mut values = [0f32; 64];
                    for y in (0..8).filter(used) {
                        for x in 0..8 {
                            values[y * 8 + x] = (0..8)
                                .map(|u| cosines[x][u] * coefficients[y * 8 + u])
                                .sum();
                        }
                    }
                    let (x, y) = match alone {
                        true => (column * 8, row * 8),
                        false => (
                            (column * component.h + block % component.h) * 8,
                            (row * component.v + block / component.h) * 8,
                        ),
                    };
                    for index in 0..64 {
                        let (dy, dx) = (index / 8, index % 8);
                        let value: f32 = (0..8)
                            .filter(used)
                            .map(|u| cosines[dy][u] * values[u * 8 + dx])
                            .sum();
                        planes[c][(y + dy) * stride + x + dx] = (value + 128.5) as u8;
                    }
                }
            }
        }
    }
    Some(())
}
