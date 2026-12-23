// SPDX-License-Identifier: GPL-3.0-only
use alloc::{format, string::String, vec, vec::Vec};
use core::sync::atomic::{AtomicU32, Ordering::Relaxed};
use librecalc_abi::Error;
use n0120_hardware::keyboard::Key;

pub const INFO: u8 = 0x01;
pub const SCAN: u8 = 0x02;
pub const JOIN: u8 = 0x03;
const DISCOVER_BROWSER: u8 = 0x06;
const OPEN: u8 = 0x11;
const SEND: u8 = 0x12;
const RECEIVE: u8 = 0x13;
const CLOSE: u8 = 0x14;
const MAX_DATA: usize = 4096;
// A large photograph in PNG can exceed the calculator’s available contiguous heap.
const MAX_MESSAGE: usize = 192 * 1024;

pub fn wait((start, end): (u64, u64)) -> Result<(), &'static str> {
    let now = librecalc_abi::uptime().unwrap_or(0);
    if now >= end {
        return Err("browser.timed_out");
    }
    if now > start + 20_000 {
        let keys = librecalc_abi::wait_event(0, 1_000).unwrap_or(0);
        if Key::Home.is_pressed(keys) {
            let _ = librecalc_abi::exit(0);
        }
    }
    Ok(())
}

pub fn deadline(seconds: u64) -> (u64, u64) {
    let now = librecalc_abi::uptime().unwrap_or(0);
    (now, now + seconds * 1_000_000)
}

pub static RESENT: AtomicU32 = AtomicU32::new(0);

fn crc32(data: &[u8]) -> u32 {
    !data.iter().fold(!0, |crc, &byte| {
        (0..8).fold(crc ^ u32::from(byte), |crc, _| {
            crc >> 1 ^ 0xEDB8_8320 & (crc & 1).wrapping_neg()
        })
    })
}

pub fn request(command: u8, handle: u8, data: &[u8]) -> Result<Vec<u8>, &'static str> {
    let mut message = Vec::from(*b"LCNT");
    message.extend([command, handle]);
    message.extend((data.len() as u32).to_le_bytes());
    message.extend_from_slice(data);
    let deadline = deadline(15);
    let unplugged = |_| "browser.no_adapter";
    while librecalc_abi::usb_read(&mut [0; 64]).is_ok_and(|read| read > 0) {}
    for attempt in 0..4 {
        if attempt > 0 {
            RESENT.fetch_add(1, Relaxed);
            message = Vec::from(*b"LCNT\x05\0\0\0\0\0");
        }
        let mut sent = 0;
        while sent < message.len() {
            match librecalc_abi::usb_write(&message[sent..]) {
                Ok(length) => sent += length as usize,
                Err(Error::EAGAIN) => wait(deadline).map_err(unplugged)?,
                Err(_) => return Err("browser.no_adapter"),
            }
        }
        let mut reply = Vec::new();
        loop {
            if reply.len() >= 9 {
                let length = u32::from_le_bytes([reply[5], reply[6], reply[7], reply[8]]) as usize;
                if !reply.starts_with(b"LCNT") {
                    return Err("browser.no_adapter");
                }
                if reply.len() >= 13 + length {
                    let crc =
                        u32::from_le_bytes(reply[9 + length..13 + length].try_into().unwrap());
                    if crc32(&reply[4..9 + length]) != crc {
                        break;
                    }
                    return match reply[4] {
                        0 => Ok(reply[9..9 + length].to_vec()),
                        2 => Err("browser.no_wifi"),
                        6 => Err("browser.closed"),
                        _ => Err("browser.cant_connect"),
                    };
                }
            }
            let length = reply.len();
            reply.resize(length + librecalc_abi::USB_BLOCK_SIZE, 0);
            match librecalc_abi::usb_read(&mut reply[length..]) {
                Ok(read) => reply.truncate(length + read as usize),
                Err(Error::EAGAIN) => {
                    reply.truncate(length);
                    wait(deadline).map_err(unplugged)?;
                }
                Err(_) => return Err("browser.no_adapter"),
            }
        }
    }
    Err("browser.no_adapter")
}

// Older adapters (including the ESP32) reject this optional command. Never send
// stored manual credentials to an automatically advertised endpoint.
pub fn discover_browser() -> Option<String> {
    let data = request(DISCOVER_BROWSER, 0, &[]).ok()?;
    let address = core::str::from_utf8(&data).ok()?;
    valid_server_address(address).then(|| String::from(address))
}

