// SPDX-License-Identifier: GPL-3.0-only
// A web browser: Chromium runs on a server (browserless) and streams the page as JPEG frames,
// through the ESP32 Wi-Fi adapter; the calculator draws them and sends back clicks and keys.
#![no_std]

extern crate alloc;

mod jpeg;
mod net;
mod png;
mod pointer;
mod records;
mod stream;

use alloc::{format, string::String, vec::Vec};
use graphite_ui::{Align, Font, Icon};
use librecalc_i18n::Lang;
use n0120_hardware::{
    Rect,
    keyboard::{InputMode, Key},
};

librecalc_abi::app!("apps.browser", main, graphite_ui::app_icon(Icon::Globe, 0));

const HOST: &[u8] = b"browser/host";
const AUTO_SERVER: &[u8] = b"browser/auto_server";
const USER: &[u8] = b"browser/user";
const PASSWORD: &[u8] = b"browser/password";
const QUALITY: &[u8] = b"browser/quality";
const MOBILE: &[u8] = b"browser/mobile";
const SUPERSAMPLE: &[u8] = b"browser/supersample";
const PRIVATE: &[u8] = b"browser/private";
const STATS: &[u8] = b"browser/stats";
const MAX_TABS: usize = 4;
fn enabled(key: &[u8], default: bool) -> bool {
    librecalc_abi::store_get(key)
        .ok()
        .and_then(|value| value.first())
        .map_or(default, |value| *value != 0)
}
fn save_flag(key: &[u8], value: bool) {
    let _ = librecalc_abi::store_set(key, &[u8::from(value)]);
}
fn now() -> u64 {
    librecalc_abi::uptime().unwrap_or(0)
}
const START: &str = "https://www.google.com/";
/// Below the status bar, from the first row of the kit's 6-row strips that the bar doesn't touch.
const PAGE: Rect = Rect {
    x: 0,
    y: 24,
    width: 320,
    height: 216,
};
/// The widths in CSS pixels that pages are laid out at, SHIFT with + and − going through them:
/// Chromium shrinks the page to the screen's 320.
const WIDTHS: [i16; 5] = [320, 480, 640, 960, 1280];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Quality {
    Fast,
    Balanced,
    Sharp,
    Lossless,
    Auto,
}

impl Quality {
    const ALL: [Self; 5] = [
        Self::Fast,
        Self::Balanced,
        Self::Sharp,
        Self::Lossless,
        Self::Auto,
    ];

    fn stored() -> Self {
        librecalc_abi::store_get(QUALITY)
            .ok()
            .and_then(|bytes| Self::ALL.get(usize::from(*bytes.first()?)))
            .copied()
            .unwrap_or(Self::Auto)
    }

    fn label(self) -> &'static str {
        match self {
            Self::Fast => "browser.quality_fast",
            Self::Balanced => "browser.quality_balanced",
            Self::Sharp => "browser.quality_sharp",
            Self::Lossless => "browser.quality_lossless",
            Self::Auto => "browser.quality_auto",
        }
    }

    fn params(self) -> String {
        match self {
            Self::Lossless => String::from(r#"{"format":"png"}"#),
            _ => format!(
                r#"{{"format":"jpeg","quality":{}}}"#,
                match self {
                    Self::Fast => 60,
                    Self::Balanced | Self::Auto => 85,
                    _ => 100,
                }
            ),
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Fast => "fast",
            Self::Balanced => "balanced",
            Self::Sharp => "sharp",
            Self::Lossless => "lossless",
            Self::Auto => "auto",
        }
    }
    fn stream(self) -> String {
        let mut params = self.params();
        params.pop();
        params += &format!(
            r#","maxWidth":{},"maxHeight":{}}}"#,
            PAGE.width, PAGE.height
        );
        params
    }
}

fn draw_frame(data: &[u8], pointer: &mut pointer::Pointer) -> Option<()> {
    // Composite the pointer into each decoded strip before its LCD write, so the
    // cursor never disappears during a full-page repaint.
    let paint = |rect, pixels: &mut [u16]| {
        pointer.composite(rect, pixels);
        let _ = librecalc_abi::display_push_rect(rect, pixels);
    };
    if data.starts_with(b"\x89PNG") {
        png::draw(data, PAGE, paint)
    } else {
        jpeg::draw(data, PAGE, paint)
    }
}

#[derive(Clone)]
struct Tab {
    target: String,
    session: String,
    title: String,
    url: String,
    width: i16,
    mobile: bool,
}

#[derive(Default)]
struct Stats {
    last: u64,
    interval: u64,
    bytes: usize,
    peak_bytes: usize,
    transfer: u64,
    decode: u64,
    dirty: usize,
    lossy: bool,
    receive_start: u64,
    input: u64,
    response: u64,
}
impl Stats {
    fn painted(&mut self, start: u64, size: usize, dirty: usize, lossy: bool) {
        let end = now();
        let interval = end.saturating_sub(self.last);
        self.interval = if self.last == 0 || interval > 1_000_000 {
            0
        } else if self.interval == 0 {
            interval
        } else {
            (self.interval * 3 + interval) / 4
        };
        self.last = end;
        self.transfer = start.saturating_sub(self.receive_start);
        self.decode = end.saturating_sub(start);
        self.bytes = size;
        self.peak_bytes = self.peak_bytes.max(size);
        self.dirty = dirty;
        self.lossy = lossy;
        if self.input != 0 {
            self.response = end.saturating_sub(self.input);
            self.input = 0;
        }
    }
    fn fps(&self) -> u64 {
        if self.interval == 0 || now().saturating_sub(self.last) > 1_000_000 {
            0
        } else {
            1_000_000 / self.interval
        }
    }
    fn rate(&self) -> u64 {
        if self.transfer == 0 {
            0
        } else {
            self.bytes as u64 * 1_000_000 / self.transfer / 1024
        }
    }
}

struct Browser {
    socket: net::Socket,
    detected_server: bool,
    session: String,
    target: String,
    id: u32,
    title: String,
    url: String,
    loading: bool,
    quality: Quality,
    capture: Option<u32>,
    title_request: Option<u32>,
    /// The last frame, to draw the page again after a menu.
    frame: Vec<u8>,
    /// The width the page is laid out at, one of `WIDTHS`.
    width: i16,
    mobile: bool,
    supersample: bool,
    private: bool,
    enhanced: bool,
    paused: bool,
    epoch: u32,
    base: u32,
    agent: String,
    tabs: Vec<Tab>,
    active_tab: usize,
    stats: Stats,
    overlay: bool,
    effective_quality: Quality,
    last_input: u64,
}

