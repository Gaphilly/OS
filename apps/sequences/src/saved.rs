// SPDX-License-Identifier: GPL-3.0-only

use crate::engine::{Definition, Kind};
use alloc::{string::String, vec, vec::Vec};

const KEY: &[u8] = b"sequences/state";
const FORMAT: u8 = 1;

pub struct Saved {
    pub definitions: [Definition; 3],
    pub end: i64,
}

fn put(out: &mut Vec<u8>, text: &str) {
    let text = &text.as_bytes()[..text.len().min(u16::MAX as usize)];
    out.extend_from_slice(&(text.len() as u16).to_le_bytes());
    out.extend_from_slice(text);
}

struct Reader<'a>(&'a [u8]);

impl Reader<'_> {
    fn bytes<const N: usize>(&mut self) -> Option<[u8; N]> {
        let bytes = self.0.get(..N)?.try_into().ok()?;
        self.0 = &self.0[N..];
        Some(bytes)
    }

    fn text(&mut self) -> Option<String> {
        let length = u16::from_le_bytes(self.bytes()?) as usize;
        let text = self.0.get(..length)?;
        self.0 = &self.0[length..];
        String::from_utf8(text.into()).ok()
    }
}

pub fn save(saved: &Saved) {
    let mut out = vec![FORMAT];
    for definition in &saved.definitions {
        out.push(definition.kind as u8);
        out.extend_from_slice(&(definition.start as i32).to_le_bytes());
        put(&mut out, &definition.expr);
        definition
            .initial
            .iter()
            .for_each(|text| put(&mut out, text));
    }
    out.extend_from_slice(&(saved.end as i32).to_le_bytes());
    graphite_ui::shared::save(KEY, &out);
}

pub fn load() -> Option<Saved> {
    let data = librecalc_abi::store_get(KEY).ok()?;
    let mut reader = Reader(data.get(1..).filter(|_| data[0] == FORMAT)?);
    let mut definitions: [Definition; 3] = Default::default();
    for definition in &mut definitions {
        definition.kind = *Kind::ALL.get(usize::from(reader.bytes::<1>()?[0]))?;
        definition.start = i32::from_le_bytes(reader.bytes()?).into();
        definition.expr = reader.text()?;
        definition.initial = [reader.text()?, reader.text()?];
    }
    let end = i32::from_le_bytes(reader.bytes()?).into();
    Some(Saved { definitions, end })
}
