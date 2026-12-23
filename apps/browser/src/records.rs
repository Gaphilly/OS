// SPDX-License-Identifier: GPL-3.0-only
use alloc::{format, string::String, vec::Vec};
const BOOKMARKS: &[u8] = b"browser/bookmarks";
const HISTORY_INDEX: &[u8] = b"browser/history_index";
const MAX_BOOKMARKS: usize = 64;
const MAX_HISTORY: u32 = 128;
const MAX_URL: usize = 400;
const MAX_TITLE: usize = 64;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub title: String,
    pub url: String,
}
impl Entry {
    pub fn new(title: &str, url: &str) -> Option<Self> {
        if !(url.starts_with("http://") || url.starts_with("https://")) || url.len() > MAX_URL {
            return None;
        }
        let mut end = title.len().min(MAX_TITLE);
        while !title.is_char_boundary(end) {
            end -= 1;
        }
        Some(Self {
            title: String::from(&title[..end]),
            url: String::from(url),
        })
    }
    fn encode(&self, out: &mut Vec<u8>) {
        out.push(self.title.len() as u8);
        out.extend((self.url.len() as u16).to_le_bytes());
        out.extend(self.title.as_bytes());
        out.extend(self.url.as_bytes());
    }
    fn decode(bytes: &mut &[u8]) -> Option<Self> {
        let title = *bytes.first()? as usize;
        let url = u16::from_le_bytes(bytes.get(1..3)?.try_into().ok()?) as usize;
        if title > MAX_TITLE || url > MAX_URL {
            return None;
        }
        let entry = Self::new(
            core::str::from_utf8(bytes.get(3..3 + title)?).ok()?,
            core::str::from_utf8(bytes.get(3 + title..3 + title + url)?).ok()?,
        )?;
        *bytes = bytes.get(3 + title + url..)?;
        Some(entry)
    }
}
pub fn bookmarks() -> Vec<Entry> {
    let mut bytes = librecalc_abi::store_get(BOOKMARKS).unwrap_or(b"");
    let mut entries = Vec::new();
    while entries.len() < MAX_BOOKMARKS {
        let Some(entry) = Entry::decode(&mut bytes) else {
            break;
        };
        entries.push(entry);
    }
    entries
}
pub fn save_bookmarks(entries: &[Entry]) -> bool {
    let mut bytes = Vec::new();
    for entry in entries.iter().take(MAX_BOOKMARKS) {
        entry.encode(&mut bytes);
    }
    librecalc_abi::store_set(BOOKMARKS, &bytes).is_ok()
}
pub fn add_bookmark(title: &str, url: &str) -> bool {
    if let Some(entry) = Entry::new(title, url) {
        let mut entries = bookmarks();
        entries.retain(|old| old.url != entry.url);
        entries.insert(0, entry);
        save_bookmarks(&entries)
    } else {
        false
    }
}
fn index() -> u32 {
    librecalc_abi::store_get(HISTORY_INDEX)
        .ok()
        .and_then(|b| b.try_into().ok())
        .map(u32::from_le_bytes)
        .unwrap_or(0)
}
fn key(index: u32) -> String {
    format!("browser/history/{:03}", index % MAX_HISTORY)
}
pub fn record(title: &str, url: &str) {
    let Some(entry) = Entry::new(title, url) else {
        return;
    };
    let index = index();
    let mut bytes = Vec::new();
    entry.encode(&mut bytes);
    if index > 0 {
        let previous = key(index - 1);
        if let Some(old) = librecalc_abi::store_get(previous.as_bytes())
            .ok()
            .and_then(|mut bytes| Entry::decode(&mut bytes))
        {
            if old.url == url {
                if old.title != entry.title && !entry.title.is_empty() {
                    let _ = librecalc_abi::store_set(previous.as_bytes(), &bytes);
                }
                return;
            }
        }
    }
    if librecalc_abi::store_set(key(index).as_bytes(), &bytes).is_ok() {
        let _ = librecalc_abi::store_set(HISTORY_INDEX, &index.saturating_add(1).to_le_bytes());
    }
}
pub fn last_url() -> Option<String> {
    let index = index().checked_sub(1)?;
    let mut bytes = librecalc_abi::store_get(key(index).as_bytes()).ok()?;
    Some(Entry::decode(&mut bytes)?.url)
}
pub fn history() -> Vec<Entry> {
    let index = index();
    (index.saturating_sub(MAX_HISTORY)..index)
        .rev()
        .filter_map(|slot| {
            let mut bytes = librecalc_abi::store_get(key(slot).as_bytes()).ok()?;
            Entry::decode(&mut bytes)
        })
        .collect()
}
pub fn clear_history() {
    for slot in 0..MAX_HISTORY {
        let _ = librecalc_abi::store_del(key(slot).as_bytes());
    }
    let _ = librecalc_abi::store_del(HISTORY_INDEX);
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn record_round_trip_and_utf8_bounds() {
        let entry = Entry::new(&"é".repeat(40), "https://example.org/").unwrap();
        assert_eq!(entry.title.len(), 64);
        let mut bytes = Vec::new();
        entry.encode(&mut bytes);
        assert_eq!(Entry::decode(&mut bytes.as_slice()), Some(entry));
        assert!(Entry::new("secret", "data:text/plain,secret").is_none());
    }
}