impl Browser {
    fn connect(url: &str) -> Result<Browser, &'static str> {
        let host = stored(HOST);
        let user = stored(USER);
        let password = stored(PASSWORD);
        if enabled(AUTO_SERVER, true) {
            if let Some(detected) = net::discover_browser() {
                match Self::connect_to(url, &detected, "", "", true) {
                    Ok(browser) => return Ok(browser),
                    Err(why) if host.is_empty() || (host == detected && user.is_empty()) => {
                        return Err(why);
                    }
                    Err(_) => {} // Try the saved manual server next.
                }
            }
        }
        Self::connect_to(url, &host, &user, &password, false)
    }

    fn connect_to(
        url: &str,
        host: &str,
        user: &str,
        password: &str,
        detected_server: bool,
    ) -> Result<Browser, &'static str> {
        if host.is_empty() {
            return Err("browser.no_server");
        }
        let login = if user.is_empty() {
            String::new()
        } else {
            format!("{user}:{password}")
        };
        let separator = if host.contains('?') { '&' } else { '?' };
        let launch = "%7B%22args%22%3A%5B%22--window-size%3D320%2C216%22%5D%7D";
        let address = format!("{host}{separator}timeout=3600000&launch={launch}");
        let socket = net::Socket::open(&address, &login)?;
        let mobile = enabled(MOBILE, true);
        let private = enabled(PRIVATE, false);
        let quality = Quality::stored();
        let width = if mobile { WIDTHS[0] } else { WIDTHS[2] };
        let mut browser = Browser {
            socket,
            detected_server,
            session: String::new(),
            target: String::new(),
            id: 0,
            title: String::new(),
            url: String::from(url),
            loading: true,
            quality,
            capture: None,
            title_request: None,
            frame: Vec::new(),
            width,
            mobile,
            supersample: enabled(SUPERSAMPLE, true),
            private,
            enhanced: false,
            paused: true,
            epoch: 0,
            base: 0,
            agent: String::new(),
            tabs: Vec::new(),
            active_tab: 0,
            stats: Stats::default(),
            overlay: enabled(STATS, false),
            effective_quality: Quality::Balanced,
            last_input: 0,
        };
        browser.root("LibreCalc.getCapabilities", "{}")?;
        let response = browser.response()?;
        browser.enhanced = json(&response, &["result", "version"]) == Some("1");
        if browser.enhanced {
            browser.root(
                "LibreCalc.openSession",
                &format!(r#"{{"private":{private}}}"#),
            )?;
            let result = browser.response()?;
            if json(&result, &["result", "version"]) != Some("1") {
                return Err("browser.cant_connect");
            }
        }
        browser.root("Browser.getVersion", "{}")?;
        let response = browser.response()?;
        browser.agent =
            unescape(json(&response, &["result", "userAgent"]).ok_or("browser.not_chromium")?)
                .replace("HeadlessChrome", "Chrome");
        browser.root("Target.setDiscoverTargets", r#"{"discover":true}"#)?;
        let target = browser.find(|message| {
            json(message, &["method"]) == Some("Target.targetCreated")
                && json(message, &["params", "targetInfo", "type"]) == Some("page")
        })?;
        browser.target = String::from(
            json(&target, &["params", "targetInfo", "targetId"]).ok_or("browser.not_chromium")?,
        );
        browser.attach()?;
        browser.tabs.push(browser.snapshot());
        browser.configure_tab()?;
        browser.go(url)?;
        Ok(browser)
    }

    fn find(&mut self, test: impl Fn(&str) -> bool) -> Result<String, &'static str> {
        let deadline = net::deadline(15);
        loop {
            net::wait(deadline)?;
            if let Some(message) = self.socket.receive(&mut self.frame)? {
                if let Ok(text) = core::str::from_utf8(&message) {
                    if test(text) {
                        return Ok(String::from(text));
                    }
                }
            }
        }
    }
    fn response(&mut self) -> Result<String, &'static str> {
        let id = self.id;
        self.find(|text| json(text, &["id"]).and_then(|id| id.parse().ok()) == Some(id))
    }
    fn root(&mut self, method: &str, params: &str) -> Result<(), &'static str> {
        self.id += 1;
        self.socket.send(&format!(
            r#"{{"id":{},"method":"{method}","params":{params}}}"#,
            self.id
        ))
    }
    fn call(&mut self, method: &str, params: &str) -> Result<(), &'static str> {
        self.id += 1;
        self.socket.send(&format!(
            r#"{{"id":{},"sessionId":"{}","method":"{method}","params":{params}}}"#,
            self.id, self.session
        ))
    }
    fn attach(&mut self) -> Result<(), &'static str> {
        self.root(
            "Target.attachToTarget",
            &format!(r#"{{"targetId":{},"flatten":true}}"#, quote(&self.target)),
        )?;
        let response = self.response()?;
        self.session =
            String::from(json(&response, &["result", "sessionId"]).ok_or("browser.not_chromium")?);
        Ok(())
    }
    fn snapshot(&self) -> Tab {
        Tab {
            target: self.target.clone(),
            session: self.session.clone(),
            title: self.title.clone(),
            url: self.url.clone(),
            width: self.width,
            mobile: self.mobile,
        }
    }
    fn save_tab(&mut self) {
        self.tabs[self.active_tab] = self.snapshot();
    }
    fn configure_tab(&mut self) -> Result<(), &'static str> {
        self.call("Page.enable", "{}")?;
        self.call("Page.bringToFront", "{}")?;
        self.metrics()?;
        self.start_stream()
    }
    fn capture_params(&self, quality: Quality) -> String {
        let mut params = quality.params();
        if self.supersample {
            params.pop();
            let height = i32::from(self.width) * i32::from(PAGE.height) / 320;
            params += &format!(
                r#","clip":{{"x":0,"y":0,"width":{},"height":{height},"scale":0.5}}}}"#,
                self.width
            );
        }
        params
    }
    fn start_stream(&mut self) -> Result<(), &'static str> {
        self.paused = false;
        if self.enhanced {
            self.epoch = self.epoch.wrapping_add(1).max(1);
            self.base = 0;
            self.frame = Vec::new();
            self.call(
                "LibreCalc.configureStream",
                &format!(
                    r#"{{"epoch":{},"quality":"{}","supersampling":{}}}"#,
                    self.epoch,
                    self.quality.name(),
                    self.supersample
                ),
            )
        } else {
            self.effective_quality = if self.quality == Quality::Auto {
                Quality::Balanced
            } else {
                self.quality
            };
            self.call("Page.startScreencast", &self.effective_quality.stream())?;
            self.call(
                "Page.captureScreenshot",
                &self.capture_params(self.effective_quality),
            )?;
            self.capture = Some(self.id);
            Ok(())
        }
    }
    fn stop_stream(&mut self) -> Result<(), &'static str> {
        if self.paused {
            return Ok(());
        }
        self.paused = true;
        if self.enhanced {
            self.call("LibreCalc.pauseStream", "{}")
        } else {
            self.call("Page.stopScreencast", "{}")
        }
    }
    fn set_quality(&mut self, quality: Quality) -> Result<(), &'static str> {
        if self.quality != quality {
            self.stop_stream()?;
            self.quality = quality;
            self.start_stream()?;
        }
        Ok(())
    }
    fn refresh(&mut self) -> Result<(), &'static str> {
        if self.enhanced {
            self.base = 0;
            self.call(
                "LibreCalc.requestKeyframe",
                &format!(r#"{{"epoch":{}}}"#, self.epoch),
            )?;
        }
        Ok(())
    }
    fn activity(&mut self, active: bool) -> Result<(), &'static str> {
        if active {
            self.last_input = now();
            self.stats.input = self.last_input;
        }
        if !self.enhanced && self.quality == Quality::Auto {
            let target = if now().saturating_sub(self.last_input) < 250_000 {
                Quality::Fast
            } else {
                Quality::Sharp
            };
            if target != self.effective_quality {
                self.stop_stream()?;
                self.effective_quality = target;
                self.call("Page.startScreencast", &target.stream())?;
                self.paused = false;
                self.call("Page.captureScreenshot", &self.capture_params(target))?;
                self.capture = Some(self.id);
            }
        }
        Ok(())
    }
    fn switch_tab(&mut self, index: usize) -> Result<(), &'static str> {
        if index == self.active_tab {
            return Ok(());
        }
        self.stop_stream()?;
        self.save_tab();
        self.active_tab = index;
        self.load_tab()
    }
    fn load_tab(&mut self) -> Result<(), &'static str> {
        let tab = self.tabs[self.active_tab].clone();
        self.target = tab.target;
        self.session = tab.session;
        self.title = tab.title;
        self.url = tab.url;
        self.width = tab.width;
        self.mobile = tab.mobile;
        self.loading = true;
        self.frame = Vec::new();
        self.capture = None;
        self.title_request = None;
        if self.session.is_empty() {
            self.attach()?;
        }
        self.configure_tab()?;
        self.save_tab();
        Ok(())
    }
    fn new_tab(&mut self, url: &str) -> Result<(), &'static str> {
        if self.tabs.len() >= MAX_TABS {
            return Ok(());
        }
        self.stop_stream()?;
        self.save_tab();
        self.root("Target.createTarget", r#"{"url":"about:blank"}"#)?;
        let response = self.response()?;
        let target =
            String::from(json(&response, &["result", "targetId"]).ok_or("browser.not_chromium")?);
        let mobile = enabled(MOBILE, true);
        self.tabs.push(Tab {
            target,
            session: String::new(),
            title: String::new(),
            url: String::from(url),
            width: if mobile { 320 } else { 640 },
            mobile,
        });
        self.active_tab = self.tabs.len() - 1;
        self.load_tab()?;
        self.go(url)
    }
    fn close_tab(&mut self, index: usize) -> Result<(), &'static str> {
        if self.tabs.len() == 1 {
            return self.go(START);
        }
        let active = index == self.active_tab;
        if active {
            self.stop_stream()?;
        }
        let target = self.tabs.remove(index).target;
        self.root(
            "Target.closeTarget",
            &format!(r#"{{"targetId":{}}}"#, quote(&target)),
        )?;
        if index < self.active_tab {
            self.active_tab -= 1;
        }
        if active {
            self.active_tab = self.active_tab.min(self.tabs.len() - 1);
            self.load_tab()?;
        }
        Ok(())
    }
    fn go(&mut self, url: &str) -> Result<(), &'static str> {
        self.call("Page.navigate", &format!(r#"{{"url":{}}}"#, quote(url)))
    }

    /// Lays the page out `width` CSS pixels wide, which Chromium shrinks to the screen.
    fn metrics(&mut self) -> Result<(), &'static str> {
        let width = self.width;
        let height = i32::from(width) * i32::from(PAGE.height) / 320;
        let scale = 320.0 / f32::from(width) * if self.supersample { 2.0 } else { 1.0 };
        let mobile = self.mobile;
        let agent = if mobile {
            let version = self
                .agent
                .split("Chrome/")
                .nth(1)
                .and_then(|value| value.split(' ').next())
                .unwrap_or("130.0.0.0");
            format!(
                "Mozilla/5.0 (Linux; Android 10; K) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/{version} Mobile Safari/537.36"
            )
        } else {
            self.agent.clone()
        };
        self.call(
            "Emulation.setUserAgentOverride",
            &format!(r#"{{"userAgent":{}}}"#, quote(&agent)),
        )?;
        let metrics = format!(
            r#"{{"width":{width},"height":{height},"deviceScaleFactor":{scale},"mobile":{mobile}}}"#
        );
        self.call("Emulation.setDeviceMetricsOverride", &metrics)
    }
    fn zoom(&mut self, width: i16) -> Result<(), &'static str> {
        self.width = width;
        self.metrics()?;
        self.refresh()
    }
    fn toggle_mobile(&mut self) -> Result<(), &'static str> {
        self.mobile = !self.mobile;
        self.width = if self.mobile { 320 } else { 640 };
        save_flag(MOBILE, self.mobile);
        self.stop_stream()?;
        self.metrics()?;
        self.start_stream()?;
        self.call("Page.reload", "{}")
    }
    /// A length on the screen in the page's CSS pixels.
    fn css(&self, pixels: i16) -> i32 {
        i32::from(pixels) * i32::from(self.width) / 320
    }

    fn mouse(&mut self, kind: &str, (x, y): (i16, i16), more: &str) -> Result<(), &'static str> {
        let (x, y) = (self.css(x), self.css(y - PAGE.y));
        let event = format!(r#"{{"type":"{kind}","x":{x},"y":{y}{more}}}"#);
        self.call("Input.dispatchMouseEvent", &event)
    }

    /// Presses and releases `key`, which types `text` (escaped for JSON) if any.
    fn press(&mut self, key: &str, code: u32, text: &str) -> Result<(), &'static str> {
        let down = if text.is_empty() {
            "rawKeyDown"
        } else {
            "keyDown"
        };
        let event = |kind| {
            format!(
                r#"{{"type":"{kind}","key":"{key}","code":"{key}","windowsVirtualKeyCode":{code},"text":"{text}"}}"#
            )
        };
        self.call("Input.dispatchKeyEvent", &event(down))?;
        self.call("Input.dispatchKeyEvent", &event("keyUp"))
    }
}