fn valid_server_address(address: &str) -> bool {
    if address.len() > 256
        || address
            .bytes()
            .any(|byte| byte.is_ascii_whitespace() || byte.is_ascii_control())
    {
        return false;
    }
    let Some((scheme, rest)) = address.split_once("://") else {
        return false;
    };
    matches!(scheme, "ws" | "wss") && !rest.split(['/', '?']).next().unwrap_or("").is_empty()
}

const BASE64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn base64(data: &[u8]) -> String {
    let mut text = String::new();
    for chunk in data.chunks(3) {
        let bits = (0..3).fold(0, |bits, index| {
            bits << 8 | u32::from(chunk.get(index).copied().unwrap_or(0))
        });
        for index in 0..4 {
            text.push(match index <= chunk.len() {
                true => char::from(BASE64[(bits >> (18 - 6 * index) & 63) as usize]),
                false => '=',
            });
        }
    }
    text
}

pub fn unbase64(data: &mut [u8]) -> usize {
    let (mut bits, mut count, mut length) = (0u32, 0, 0);
    for index in 0..data.len() {
        let value = match data[index] {
            digit @ b'A'..=b'Z' => digit - b'A',
            digit @ b'a'..=b'z' => digit - b'a' + 26,
            digit @ b'0'..=b'9' => digit + 4,
            b'+' => 62,
            b'/' => 63,
            _ => continue,
        };
        (bits, count) = (bits << 6 | u32::from(value), count + 6);
        if count >= 8 {
            count -= 8;
            data[length] = (bits >> count) as u8;
            length += 1;
        }
    }
    length
}

pub struct Socket {
    handle: u8,
    received: Vec<u8>,
    message: Vec<u8>,
    incoming: Option<(bool, usize)>,
}

impl Socket {
    pub fn open(address: &str, login: &str) -> Result<Socket, &'static str> {
        let (secure, rest) = match address.split_once("://") {
            Some((scheme, rest)) => (scheme != "ws", rest),
            None => (true, address),
        };
        let (host, path) = rest.split_at(rest.find(['/', '?']).unwrap_or(rest.len()));
        let login = match login {
            "" => String::new(),
            _ => format!("Authorization: Basic {}\r\n", base64(login.as_bytes())),
        };
        let (name, port) = match host.rsplit_once(':') {
            Some((name, port)) => (name, port.parse().map_err(|_| "browser.bad_server")?),
            None => (host, if secure { 443u16 } else { 80 }),
        };
        let mut data = vec![u8::from(secure)];
        data.extend(port.to_le_bytes());
        data.extend(name.bytes());
        let handle = *request(OPEN, 0, &data)?
            .first()
            .ok_or("browser.cant_connect")?;
        let mut socket = Socket {
            handle,
            received: Vec::new(),
            message: Vec::new(),
            incoming: None,
        };
        let slash = if path.starts_with('/') { "" } else { "/" };
        let head = format!(
            "GET {slash}{path} HTTP/1.1\r\nHost: {name}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\
             Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n{login}\r\n"
        );
        socket.write(head.as_bytes())?;
        let deadline = deadline(10);
        loop {
            if let Some(end) = socket
                .received
                .windows(4)
                .position(|end| end == b"\r\n\r\n")
            {
                let status = socket.received.get(9..12).unwrap_or(b"");
                let accepted = status == b"101";
                let refused = status == b"401" || status == b"403";
                socket.received.drain(..end + 4);
                return match (accepted, refused) {
                    (true, _) => Ok(socket),
                    (_, true) => Err("browser.login_refused"),
                    _ => Err("browser.not_chromium"),
                };
            }
            if !socket.fill()? {
                wait(deadline)?;
            }
        }
    }

    fn write(&mut self, data: &[u8]) -> Result<(), &'static str> {
        data.chunks(MAX_DATA)
            .try_for_each(|chunk| request(SEND, self.handle, chunk).map(|_| ()))
    }
    fn fill(&mut self) -> Result<bool, &'static str> {
        let data = request(RECEIVE, self.handle, &(MAX_DATA as u16).to_le_bytes())?;
        self.received.extend_from_slice(&data);
        Ok(!data.is_empty())
    }

    fn frame(&mut self, opcode: u8, data: &[u8]) -> Result<(), &'static str> {
        let mask = (librecalc_abi::uptime().unwrap_or(0) as u32).to_le_bytes();
        let mut frame = vec![opcode];
        match data.len() {
            length @ 0..126 => frame.push(0x80 | length as u8),
            length @ 126..65536 => {
                frame.push(0x80 | 126);
                frame.extend((length as u16).to_be_bytes());
            }
            length => {
                frame.push(0x80 | 127);
                frame.extend((length as u64).to_be_bytes());
            }
        }
        frame.extend(mask);
        frame.extend(
            data.iter()
                .enumerate()
                .map(|(index, byte)| byte ^ mask[index % 4]),
        );
        self.write(&frame)
    }

    pub fn send(&mut self, text: &str) -> Result<(), &'static str> {
        self.frame(0x81, text.as_bytes())
    }
    pub fn busy(&self) -> bool {
        !self.received.is_empty() || self.incoming.is_some()
    }
    pub fn receive(&mut self, previous: &mut Vec<u8>) -> Result<Option<Vec<u8>>, &'static str> {
        let mut read = false;
        loop {
            if let Some((final_frame, remaining)) = self.incoming {
                let count = remaining.min(self.received.len());
                self.message.extend_from_slice(&self.received[..count]);
                self.received.drain(..count);
                self.incoming = (count < remaining).then_some((final_frame, remaining - count));
                if count == remaining {
                    if final_frame {
                        return Ok(Some(core::mem::take(&mut self.message)));
                    }
                    continue;
                }
            } else if self.received.len() >= 2 {
                let first = self.received[0];
                let short = self.received[1] & 127;
                let header = match short {
                    126 => 4,
                    127 => 10,
                    _ => 2,
                };
                if self.received.len() >= header {
                    let length = match header {
                        4 => u64::from(u16::from_be_bytes(self.received[2..4].try_into().unwrap())),
                        10 => u64::from_be_bytes(self.received[2..10].try_into().unwrap()),
                        _ => u64::from(short),
                    };
                    if length > MAX_MESSAGE as u64 {
                        return Err("browser.frame_too_large");
                    }
                    let length = length as usize;
                    match first & 15 {
                        0..=2 => {
                            if self.message.len() + length > MAX_MESSAGE {
                                return Err("browser.frame_too_large");
                            }
                            if self.message.try_reserve_exact(length).is_err() {
                                *previous = Vec::new();
                                self.message
                                    .try_reserve_exact(length)
                                    .map_err(|_| "browser.frame_too_large")?;
                            }
                            self.received.drain(..header);
                            self.incoming = Some((first & 0x80 != 0, length));
                            continue;
                        }
                        8 => return Err("browser.closed"),
                        _ if length > 125 => return Err("browser.not_chromium"),
                        opcode if self.received.len() >= header + length => {
                            let payload: Vec<u8> = self
                                .received
                                .drain(..header + length)
                                .skip(header)
                                .collect();
                            if opcode == 9 {
                                self.frame(0x8A, &payload)?;
                            }
                            continue;
                        }
                        _ => {}
                    }
                }
            }
            if read || !self.fill()? {
                return Ok(None);
            }
            read = true;
        }
    }
}

