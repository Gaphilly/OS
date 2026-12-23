// SPDX-License-Identifier: GPL-3.0-only

use n0120_hardware::Rect;

const WIDTH: i16 = 8;
const HEIGHT: i16 = 12;
const SPRITE: [&[u8; WIDTH as usize]; HEIGHT as usize] = [
    b"#       ",
    b"##      ",
    b"#o#     ",
    b"#oo#    ",
    b"#ooo#   ",
    b"#oooo#  ",
    b"#ooooo# ",
    b"#oooooo#",
    b"#oo#####",
    b"#o#     ",
    b"##      ",
    b"#       ",
];

pub struct Pointer {
    pub position: (i16, i16),
    under: [u16; (WIDTH * HEIGHT) as usize],
}

fn rect((x, y): (i16, i16)) -> Rect {
    Rect {
        x,
        y,
        width: WIDTH.min(320 - x),
        height: HEIGHT.min(240 - y),
    }
}

impl Pointer {
    pub fn new(position: (i16, i16)) -> Self {
        Self {
            position,
            under: [0; (WIDTH * HEIGHT) as usize],
        }
    }

    /// Save the new background and overlay the sprite on the intersecting area
    /// of an image strip, before that strip is written to the LCD.
    pub fn composite(&mut self, strip: Rect, pixels: &mut [u16]) {
        let cursor = rect(self.position);
        let left = strip.x.max(cursor.x);
        let top = strip.y.max(cursor.y);
        let right = (strip.x + strip.width).min(cursor.x + cursor.width);
        let bottom = (strip.y + strip.height).min(cursor.y + cursor.height);
        for y in top..bottom {
            for x in left..right {
                let row = (y - cursor.y) as usize;
                let col = (x - cursor.x) as usize;
                let index = ((y - strip.y) * strip.width + x - strip.x) as usize;
                self.under[row * WIDTH as usize + col] = pixels[index];
                match SPRITE[row][col] {
                    b'#' => pixels[index] = 0,
                    b'o' => pixels[index] = 0xffff,
                    _ => {}
                }
            }
        }
    }

    pub fn show(&mut self) {
        let area = rect(self.position);
        let mut pixels = [0; (WIDTH * HEIGHT) as usize];
        let pixels = &mut pixels[..(area.width * area.height) as usize];
        let _ = librecalc_abi::display_pull_rect(area, pixels);
        self.composite(area, pixels);
        let _ = librecalc_abi::display_push_rect(area, pixels);
    }

    /// Restore the original background of the old cursor inside a rectangle.
    fn restore(&self, area: Rect, pixels: &mut [u16]) {
        let cursor = rect(self.position);
        for row in 0..cursor.height {
            let start = ((cursor.y - area.y + row) * area.width + cursor.x - area.x) as usize;
            let under = row as usize * WIDTH as usize;
            let width = cursor.width as usize;
            pixels[start..start + width].copy_from_slice(&self.under[under..under + width]);
        }
    }

    pub fn move_to(&mut self, position: (i16, i16)) {
        let (old, next) = (rect(self.position), rect(position));
        let left = old.x.min(next.x);
        let top = old.y.min(next.y);
        let area = Rect {
            x: left,
            y: top,
            width: (old.x + old.width).max(next.x + next.width) - left,
            height: (old.y + old.height).max(next.y + next.height) - top,
        };
        // Arrow-key movement is at most 20 pixels per step. One LCD write for
        // the union avoids briefly erasing overlapping old and new cursors.
        let mut pixels = [0; ((WIDTH + 20) * (HEIGHT + 20)) as usize];
        if let Some(pixels) = pixels.get_mut(..area.width as usize * area.height as usize) {
            let _ = librecalc_abi::display_pull_rect(area, pixels);
            self.restore(area, pixels);
            self.position = position;
            self.composite(area, pixels);
            let _ = librecalc_abi::display_push_rect(area, pixels);
        } else {
            let mut previous = [0; (WIDTH * HEIGHT) as usize];
            let previous = &mut previous[..(old.width * old.height) as usize];
            self.restore(old, previous);
            let _ = librecalc_abi::display_push_rect(old, previous);
            self.position = position;
            self.show();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn composes_across_strips_and_restores_latest_background() {
        let mut pointer = Pointer::new((4, 28));
        let top = Rect {
            x: 0,
            y: 24,
            width: 16,
            height: 10,
        };
        let bottom = Rect {
            x: 0,
            y: 34,
            width: 16,
            height: 10,
        };
        let mut first = [0x1234; 160];
        let mut second = [0x5678; 160];
        pointer.composite(top, &mut first);
        pointer.composite(bottom, &mut second);
        assert_eq!(first[4 * 16 + 4], 0);
        assert_eq!(second[4 + 1], 0xffff);
        assert_eq!(second[15], 0x5678);
        let mut restored = [0u16; (WIDTH * HEIGHT) as usize];
        pointer.restore(rect(pointer.position), &mut restored);
        assert_eq!(restored[..48], [0x1234; 48]);
        assert_eq!(restored[48..], [0x5678; 48]);
    }

    #[test]
    fn clips_at_display_edge_and_restores_overlap_when_moved() {
        let mut pointer = Pointer::new((318, 238));
        let area = Rect {
            x: 314,
            y: 234,
            width: 6,
            height: 6,
        };
        let mut pixels = [0x4321; 36];
        pointer.composite(area, &mut pixels);
        assert_eq!(pixels[4 * 6 + 4], 0);
        pointer.restore(area, &mut pixels);
        assert_eq!(pixels, [0x4321; 36]);
        pointer.position = (316, 236);
        pointer.composite(area, &mut pixels);
        pointer.restore(area, &mut pixels);
        assert_eq!(pixels, [0x4321; 36]);
    }
}