/// A value from the store, as text.
fn stored(key: &[u8]) -> String {
    let value = librecalc_abi::store_get(key).unwrap_or(b"");
    String::from(core::str::from_utf8(value).unwrap_or(""))
}

/// The value at `path` in a JSON message: a string's text without its quotes, still escaped, or
/// any other value as written. Chromium writes JSON without spaces.
fn json<'a>(text: &'a str, path: &[&str]) -> Option<&'a str> {
    let bytes = text.as_bytes();
    // Where the value that starts at `at` ends.
    let end = |mut at: usize| {
        let (mut depth, mut string) = (0, false);
        while let Some(&byte) = bytes.get(at) {
            match (byte, string) {
                (b'\\', true) => at += 1,
                (b'"', true) if depth == 0 => return at + 1,
                (b'"', _) => string = !string,
                (b'{' | b'[', false) => depth += 1,
                (b'}' | b']' | b',', false) if depth == 0 => return at,
                (b'}' | b']', false) if depth == 1 => return at + 1,
                (b'}' | b']', false) => depth -= 1,
                _ => {}
            }
            at += 1;
        }
        at
    };
    let mut at = 0;
    for key in path {
        if bytes.get(at) != Some(&b'{') {
            return None;
        }
        at += 1;
        loop {
            if bytes.get(at) != Some(&b'"') {
                return None;
            }
            let name = end(at);
            let value = name + 1;
            if text.get(at + 1..name - 1) == Some(key) {
                at = value;
                break;
            }
            at = end(value) + 1;
            if bytes.get(at - 1) != Some(&b',') {
                return None;
            }
        }
    }
    let value = text.get(at..end(at))?;
    Some(
        value
            .strip_prefix('"')
            .and_then(|value| value.strip_suffix('"'))
            .unwrap_or(value),
    )
}

