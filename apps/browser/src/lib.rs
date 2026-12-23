// SPDX-License-Identifier: GPL-3.0-only
// A web browser: Chromium runs on a server (browserless) and streams the page as JPEG frames,
// through the ESP32 Wi-Fi adapter; the calculator draws them and sends back clicks and keys.
#![no_std]

extern crate alloc;

mod jpeg;
mod net;
mod png;

use alloc::{format, string::String, vec::Vec};
use graphite_ui::{Align, Font, Icon};
use librecalc_i18n::Lang;
use n0120_hardware::{
    Rect,
    keyboard::{InputMode, Key},
};

librecalc_abi::app!("apps.browser", main, graphite_ui::app_icon(Icon::Globe, 0));

const HOST: &[u8] = b"browser/host";
const USER: &[u8] = b"browser/user";
const PASSWORD: &[u8] = b"browser/password";
const QUALITY: &[u8] = b"browser/quality";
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
/// Links that would open a new tab open in this one.
const SAME_TAB: &str = "addEventListener('click',e=>{let a=e.target.closest&&e.target.\
                        closest('a[target]');if(a)a.target='_self'},true);open=u=>{location.href=u}";
const POINTER: [&[u8; 8]; 12] = [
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum Quality {
    Fast,
    Balanced,
    Sharp,
    Lossless,
}

impl Quality {
    const ALL: [Self; 4] = [Self::Fast, Self::Balanced, Self::Sharp, Self::Lossless];

    fn stored() -> Self {
        librecalc_abi::store_get(QUALITY)
            .ok()
            .and_then(|bytes| Self::ALL.get(usize::from(*bytes.first()?)))
            .copied()
            .unwrap_or(Self::Balanced)
    }

    fn label(self) -> &'static str {
        match self {
            Self::Fast => "browser.quality_fast",
            Self::Balanced => "browser.quality_balanced",
            Self::Sharp => "browser.quality_sharp",
            Self::Lossless => "browser.quality_lossless",
        }
    }

    fn params(self) -> String {
        match self {
            Self::Lossless => String::from(r#"{"format":"png"}"#),
            _ => format!(
                r#"{{"format":"jpeg","quality":{}}}"#,
                match self {
                    Self::Fast => 60,
                    Self::Balanced => 85,
                    _ => 100,
                }
            ),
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

fn draw_frame(data: &[u8]) -> Option<()> {
    if data.starts_with(b"\x89PNG") {
        png::draw(data, PAGE)
    } else {
        jpeg::draw(data, PAGE)
    }
}

struct Browser {
    socket: net::Socket,
    session: String,
    target: String,
    id: u32,
    title: String,
    url: String,
    loading: bool,
    quality: Quality,
    capture: Option<u32>,
    /// The last frame, to draw the page again after a menu.
    frame: Vec<u8>,
    /// The width the page is laid out at, one of `WIDTHS`.
    width: i16,
}

impl Browser {
    fn connect(url: &str) -> Result<Browser, &'static str> {
        /// The value at `path` in the first message that passes `test`.
        fn find(
            socket: &mut net::Socket,
            test: impl Fn(&str) -> bool,
            path: &[&str],
        ) -> Result<String, &'static str> {
            let deadline = net::deadline(10);
            loop {
                let Some(message) = socket.receive()? else {
                    net::wait(deadline)?;
                    continue;
                };
                let message = core::str::from_utf8(&message).unwrap_or("");
                if test(message) {
                    return json(message, path)
                        .map(String::from)
                        .ok_or("browser.not_chromium");
                }
            }
        }
        let (host, user) = (stored(HOST), stored(USER));
        if host.is_empty() {
            return Err("browser.no_server");
        }
        let login = match user.is_empty() {
            true => String::new(),
            false => format!("{user}:{}", stored(PASSWORD)),
        };
        // browserless closes sessions after its TIMEOUT unless they ask for longer, and starts the
        // browser with this window size when asked (`launch`, as JSON).
        let separator = if host.contains('?') { '&' } else { '?' };
        let launch = "%7B%22args%22%3A%5B%22--window-size%3D320%2C216%22%5D%7D";
        let address = format!("{host}{separator}timeout=3600000&launch={launch}");
        let mut socket = net::Socket::open(&address, &login)?;
        // The screencast shows the tab's whole window. Only the first tab's window has the size
        // the browser started with: tabs made over DevTools open at 800 × 600.
        socket
            .send(r#"{"id":1,"method":"Target.setDiscoverTargets","params":{"discover":true}}"#)?;
        let page = |message: &str| {
            json(message, &["method"]) == Some("Target.targetCreated")
                && json(message, &["params", "targetInfo", "type"]) == Some("page")
        };
        let target = find(&mut socket, page, &["params", "targetInfo", "targetId"])?;
        socket.send(&format!(
            r#"{{"id":2,"method":"Target.attachToTarget","params":{{"targetId":"{target}","flatten":true}}}}"#
        ))?;
        let attached = |message: &str| json(message, &["id"]) == Some("2");
        let session = find(&mut socket, attached, &["result", "sessionId"])?;
        socket.send(r#"{"id":3,"method":"Browser.getVersion"}"#)?;
        let version = |message: &str| json(message, &["id"]) == Some("3");
        let agent = find(&mut socket, version, &["result", "userAgent"])?;
        let mut browser = Browser {
            socket,
            session,
            target,
            id: 3,
            title: String::new(),
            url: String::from(url),
            loading: true,
            quality: Quality::stored(),
            capture: None,
            frame: Vec::new(),
            width: WIDTHS[2],
        };
        browser.zoom(WIDTHS[2])?;
        // Some sites turn headless browsers away.
        let agent = unescape(&agent).replace("HeadlessChrome", "Chrome");
        let agent = format!(r#"{{"userAgent":{}}}"#, quote(&agent));
        browser.call("Emulation.setUserAgentOverride", &agent)?;
        browser.call("Page.enable", "{}")?;
        let script = format!(r#"{{"source":{}}}"#, quote(SAME_TAB));
        browser.call("Page.addScriptToEvaluateOnNewDocument", &script)?;
        browser.call("Page.startScreencast", &browser.quality.stream())?;
        browser.go(url)?;
        Ok(browser)
    }

    fn call(&mut self, method: &str, params: &str) -> Result<(), &'static str> {
        self.id += 1;
        let (id, session) = (self.id, &self.session);
        let message = format!(
            r#"{{"id":{id},"sessionId":"{session}","method":"{method}","params":{params}}}"#
        );
        self.socket.send(&message)
    }

    fn set_quality(&mut self, quality: Quality) -> Result<(), &'static str> {
        if self.quality == quality {
            return Ok(());
        }
        self.call("Page.stopScreencast", "{}")?;
        self.call("Page.startScreencast", &quality.stream())?;
        // A static page may not produce a new screencast frame until its next repaint.
        self.call("Page.captureScreenshot", &quality.params())?;
        self.capture = Some(self.id);
        self.quality = quality;
        Ok(())
    }

    fn go(&mut self, url: &str) -> Result<(), &'static str> {
        self.call("Page.navigate", &format!(r#"{{"url":{}}}"#, quote(url)))
    }

    /// Lays the page out `width` CSS pixels wide, which Chromium shrinks to the screen.
    fn zoom(&mut self, width: i16) -> Result<(), &'static str> {
        self.width = width;
        let height = i32::from(width) * i32::from(PAGE.height) / 320;
        let scale = 320.0 / f32::from(width);
        let metrics = format!(
            r#"{{"width":{width},"height":{height},"deviceScaleFactor":{scale},"mobile":false}}"#
        );
        self.call("Emulation.setDeviceMetricsOverride", &metrics)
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

fn pointer_rect((x, y): (i16, i16)) -> Rect {
    Rect {
        x,
        y,
        width: 8.min(320 - x),
        height: 12.min(240 - y),
    }
}

fn show(at: (i16, i16), under: &mut [u16; 96]) {
    let rect = pointer_rect(at);
    let count = (rect.width * rect.height) as usize;
    let _ = librecalc_abi::display_pull_rect(rect, &mut under[..count]);
    let mut sprite = *under;
    for (index, pixel) in sprite[..count].iter_mut().enumerate() {
        let (row, column) = (index / rect.width as usize, index % rect.width as usize);
        match POINTER[row][column] {
            b'#' => *pixel = 0,
            b'o' => *pixel = 0xFFFF,
            _ => {}
        }
    }
    let _ = librecalc_abi::display_push_rect(rect, &sprite[..count]);
}

fn hide(at: (i16, i16), under: &[u16; 96]) {
    let rect = pointer_rect(at);
    let _ = librecalc_abi::display_push_rect(rect, &under[..(rect.width * rect.height) as usize]);
}

fn browse(browser: &mut Browser, back: bool) -> Result<(), &'static str> {
    let mut pointer = (160, PAGE.y + 100);
    let mut under = [0; 96];
    let (mut wheel, mut frames, mut result) = (false, 0, None);
    graphite_ui::run(|ui| {
        let loading = if browser.loading { "..." } else { "" };
        let resent = match net::RESENT.load(core::sync::atomic::Ordering::Relaxed) {
            0 => String::new(),
            resent => format!(" (USB {resent})"),
        };
        ui.status_bar(&format!("{}{loading}{resent}", browser.title));
        frames += 1;
        if frames == 1 {
            if back {
                ui.transition(false);
            }
            ui.repaint_after(0);
            return;
        }
        if frames == 2 {
            if draw_frame(&browser.frame).is_none() {
                let _ = librecalc_abi::display_fill_rect(PAGE, 0xFFFF);
            }
            show(pointer, &mut under);
        }
        let mut text = String::new();
        while let Some(typed) = ui.typed(InputMode::Text) {
            text.push_str(typed);
        }
        if ui.take(Key::Toolbox) {
            result = Some(Ok(()));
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
                    browser.mouse(kind, pointer, r#","button":"left","clickCount":1"#)?;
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
                    true => ((x * 120, y * 120), pointer),
                    false => {
                        let to = (pointer.0 + x * step, pointer.1 + y * step);
                        let inside = (to.0.clamp(0, 319), to.1.clamp(PAGE.y, 239));
                        ((4 * (to.0 - inside.0), 4 * (to.1 - inside.1)), inside)
                    }
                };
                if scroll != (0, 0) {
                    let (x, y) = (browser.css(scroll.0), browser.css(scroll.1));
                    let delta = format!(r#","deltaX":{x},"deltaY":{y}"#);
                    browser.mouse("mouseWheel", to, &delta)?;
                }
                if to != pointer {
                    hide(pointer, &under);
                    pointer = to;
                    show(pointer, &mut under);
                    browser.mouse("mouseMoved", pointer, "")?;
                }
            }
            let message = browser.socket.receive()?;
            let busy = message.is_some() || browser.socket.busy();
            let Some(mut message) = message else {
                return Ok(busy);
            };
            let text = core::str::from_utf8(&message).unwrap_or("");
            let target = Some(browser.target.as_str());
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
                    hide(pointer, &under);
                    draw_frame(&browser.frame).ok_or("browser.frame_too_large")?;
                    show(pointer, &mut under);
                }
                return Ok(busy);
            }
            match json(text, &["method"]) {
                Some("Page.screencastFrame") => {
                    let ack = format!(
                        r#"{{"sessionId":{}}}"#,
                        json(text, &["params", "sessionId"]).unwrap_or("0")
                    );
                    let data = json(text, &["params", "data"]).ok_or("browser.not_chromium")?;
                    let start = data.as_ptr() as usize - text.as_ptr() as usize;
                    let end = start + data.len();
                    let length = net::unbase64(&mut message[start..end]);
                    message.copy_within(start..start + length, 0);
                    message.truncate(length);
                    browser.frame = message;
                    hide(pointer, &under);
                    draw_frame(&browser.frame).ok_or("browser.frame_too_large")?;
                    show(pointer, &mut under);
                    browser.call("Page.screencastFrameAck", &ack)?;
                }
                Some("Target.targetInfoChanged")
                    if json(text, &["params", "targetInfo", "targetId"]) == target =>
                {
                    let info = |field| {
                        unescape(json(text, &["params", "targetInfo", field]).unwrap_or(""))
                    };
                    (browser.title, browser.url) = (info("title"), info("url"));
                }
                Some(event @ ("Page.frameStartedLoading" | "Page.frameStoppedLoading"))
                    if json(text, &["params", "frameId"]) == target =>
                {
                    browser.loading = event == "Page.frameStartedLoading";
                }
                Some("Target.detachedFromTarget" | "Inspector.detached") => {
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

#[derive(Clone, Copy)]
enum Action {
    Close,
    Connect,
    Address,
    Forward,
    Reload,
    Quality,
    Wifi,
    Server,
}

fn main() -> u32 {
    let mut url = String::from(START);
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
                        ],
                        None => &[(Icon::Globe, "browser.connect", Action::Connect)],
                    };
                    let image = (Icon::Settings, "browser.quality", Action::Quality);
                    let wifi = (Icon::Wifi, "browser.wifi", Action::Wifi);
                    let server = (Icon::Server, "browser.server", Action::Server);
                    for &(icon, label, choice) in rows.iter().chain([&image, &wifi, &server]) {
                        let value = match choice {
                            Action::Quality => s.t(quality.label()),
                            Action::Wifi => network.as_str(),
                            Action::Server => host.as_str(),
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
            (Action::Server, _) => {
                let mut server = [
                    (s.t("browser.host"), host),
                    (s.t("browser.user"), stored(USER)),
                    (s.t("browser.password"), stored(PASSWORD)),
                ];
                match fields(s.t("browser.server"), &mut server) {
                    true => {
                        for (key, (_, value)) in [HOST, USER, PASSWORD].into_iter().zip(&server) {
                            let _ = librecalc_abi::store_set(key, value.trim().as_bytes());
                        }
                        Err("")
                    }
                    false => Ok(()),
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
