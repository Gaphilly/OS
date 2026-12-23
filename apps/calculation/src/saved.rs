// SPDX-License-Identifier: GPL-3.0-only

use alloc::{string::String, vec, vec::Vec};

const HISTORY: &[u8] = b"calculation/history";
const FORMAT: u8 = 1;

pub type Entry = (String, Result<String, usize>, String);

fn put(out: &mut Vec<u8>, text: &str) {
    let text = &text.as_bytes()[..text.len().min(u16::MAX as usize)];
    out.extend_from_slice(&(text.len() as u16).to_le_bytes());
    out.extend_from_slice(text);
}

struct Reader<'a>(&'a [u8]);

impl Reader<'_> {
    fn byte(&mut self) -> Option<u8> {
        let (&byte, rest) = self.0.split_first()?;
        self.0 = rest;
        Some(byte)
    }

    fn text(&mut self) -> Option<String> {
        let length = u16::from_le_bytes([self.byte()?, self.byte()?]) as usize;
        let text = self.0.get(..length)?;
        self.0 = &self.0[length..];
        String::from_utf8(text.into()).ok()
    }
}

pub fn save_history(history: &[Entry]) {
    let mut out = vec![FORMAT];
    for (expr, result, approx) in history {
        put(&mut out, expr);
        match result {
            Ok(exact) => {
                out.push(0);
                put(&mut out, exact);
            }
            Err(error) => out.extend([1, *error as u8]),
        }
        put(&mut out, approx);
    }
    graphite_ui::shared::save(HISTORY, &out);
}

pub fn load_history() -> Vec<Entry> {
    let entries = || {
        let data = librecalc_abi::store_get(HISTORY).ok()?;
        let mut reader = Reader(data.get(1..).filter(|_| data[0] == FORMAT)?);
        let mut history = Vec::new();
        while !reader.0.is_empty() {
            let expr = reader.text()?;
            let result = match reader.byte()? {
                0 => Ok(reader.text()?),
                1 => Err(reader.byte()? as usize),
                _ => return None,
            };
            history.push((expr, result, reader.text()?));
        }
        Some(history)
    };
    entries().unwrap_or_default()
}