fn unescape(text: &str) -> String {
    let mut out = String::new();
    let mut characters = text.chars();
    while let Some(character) = characters.next() {
        out.push(match (character, character == '\\') {
            (_, false) => character,
            _ => match characters.next() {
                Some('u') => {
                    let code: String = characters.by_ref().take(4).collect();
                    let code = u32::from_str_radix(&code, 16).unwrap_or(0);
                    char::from_u32(code).unwrap_or('?')
                }
                Some('n' | 't' | 'r') => ' ',
                Some(escaped) => escaped,
                None => break,
            },
        });
    }
    out
}

/// `text` as a JSON string.
fn quote(text: &str) -> String {
    let mut quoted = String::from("\"");
    for character in text.chars() {
        match character {
            '"' | '\\' => quoted.extend(['\\', character]),
            _ if u32::from(character) < 0x20 => {
                quoted += &format!("\\u{:04x}", u32::from(character))
            }
            _ => quoted.push(character),
        }
    }
    quoted + "\""
}

fn address(text: &str) -> String {
    let text = text.trim();
    if text.contains("://") || text.contains('.') && !text.contains(' ') {
        let scheme = if text.contains("://") { "" } else { "https://" };
        return format!("{scheme}{text}");
    }
    let mut query = String::new();
    for byte in text.bytes() {
        match byte {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'.' | b'_' => query.push(byte.into()),
            b' ' => query.push('+'),
            _ => query += &format!("%{byte:02X}"),
        }
    }
    format!("https://www.google.com/search?q={query}")
}

fn busy<T>(message: &str, work: impl FnOnce() -> T) -> T {
    let (mut work, mut done, mut frames) = (Some(work), None, 0);
    graphite_ui::run(|ui| {
        ui.status_bar(Lang::current().t("apps.browser"));
        let secondary = ui.theme.secondary;
        ui.column().grow(1).align(Align::Center).show(|ui| {
            ui.spacer();
            ui.text(message).color(secondary);
            ui.spacer();
        });
        frames += 1;
        match work.take_if(|_| frames > 1) {
            Some(work) => {
                done = Some(work());
                ui.exit(0);
            }
            None => ui.repaint_after(0),
        }
    });
    done.unwrap()
}