impl Drop for Socket {
    fn drop(&mut self) {
        let _ = request(CLOSE, self.handle, &[]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::mem::ManuallyDrop;

    fn socket(bytes: Vec<u8>) -> ManuallyDrop<Socket> {
        // No USB handle is open in this test, so skip the socket's CLOSE syscall.
        ManuallyDrop::new(Socket {
            handle: 0,
            received: bytes,
            message: Vec::new(),
            incoming: None,
        })
    }

    #[test]
    fn validates_discovered_server_address() {
        assert!(valid_server_address("ws://127.0.0.1:9222/"));
        assert!(valid_server_address("wss://example.org/chromium?token=abc"));
        for invalid in [
            "",
            "ws://",
            "ws://?token=foo",
            "https://example.org",
            "ws://foo\r\nHeader: bad",
            "ws://foo bar",
        ] {
            assert!(!valid_server_address(invalid));
        }
    }

    #[test]
    fn receives_fragmented_and_extended_frames() {
        let mut bytes = vec![0x01, 3, b'a', b'b', b'c', 0x80, 3, b'd', b'e', b'f'];
        bytes.extend_from_slice(&[0x81, 127]);
        bytes.extend_from_slice(&65536u64.to_be_bytes());
        bytes.resize(bytes.len() + 65536, b'x');
        let mut socket = socket(bytes);
        assert_eq!(
            socket.receive(&mut Vec::new()),
            Ok(Some(b"abcdef".to_vec()))
        );
        assert_eq!(socket.receive(&mut Vec::new()), Ok(Some(vec![b'x'; 65536])));
        assert!(!socket.busy());
    }

    #[test]
    fn rejects_oversized_frame_before_allocating() {
        let mut bytes = vec![0x81, 127];
        bytes.extend_from_slice(&((MAX_MESSAGE + 1) as u64).to_be_bytes());
        let mut socket = socket(bytes);
        assert_eq!(
            socket.receive(&mut Vec::new()),
            Err("browser.frame_too_large")
        );
        assert!(socket.message.is_empty());
    }
}
