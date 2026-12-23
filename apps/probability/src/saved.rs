// SPDX-License-Identifier: GPL-3.0-only

use crate::law::{Kind, Law};
use alloc::{string::String, vec, vec::Vec};

const KEY: &[u8] = b"probability/inputs";
const FORMAT: u8 = 1;

#[derive(Clone, PartialEq)]
pub struct Inputs {
    pub law: usize,
    pub parameters: Vec<[String; 2]>,
    pub kind: usize,
    pub a: String,
    pub b: String,
    pub p: String,
}

impl Default for Inputs {
    fn default() -> Self {
        let parameters = Law::ALL
            .iter()
            .map(|law| {
                let defaults = law.parameters();
                [0, 1].map(|index| defaults.get(index).map_or(String::new(), |p| p.2.into()))
            })
            .collect();
        Inputs {
            law: 0,
            parameters,
            kind: 0,
            a: String::new(),
            b: String::new(),
            p: "0.95".into(),
        }
    }
}

fn put(out: &mut Vec<u8>, text: &str) {
    let mut length = text.len().min(u8::MAX as usize);
    while !text.is_char_boundary(length) {
        length -= 1;
    }
    out.push(length as u8);
    out.extend_from_slice(&text.as_bytes()[..length]);
}

impl Inputs {
    pub fn load() -> Self {
        librecalc_abi::store_get(KEY)
            .ok()
            .and_then(Self::decode)
            .unwrap_or_default()
    }

    fn decode(data: &[u8]) -> Option<Self> {
        let (&[format, law, kind], mut rest) = data.split_first_chunk()?;
        if format != FORMAT || law as usize >= Law::ALL.len() || kind as usize >= Kind::ALL.len() {
            return None;
        }
        let mut text = || {
            let (&length, tail) = rest.split_first()?;
            let text = tail.get(..length as usize)?;
            rest = &tail[length as usize..];
            String::from_utf8(text.into()).ok()
        };
        let mut parameters = Vec::new();
        for _ in Law::ALL {
            parameters.push([text()?, text()?]);
        }
        let (a, b, p) = (text()?, text()?, text()?);
        Some(Inputs {
            law: law.into(),
            parameters,
            kind: kind.into(),
            a,
            b,
            p,
        })
    }

    pub fn save(&self) {
        let mut out = vec![FORMAT, self.law as u8, self.kind as u8];
        for text in self.parameters.iter().flatten() {
            put(&mut out, text);
        }
        for text in [&self.a, &self.b, &self.p] {
            put(&mut out, text);
        }
        graphite_ui::shared::save(KEY, &out);
    }
}