fn browse(browser: &mut Browser, back: bool) -> Result<(), &'static str> {
    let mut pointer = pointer::Pointer::new((160, PAGE.y + 100));
    let (mut wheel, mut frames, mut result) = (false, 0, None);
    graphite_ui::run(|ui| {
        let loading = if browser.loading { "..." } else { "" };
        let resent = match net::RESENT.load(core::sync::atomic::Ordering::Relaxed) {
            0 => String::new(),
            resent => format!(" (USB {resent})"),
        };
        let status = if browser.overlay {
            format!(
                "{} FPS {}K {}ms{}",
                browser.stats.fps(),
                browser.stats.bytes / 1024,
                browser.stats.decode / 1000,
                resent
            )
        } else {
            format!("{}{loading}{resent}", browser.title)
        };
        ui.status_bar(&status);
        frames += 1;
        if frames == 1 {
            if back {
                ui.transition(false);
            }
            if browser.paused {
                if let Err(why) = browser.start_stream() {
                    result = Some(Err(why));
                    ui.exit(0);
                    return;
                }
            }
            ui.repaint_after(0);
            return;
        }
        if frames == 2 {
            let _ = librecalc_abi::display_fill_rect(PAGE, 0xFFFF);
            pointer.show();
            let _ = draw_frame(&browser.frame, &mut pointer);
        }
        let mut text = String::new();
        while let Some(typed) = ui.typed(InputMode::Text) {
            text.push_str(typed);
        }
        if ui.take(Key::Toolbox) {
            result = Some(browser.stop_stream());
            ui.exit(0);
            return;
        }
        let shift = ui.held(Key::ShiftOn);
        let keys = [
            Key::Back,
            Key::OK,
            Key::EXE,
            Key::Backspace,
            Key::Plus,
            Key::Minus,
        ];
        let [back, ok, exe, backspace, plus, minus] = keys.map(|key| ui.take(key));
        let arrows = [Key::Left, Key::Right, Key::Up, Key::Down].map(|key| ui.take(key));
        let repeats = ui.repeats();
        let outcome = (|| -> Result<bool, &'static str> {
            browser.activity(
                !text.is_empty()
                    || back
                    || ok
                    || exe
                    || backspace
                    || plus
                    || minus
                    || arrows.contains(&true),
            )?;
            if !text.is_empty() {
                browser.call(
                    "Input.insertText",
                    &format!(r#"{{"text":{}}}"#, quote(&text)),
                )?;
            }
            if back {
                browser.call("Runtime.evaluate", r#"{"expression":"history.back()"}"#)?;
            }
            if ok {
                for kind in ["mousePressed", "mouseReleased"] {
                    browser.mouse(kind, pointer.position, r#","button":"left","clickCount":1"#)?;
                }
            }
            if exe {
                browser.press("Enter", 13, "\\r")?;
            }
            if backspace {
                browser.press("Backspace", 8, "")?;
            }
            for (pressed, step) in [(plus, -1), (minus, 1)] {
                let index = WIDTHS.iter().position(|&width| width == browser.width);
                let next = index.map_or(2, |index| index as isize + step);
                if pressed && (0..WIDTHS.len() as isize).contains(&next) {
                    browser.zoom(WIDTHS[next as usize])?;
                }
            }
            let step = 4 + 4 * repeats.min(4) as i16;
            if repeats == 0 && arrows.contains(&true) {
                wheel = shift;
            }
            let directions = [(-1, 0), (1, 0), (0, -1), (0, 1)];
            for (_, (x, y)) in arrows.into_iter().zip(directions).filter(|arrow| arrow.0) {
                let (scroll, to) = match wheel {
                    true => ((x * 120, y * 120), pointer.position),
                    false => {
                        let to = (pointer.position.0 + x * step, pointer.position.1 + y * step);
                        let inside = (to.0.clamp(0, 319), to.1.clamp(PAGE.y, 239));
                        ((4 * (to.0 - inside.0), 4 * (to.1 - inside.1)), inside)
                    }
                };
                if scroll != (0, 0) {
                    let (x, y) = (browser.css(scroll.0), browser.css(scroll.1));
                    let delta = format!(r#","deltaX":{x},"deltaY":{y}"#);
                    browser.mouse("mouseWheel", to, &delta)?;
                }
                if to != pointer.position {
                    pointer.move_to(to);
                    browser.mouse("mouseMoved", pointer.position, "")?;
                }
            }
            if !browser.socket.busy() {
                browser.stats.receive_start = now();
            }
            let message = browser.socket.receive(&mut browser.frame)?;
            let busy = message.is_some() || browser.socket.busy();
            let Some(mut message) = message else {
                return Ok(busy);
            };
            let received_size = message.len();
            let decode_start = now();
            if message.starts_with(b"LCF1") {
                if let Some(frame) = stream::Frame::parse(&message) {
                    if frame.epoch != browser.epoch {
                        return Ok(busy);
                    }
                    if frame.base == 0 || frame.base == browser.base && browser.base != 0 {
                        let drawn = frame.draw(&message, PAGE, |rect, pixels| {
                            pointer.composite(rect, pixels);
                            let _ = librecalc_abi::display_push_rect(rect, pixels);
                        });
                        if let Some(dirty) = drawn {
                            browser.base = frame.sequence;
                            browser.stats.painted(
                                decode_start,
                                received_size,
                                dirty,
                                frame.is_jpeg(&message),
                            );
                            browser.call(
                                "LibreCalc.ackFrame",
                                &format!(
                                    r#"{{"epoch":{},"sequence":{}}}"#,
                                    frame.epoch, frame.sequence
                                ),
                            )?;
                            return Ok(busy);
                        }
                    }
                }
                browser.refresh()?;
                return Ok(busy);
            }
            let text = core::str::from_utf8(&message).unwrap_or("");
            let target = Some(browser.target.as_str());
            if browser.title_request.is_some()
                && json(text, &["id"]).and_then(|id| id.parse::<u32>().ok())
                    == browser.title_request
            {
                browser.title_request = None;
                if let Some(title) = json(text, &["result", "result", "value"]) {
                    let title = unescape(title);
                    if !title.is_empty() {
                        browser.title = title;
                        browser.save_tab();
                    }
                    if !browser.private {
                        records::record(&browser.title, &browser.url);
                    }
                }
                return Ok(busy);
            }
            if browser.capture.is_some()
                && json(text, &["id"]).and_then(|id| id.parse::<u32>().ok()) == browser.capture
            {
                browser.capture = None;
                if let Some(data) = json(text, &["result", "data"]) {
                    let start = data.as_ptr() as usize - text.as_ptr() as usize;
                    let end = start + data.len();
                    let length = net::unbase64(&mut message[start..end]);
                    message.copy_within(start..start + length, 0);
                    message.truncate(length);
                    browser.frame = message;
                    draw_frame(&browser.frame, &mut pointer).ok_or("browser.frame_too_large")?;
                    browser.stats.painted(
                        decode_start,
                        received_size,
                        90,
                        browser.frame.starts_with(b"\xff\xd8"),
                    );
                }
                return Ok(busy);
            }
            match json(text, &["method"]) {
                Some("Page.screencastFrame") => {
                    let ack = format!(
                        r#"{{"sessionId":{}}}"#,
                        json(text, &["params", "sessionId"]).unwrap_or("0")
                    );
                    if let Some(session) = json(text, &["sessionId"]) {
                        if session != browser.session {
                            browser.id += 1;
                            browser.socket.send(&format!(r#"{{"id":{},"sessionId":{},"method":"Page.screencastFrameAck","params":{ack}}}"#, browser.id, quote(session)))?;
                            return Ok(busy);
                        }
                    }
                    let data = json(text, &["params", "data"]).ok_or("browser.not_chromium")?;
                    let start = data.as_ptr() as usize - text.as_ptr() as usize;
                    let end = start + data.len();
                    let length = net::unbase64(&mut message[start..end]);
                    message.copy_within(start..start + length, 0);
                    message.truncate(length);
                    browser.frame = message;
                    draw_frame(&browser.frame, &mut pointer).ok_or("browser.frame_too_large")?;
                    browser.stats.painted(
                        decode_start,
                        received_size,
                        90,
                        browser.frame.starts_with(b"\xff\xd8"),
                    );
                    browser.call("Page.screencastFrameAck", &ack)?;
                }
                Some("Target.targetCreated")
                    if json(text, &["params", "targetInfo", "type"]) == Some("page") =>
                {
                    let id = json(text, &["params", "targetInfo", "targetId"]).unwrap_or("");
                    if !id.is_empty() && !browser.tabs.iter().any(|tab| tab.target == id) {
                        if browser.tabs.len() >= MAX_TABS {
                            browser.root(
                                "Target.closeTarget",
                                &format!(r#"{{"targetId":{}}}"#, quote(id)),
                            )?;
                        } else {
                            let url = unescape(
                                json(text, &["params", "targetInfo", "url"])
                                    .unwrap_or("about:blank"),
                            );
                            let title = unescape(
                                json(text, &["params", "targetInfo", "title"]).unwrap_or(""),
                            );
                            let mobile = browser.mobile;
                            browser.tabs.push(Tab {
                                target: String::from(id),
                                session: String::new(),
                                title,
                                url,
                                width: if mobile { 320 } else { 640 },
                                mobile,
                            });
                            if json(text, &["params", "targetInfo", "openerId"]) == target {
                                browser.switch_tab(browser.tabs.len() - 1)?;
                                let _ = librecalc_abi::display_fill_rect(PAGE, 0xffff);
                                pointer.show();
                            }
                        }
                    }
                }
                Some("Target.targetInfoChanged") => {
                    let id = json(text, &["params", "targetInfo", "targetId"]).unwrap_or("");
                    let info = |field| {
                        unescape(json(text, &["params", "targetInfo", field]).unwrap_or(""))
                    };
                    if id == browser.target {
                        let url = info("url");
                        let title = info("title");
                        if url != browser.url && !browser.private {
                            records::record(&title, &url);
                        }
                        browser.url = url;
                        browser.title = title;
                        browser.save_tab();
                    } else if let Some(tab) = browser.tabs.iter_mut().find(|tab| tab.target == id) {
                        tab.title = info("title");
                        tab.url = info("url");
                    }
                }
                Some("Target.targetDestroyed") => {
                    let id = json(text, &["params", "targetId"]).unwrap_or("");
                    if let Some(index) = browser.tabs.iter().position(|tab| tab.target == id) {
                        let active = index == browser.active_tab;
                        browser.tabs.remove(index);
                        if browser.tabs.is_empty() {
                            return Err("browser.closed");
                        }
                        if index < browser.active_tab {
                            browser.active_tab -= 1;
                        }
                        if active {
                            let _ = browser.stop_stream();
                            browser.active_tab = browser.active_tab.min(browser.tabs.len() - 1);
                            browser.load_tab()?;
                            let _ = librecalc_abi::display_fill_rect(PAGE, 0xffff);
                            pointer.show();
                        }
                    }
                }
                Some("Page.loadEventFired")
                    if json(text, &["sessionId"]) == Some(browser.session.as_str()) =>
                {
                    browser.loading = false;
                    browser.call(
                        "Runtime.evaluate",
                        r#"{"expression":"document.title","returnByValue":true}"#,
                    )?;
                    browser.title_request = Some(browser.id);
                }
                Some(event @ ("Page.frameStartedLoading" | "Page.frameStoppedLoading"))
                    if json(text, &["params", "frameId"]) == target =>
                {
                    browser.loading = event == "Page.frameStartedLoading";
                    if !browser.loading && !browser.private {
                        records::record(&browser.title, &browser.url);
                    }
                }
                Some("Target.detachedFromTarget") => {
                    let detached = json(text, &["params", "sessionId"]).unwrap_or("");
                    if let Some(tab) = browser.tabs.iter_mut().find(|tab| tab.session == detached) {
                        tab.session.clear();
                    }
                    // Target destruction follows a page-initiated close; handle it there.
                }
                Some("Inspector.detached")
                    if json(text, &["sessionId"]) == Some(browser.session.as_str()) =>
                {
                    return Err("browser.closed");
                }
                _ => {}
            }
            Ok(busy)
        })();
        match outcome {
            Ok(busy) => ui.repaint_after(if busy { 0 } else { 30 }),
            Err(why) => {
                result = Some(Err(why));
                ui.exit(0);
            }
        }
    });
    result.unwrap_or(Ok(()))
}

fn online(seconds: u64) -> Result<String, &'static str> {
    let deadline = net::deadline(seconds);
    loop {
        let info = net::request(net::INFO, 0, &[])?;
        match info.get(1) {
            Some(2) => return Ok(String::from_utf8_lossy(info.get(7..).unwrap_or(&[])).into()),
            Some(1) if librecalc_abi::uptime().unwrap_or(0) < deadline.1 => {
                // A quarter of a second, in which HOME still leaves the app.
                let now = librecalc_abi::uptime().unwrap_or(0);
                while net::wait((now, now + 250_000)).is_ok() {}
            }
            _ => return Err("browser.no_wifi"),
        }
    }
}

fn fields(title: &str, fields: &mut [(&str, String)]) -> bool {
    let mut done = None;
    graphite_ui::run(|ui| {
        if ui.take(Key::Back) {
            done = Some(false);
        }
        if ui.take(Key::EXE) || ui.take(Key::OK) {
            done = Some(true);
        }
        ui.status_bar(title);
        let secondary = ui.theme.secondary;
        ui.column().grow(1).padding(10, 6).gap(6).show(|ui| {
            for (label, value) in fields.iter_mut() {
                ui.text(label).font(Font::Small).color(secondary);
                ui.text_field("", value).on_change(|next| *value = next);
            }
        });
        if done.is_some() {
            ui.exit(0);
        }
    });
    done == Some(true)
}

fn wifi() -> bool {
    let s = Lang::current();
    let (mut networks, mut problem) = (Vec::<(bool, String)>::new(), None);
    match busy(s.t("browser.scanning"), || net::request(net::SCAN, 0, &[])) {
        Ok(list) => {
            let mut rest = &list[..];
            while let [_, secured, length, more @ ..] = rest {
                let name = String::from_utf8_lossy(more.get(..usize::from(*length)).unwrap_or(&[]));
                if !name.is_empty() && !networks.iter().any(|(_, seen)| *seen == name) {
                    networks.push((*secured != 0, name.into()));
                }
                rest = more.get(usize::from(*length)..).unwrap_or(&[]);
            }
        }
        Err(why) => problem = Some(why),
    }
    loop {
        let mut picked = None;
        let mut back = false;
        graphite_ui::run(|ui| {
            back |= ui.take(Key::Back);
            ui.status_bar(s.t("browser.wifi"));
            let secondary = ui.theme.secondary;
            ui.column()
                .scroll()
                .grow(1)
                .padding(10, 6)
                .gap(6)
                .show(|ui| {
                    if let Some(problem) = problem {
                        ui.text(s.t(problem)).color(secondary);
                    }
                    for (index, (secured, name)) in networks.iter().enumerate() {
                        let icon = if *secured { Icon::Lock } else { Icon::Wifi };
                        ui.list_row(icon, name, "")
                            .on_click(|| picked = Some(index));
                    }
                });
            if back || picked.is_some() {
                ui.exit(0);
            }
        });
        let Some((secured, name)) = picked.map(|index| &networks[index]) else {
            return false;
        };
        let mut password = [(s.t("browser.password"), String::new())];
        if *secured && !fields(name, &mut password) {
            continue;
        }
        let mut join = Vec::from(name.as_bytes());
        join.push(0);
        join.extend(password[0].1.bytes());
        let joining = s.t("browser.joining").replace("{name}", name);
        match busy(&joining, || {
            net::request(net::JOIN, 0, &join).and_then(|_| online(20))
        }) {
            Ok(_) => return true,
            Err(_) => problem = Some("browser.join_failed"),
        }
    }
}

fn pick(title: &str, items: &[(&str, &str)]) -> Option<usize> {
    let mut selected = None;
    graphite_ui::run(|ui| {
        if ui.take(Key::Back) || ui.take(Key::Toolbox) {
            ui.exit(0);
        }
        ui.status_bar(title);
        ui.column()
            .scroll()
            .grow(1)
            .padding(10, 6)
            .gap(6)
            .show(|ui| {
                for (index, (label, detail)) in items.iter().enumerate() {
                    if ui.list_row(Icon::CircleDashed, label, detail).clicked {
                        selected = Some(index);
                        ui.exit(0);
                    }
                }
            });
    });
    selected
}
fn library(browser: &mut Browser, history: bool) -> Result<(), &'static str> {
    let s = Lang::current();
    let mut entries = if history {
        records::history()
    } else {
        records::bookmarks()
    };
    const PAGE_ENTRIES: usize = 12;
    let mut offset = 0;
    loop {
        let end = (offset + PAGE_ENTRIES).min(entries.len());
        let mut rows: Vec<(&str, &str)> = entries[offset..end]
            .iter()
            .map(|entry| {
                (
                    if entry.title.is_empty() {
                        entry.url.as_str()
                    } else {
                        entry.title.as_str()
                    },
                    "",
                )
            })
            .collect();
        rows.insert(
            0,
            (
                s.t(if history {
                    "browser.clear_history"
                } else {
                    "browser.add_bookmark"
                }),
                "",
            ),
        );
        let previous = (offset > 0).then_some(rows.len());
        if previous.is_some() {
            rows.push((s.t("browser.previous_page"), ""));
        }
        let next = (end < entries.len()).then_some(rows.len());
        if next.is_some() {
            rows.push((s.t("browser.next_page"), ""));
        }
        let Some(choice) = pick(
            s.t(if history {
                "browser.history"
            } else {
                "browser.bookmarks"
            }),
            &rows,
        ) else {
            return Ok(());
        };
        if Some(choice) == previous {
            offset -= PAGE_ENTRIES;
            continue;
        }
        if Some(choice) == next {
            offset += PAGE_ENTRIES;
            continue;
        }
        if choice == 0 {
            if history {
                if pick(
                    s.t("browser.clear_history"),
                    &[
                        (s.t("browser.cancel"), ""),
                        (s.t("browser.clear_history"), ""),
                    ],
                ) == Some(1)
                {
                    records::clear_history();
                    entries.clear();
                    offset = 0;
                }
            } else {
                if !records::add_bookmark(&browser.title, &browser.url) {
                    let _ = pick(s.t("browser.bookmark_failed"), &[(s.t("browser.ok"), "")]);
                }
                entries = records::bookmarks();
                offset = 0;
            }
            continue;
        }
        let index = offset + choice - 1;
        if history {
            return browser.go(&entries[index].url);
        }
        let options = [
            (s.t("browser.open"), ""),
            (s.t("browser.rename"), ""),
            (s.t("browser.delete"), ""),
        ];
        match pick(&entries[index].title, &options) {
            Some(0) => return browser.go(&entries[index].url),
            Some(1) => {
                let mut value = [(s.t("browser.rename"), entries[index].title.clone())];
                if fields(s.t("browser.rename"), &mut value) {
                    if let Some(entry) = records::Entry::new(&value[0].1, &entries[index].url) {
                        entries[index] = entry;
                        if !records::save_bookmarks(&entries) {
                            let _ =
                                pick(s.t("browser.bookmark_failed"), &[(s.t("browser.ok"), "")]);
                            entries = records::bookmarks();
                        }
                    }
                }
            }
            Some(2) => {
                entries.remove(index);
                if !records::save_bookmarks(&entries) {
                    let _ = pick(s.t("browser.bookmark_failed"), &[(s.t("browser.ok"), "")]);
                    entries = records::bookmarks();
                }
                if offset >= entries.len() {
                    offset = offset.saturating_sub(PAGE_ENTRIES);
                }
            }
            _ => {}
        }
    }
}
fn tabs(browser: &mut Browser) -> Result<(), &'static str> {
    let s = Lang::current();
    browser.save_tab();
    let mut rows: Vec<(&str, &str)> = browser
        .tabs
        .iter()
        .enumerate()
        .map(|(index, tab)| {
            (
                if tab.title.is_empty() {
                    tab.url.as_str()
                } else {
                    tab.title.as_str()
                },
                if index == browser.active_tab {
                    "▶"
                } else {
                    ""
                },
            )
        })
        .collect();
    if browser.tabs.len() < MAX_TABS {
        rows.push((s.t("browser.new_tab"), ""));
    }
    let Some(index) = pick(s.t("browser.tabs"), &rows) else {
        return Ok(());
    };
    if index == browser.tabs.len() {
        return browser.new_tab(START);
    }
    match pick(
        rows[index].0,
        &[(s.t("browser.open"), ""), (s.t("browser.close_tab"), "")],
    ) {
        Some(0) => browser.switch_tab(index),
        Some(1) => browser.close_tab(index),
        _ => Ok(()),
    }
}
fn performance(browser: &mut Browser) {
    let s = Lang::current();
    let stats = &browser.stats;
    let fps = format!("{} FPS", stats.fps());
    let bytes = format!("{} B", stats.bytes);
    let peak = format!("{} B", stats.peak_bytes);
    let rate = format!("{} KiB/s", stats.rate());
    let transfer = format!("{} ms", stats.transfer / 1000);
    let decode = format!("{} ms", stats.decode / 1000);
    let input = format!("{} ms", stats.response / 1000);
    let dirty = format!("{}%", stats.dirty * 100 / 90);
    let resent = format!(
        "{}",
        net::RESENT.load(core::sync::atomic::Ordering::Relaxed)
    );
    let choices = [
        (
            s.t("browser.overlay"),
            if browser.overlay { "ON" } else { "OFF" },
        ),
        ("FPS", fps.as_str()),
        (s.t("browser.frame_bytes"), bytes.as_str()),
        (s.t("browser.peak_frame"), peak.as_str()),
        (s.t("browser.rate"), rate.as_str()),
        (s.t("browser.transfer"), transfer.as_str()),
        (s.t("browser.decode"), decode.as_str()),
        (s.t("browser.input_latency"), input.as_str()),
        (s.t("browser.changed"), dirty.as_str()),
        (
            s.t("browser.quality"),
            if stats.lossy {
                "JPEG"
            } else if browser.enhanced {
                "RGB565"
            } else {
                "PNG"
            },
        ),
        ("USB", resent.as_str()),
    ];
    if pick(s.t("browser.performance"), &choices) == Some(0) {
        browser.overlay = !browser.overlay;
        save_flag(STATS, browser.overlay);
    }
}

#[derive(Clone, Copy)]
enum Action {
    Close,
    Connect,
    Address,
    Forward,
    Reload,
    Quality,
    Tabs,
    Bookmarks,
    History,
    Mobile,
    Supersample,
    Private,
    Performance,
    ClearData,
    Wifi,
    Server,
}

fn main() -> u32 {
    let mut url = if enabled(PRIVATE, false) {
        String::from(START)
    } else {
        records::last_url().unwrap_or_else(|| String::from(START))
    };
    let mut browser: Option<Browser> = None;
    let mut problem = None;
    let mut network = String::new();
    // Whether the page comes back from the menu, rather than appearing after connecting.
    let mut back = false;
    loop {
        let s = Lang::current();
        if browser.is_none() && problem.is_none() {
            let connected = busy(s.t("browser.connecting"), || {
                online(10).and_then(|name| {
                    network = name;
                    Browser::connect(&url)
                })
            });
            match connected {
                Ok(open) => (browser, back) = (Some(open), false),
                Err(why) => problem = Some(why),
            }
        }
        if let Some(open) = browser.as_mut()
            && let Err(why) = browse(open, back)
        {
            url.clone_from(&open.url);
            problem = Some(why);
        }
        if problem.is_some() {
            browser = None;
        }
        let host = stored(HOST);
        let quality = Quality::stored();
        let mut action = Action::Close;
        back = true;
        graphite_ui::run(|ui| {
            if ui.take(Key::Back) || ui.take(Key::Toolbox) {
                ui.exit(0);
            }
            ui.status_bar(s.t("apps.browser"));
            let secondary = ui.theme.secondary;
            ui.column()
                .scroll()
                .grow(1)
                .padding(10, 6)
                .gap(6)
                .show(|ui| {
                    if let Some(problem) = problem {
                        ui.text(s.t(problem)).color(secondary);
                    }
                    let rows: &[(Icon, &str, Action)] = match browser {
                        Some(_) => &[
                            (Icon::Globe, "browser.address", Action::Address),
                            (Icon::ArrowRight, "browser.forward", Action::Forward),
                            (Icon::RotateCw, "browser.reload", Action::Reload),
                            (Icon::Folder, "browser.tabs", Action::Tabs),
                            (Icon::Globe, "browser.bookmarks", Action::Bookmarks),
                            (Icon::Clock, "browser.history", Action::History),
                            (Icon::Settings, "browser.mobile", Action::Mobile),
                            (Icon::Settings, "browser.supersample", Action::Supersample),
                            (Icon::Settings, "browser.performance", Action::Performance),
                        ],
                        None => &[(Icon::Globe, "browser.connect", Action::Connect)],
                    };
                    let image = (Icon::Settings, "browser.quality", Action::Quality);
                    let wifi = (Icon::Wifi, "browser.wifi", Action::Wifi);
                    let privacy = (Icon::Lock, "browser.private", Action::Private);
                    let clear = (Icon::Settings, "browser.clear_data", Action::ClearData);
                    let server = (Icon::Server, "browser.server", Action::Server);
                    for &(icon, label, choice) in rows
                        .iter()
                        .chain([&image, &privacy, &clear, &wifi, &server])
                    {
                        let value = match choice {
                            Action::Quality => s.t(quality.label()),
                            Action::Mobile => {
                                if browser.as_ref().is_some_and(|open| open.mobile) {
                                    s.t("browser.mobile")
                                } else {
                                    s.t("browser.desktop")
                                }
                            }
                            Action::Supersample => {
                                if enabled(SUPERSAMPLE, true) {
                                    "2x"
                                } else {
                                    "1x"
                                }
                            }
                            Action::Private => {
                                if enabled(PRIVATE, false) {
                                    "ON"
                                } else {
                                    "OFF"
                                }
                            }
                            Action::Wifi => network.as_str(),
                            Action::Server => {
                                if browser.as_ref().is_some_and(|open| open.detected_server) {
                                    s.t("browser.detected_server")
                                } else if host.is_empty() && enabled(AUTO_SERVER, true) {
                                    s.t("browser.automatic_server")
                                } else {
                                    host.as_str()
                                }
                            }
                            _ => "",
                        };
                        if ui.list_row(icon, s.t(label), value).clicked {
                            action = choice;
                            ui.exit(0);
                        }
                    }
                });
        });
        let result = match (action, browser.as_mut()) {
            (Action::Close, None) => {
                let _ = librecalc_abi::exit(0);
                Ok(())
            }
            (Action::Address, Some(open)) => {
                let mut text = [(s.t("browser.search"), String::new())];
                match fields(s.t("browser.address"), &mut text) {
                    true => open.go(&address(&text[0].1)),
                    false => Ok(()),
                }
            }
            (Action::Forward, Some(open)) => {
                open.call("Runtime.evaluate", r#"{"expression":"history.forward()"}"#)
            }
            (Action::Reload, Some(open)) => open.call("Page.reload", "{}"),
            (Action::Tabs, Some(open)) => tabs(open),
            (Action::Bookmarks, Some(open)) => library(open, false),
            (Action::History, Some(open)) => library(open, true),
            (Action::Mobile, Some(open)) => open.toggle_mobile(),
            (Action::Supersample, Some(open)) => {
                open.supersample = !open.supersample;
                save_flag(SUPERSAMPLE, open.supersample);
                open.stop_stream()
                    .and_then(|_| open.metrics())
                    .and_then(|_| open.start_stream())
            }
            (Action::Private, _) => {
                save_flag(PRIVATE, !enabled(PRIVATE, false));
                url = String::from(START);
                Err("")
            }
            (Action::Performance, Some(open)) => {
                performance(open);
                Ok(())
            }
            (Action::ClearData, open) => {
                if pick(
                    s.t("browser.clear_data"),
                    &[(s.t("browser.cancel"), ""), (s.t("browser.clear_data"), "")],
                ) == Some(1)
                {
                    records::clear_history();
                    if let Some(open) = open {
                        if open.enhanced {
                            let _ = open.root("LibreCalc.clearProfile", "{}");
                            let _ = open.response();
                        } else {
                            let _ = open.call("Network.clearBrowserCookies", "{}");
                            let _ = open.call("Network.clearBrowserCache", "{}");
                        }
                    }
                    url = String::from(START);
                    Err("")
                } else {
                    Ok(())
                }
            }
            (Action::Quality, open) => {
                let mut selected = None;
                graphite_ui::run(|ui| {
                    if ui.take(Key::Back) {
                        ui.exit(0);
                    }
                    ui.status_bar(s.t("browser.quality"));
                    ui.column().grow(1).padding(10, 6).gap(6).show(|ui| {
                        for (index, mode) in Quality::ALL.into_iter().enumerate() {
                            let detail = if mode == quality { "▶" } else { "" };
                            if ui
                                .list_row(Icon::CircleDashed, s.t(mode.label()), detail)
                                .clicked
                            {
                                selected = Some((index, mode));
                                ui.exit(0);
                            }
                        }
                    });
                });
                if let Some((index, mode)) = selected {
                    let _ = librecalc_abi::store_set(QUALITY, &[index as u8]);
                    open.map_or(Ok(()), |browser| browser.set_quality(mode))
                } else {
                    Ok(())
                }
            }
            (Action::Wifi, _) if wifi() => Err(""),
            (Action::Server, open) => {
                let automatic = enabled(AUTO_SERVER, true);
                let choices = [
                    (
                        s.t("browser.automatic_server"),
                        if automatic { "▶" } else { "" },
                    ),
                    (s.t("browser.manual_server"), ""),
                    (s.t("browser.manual_only"), if automatic { "" } else { "▶" }),
                ];
                match pick(s.t("browser.server"), &choices) {
                    Some(0) => {
                        save_flag(AUTO_SERVER, true);
                        if let Some(open) = open {
                            url.clone_from(&open.url);
                        }
                        Err("")
                    }
                    Some(choice @ (1 | 2)) => {
                        let mut server = [
                            (s.t("browser.host"), host),
                            (s.t("browser.user"), stored(USER)),
                            (s.t("browser.password"), stored(PASSWORD)),
                        ];
                        if fields(s.t("browser.manual_server"), &mut server) {
                            for (key, (_, value)) in [HOST, USER, PASSWORD].into_iter().zip(&server)
                            {
                                let _ = librecalc_abi::store_set(key, value.trim().as_bytes());
                            }
                            if choice == 2 {
                                save_flag(AUTO_SERVER, false);
                            }
                            if let Some(open) = open {
                                url.clone_from(&open.url);
                            }
                            Err("")
                        } else {
                            Ok(())
                        }
                    }
                    _ => Ok(()),
                }
            }
            (Action::Connect, _) => Err(""),
            _ => Ok(()),
        };
        // Reconnect after a new network or server, and show why a command failed.
        if let Err(why) = result {
            browser = None;
            problem = (!why.is_empty()).then_some(why);
        }
    }
}
