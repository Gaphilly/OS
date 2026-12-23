// SPDX-License-Identifier: GPL-3.0-only
use crate::{Command, Font, Icon, Shape, color::*, draw, editor, key_text, text_size};
use alloc::{string::String, vec::Vec};
use librecalc_abi::{Error, setting};
use librecalc_i18n::Lang;
use librecalc_shared::shared;
use n0120_hardware::{
    Rect,
    keyboard::{InputMode, Key},
};

#[derive(Clone, Copy, Default)]
pub struct Theme {
    pub background: u16,
    pub surface: u16,
    pub track: u16,
    pub text: u16,
    pub secondary: u16,
    pub accent: u16,
    pub focus: u16,
    pub focus_alpha: u8,
    pub ring: u16,
    pub ring_alpha: u8,
    pub focus_text: u16,
}

pub const DARK: Theme = Theme {
    background: NEUTRAL_900,
    surface: NEUTRAL_800,
    track: NEUTRAL_700,
    text: NEUTRAL_100,
    secondary: NEUTRAL_400,
    accent: SKY_400,
    focus: SKY_400,
    focus_alpha: 38,
    ring: SKY_400,
    ring_alpha: 77,
    focus_text: SKY_100,
};

const LIGHT: Theme = Theme {
    background: WHITE,
    surface: NEUTRAL_100,
    track: NEUTRAL_200,
    text: NEUTRAL_900,
    secondary: NEUTRAL_600,
    accent: SKY_400,
    focus: SKY_500,
    focus_alpha: 26,
    ring: SKY_300,
    ring_alpha: 153,
    focus_text: SKY_800,
};

/// The colour shades each accent setting needs: the base accent, the light theme focus and
/// ring, and the light/dark focus text.
#[derive(Clone, Copy)]
pub struct Accent {
    pub base: u16,
    pub strong: u16,
    pub soft: u16,
    pub pale: u16,
    pub deep: u16,
}

/// Accents, in the order of `setting::ACCENT`: Bleu, Violet, Vert, Orange, Rose.
pub const ACCENTS: [Accent; 5] = [
    Accent {
        base: SKY_400,
        strong: SKY_500,
        soft: SKY_300,
        pale: SKY_100,
        deep: SKY_800,
    },
    Accent {
        base: VIOLET_400,
        strong: VIOLET_500,
        soft: VIOLET_300,
        pale: VIOLET_100,
        deep: VIOLET_800,
    },
    Accent {
        base: EMERALD_400,
        strong: EMERALD_500,
        soft: EMERALD_300,
        pale: EMERALD_100,
        deep: EMERALD_800,
    },
    Accent {
        base: AMBER_400,
        strong: AMBER_500,
        soft: AMBER_300,
        pale: AMBER_100,
        deep: AMBER_800,
    },
    Accent {
        base: ROSE_400,
        strong: ROSE_500,
        soft: ROSE_300,
        pale: ROSE_100,
        deep: ROSE_800,
    },
];

fn with_accent(theme: Theme, light: bool, accent: Accent) -> Theme {
    Theme {
        accent: accent.base,
        focus: if light { accent.strong } else { accent.base },
        ring: if light { accent.soft } else { accent.base },
        focus_text: if light { accent.deep } else { accent.pale },
        ..theme
    }
}

const SCREEN: Rect = Rect {
    x: 0,
    y: 0,
    width: 320,
    height: 240,
};

/// The screen is drawn this many rows at a time, into a buffer on the stack, and each strip goes
/// to the display right away: the display keeps the picture, so the kit needs no copy of it.
/// `render` and `slide` are never inlined, so the buffer is only on the stack while they draw.
const ROWS: i16 = 6;
/// Press feedback: selector grows by 3 px over 70 ms, then settles back in 160 ms.
const PRESS_IN_US: u64 = 70_000;
const PRESS_OUT_US: u64 = 160_000;
const PRESS_PAD: i16 = 3;

#[derive(Clone, Copy)]
struct Press {
    key: i32,
    start: u64,
    release: Option<(u64, i32)>,
}

fn press_curve(start: u64, now: u64, duration: u64) -> i32 {
    if now <= start {
        return 0;
    }
    let t = (now.saturating_sub(start).min(duration) * 1000 / duration) as i32;
    let inv = 1000 - t;
    let inv2 = inv * inv / 1000;
    1000 - inv2 * inv2 / 1000
}

#[derive(Clone, Copy, Default)]
pub enum Align {
    Start,
    Center,
    End,
    #[default]
    Stretch,
}

#[derive(Default)]
enum Kind {
    #[default]
    Column,
    Row,
    Grid(i16),
    Text(String, Font),
    Icon(Icon, i16),
    Image(&'static [u8], i16, i16),
    Shapes(Vec<Command>),
    Math(editor::Drawing),
}

#[derive(Default)]
struct Element {
    kind: Kind,
    gap: i16,
    padding: (i16, i16),
    align: Align,
    grow: i16,
    min: (i16, i16),
    scroll: bool,
    overlay: Option<Align>,
    background: Option<u16>,
    radius: u16,
    color: u16,
    focusable: Option<usize>,
    focused: bool,
    ring: bool,
    /// Where the focus box goes, from the element's top left, when not around all of it.
    highlight: Option<Rect>,
    end: usize,
    size: Rect,
}

#[derive(Default)]
pub struct Ui {
    pub theme: Theme,
    elements: Vec<Element>,
    commands: Vec<Command>,
    targets: Vec<Rect>,
    modal: Option<core::ops::Range<usize>>,
    pub(crate) layer: usize,
    behind: Option<usize>,
    appear: Motion,
    scrolls: Vec<Motion>,
    scroll: usize,
    motions: Vec<Motion>,
    motion: usize,
    highlight: Motion,
    /// The focus box, its radius, a key that changes when it moves (it slides then), and whether
    /// it is only a ring.
    focused: Option<(Rect, u16, i32, bool)>,
    clip: Rect,
    now: u64,
    animating: bool,
    repaint_at: u64,
    stale: bool,
    color: u16,
    pub focus: usize,
    pub(crate) focusables: usize,
    keys: u64,
    pub(crate) held: u64,
    /// When a held arrow or Backspace repeats next, and how often it repeated already.
    repeat: (u64, u32),
    exit: Option<u32>,
    entrance: Option<i16>,
    /// The arriving screen's selector target, kept while the slide runs.
    pending_focus: Option<(Rect, u16, i32, bool)>,
    /// Expansion of the selector while OK/EXE is held on a control that stays on screen.
    press: Option<Press>,
    /// Key of the selector target seen on the previous frame.
    last_focus_key: Option<i32>,
    failed: Option<(u32, Error)>,
    unsaved: Unsaved,
    pub(crate) math_input: Option<crate::widgets::MathInput>,
    pub(crate) math_seen: bool,
}

/// The warning that an app's data couldn't be stored, shown once until the app closes.
#[derive(Clone, Copy, Default, PartialEq)]
enum Unsaved {
    #[default]
    No,
    Shown,
    Dismissed,
}

pub struct Response {
    pub focused: bool,
    pub clicked: bool,
}

#[derive(Clone, Copy, Default)]
struct Motion {
    key: i32,
    to: Rect,
    gap: Rect,
    start: u64,
    duration: u64,
}

impl Motion {
    #[shared("librecalc_motion_shown", Motion)]
    fn shown(&self, now: u64) -> Rect {
        let left = 1.0 - ((now - self.start) as f32 / self.duration as f32).min(1.0);
        let left = left * left * left * left;
        zip(self.to, self.gap, |to, gap| {
            to + (f32::from(gap) * left) as i16
        })
    }

    #[shared("librecalc_motion_at", Motion)]
    fn at(
        &mut self,
        key: i32,
        to: Rect,
        now: u64,
        milliseconds: u64,
        animating: &mut bool,
    ) -> Rect {
        if key != self.key {
            let gap = zip(self.shown(now), to, |shown, to| shown - to);
            *self = Motion {
                key,
                gap,
                start: now,
                duration: milliseconds * 1000,
                ..*self
            };
        }
        self.to = to;
        *animating |= now < self.start + self.duration;
        self.shown(now)
    }

    fn value(&mut self, to: i16, now: u64, milliseconds: u64, animating: &mut bool) -> i16 {
        let rect = Rect {
            x: to,
            ..Rect::default()
        };
        self.at(to.into(), rect, now, milliseconds, animating).x
    }
}

fn zip(a: Rect, b: Rect, f: impl Fn(i16, i16) -> i16) -> Rect {
    Rect {
        x: f(a.x, b.x),
        y: f(a.y, b.y),
        width: f(a.width, b.width),
        height: f(a.height, b.height),
    }
}

pub fn run(mut app: impl FnMut(&mut Ui)) -> u32 {
    let mut ui = Ui {
        entrance: Some(320),
        ..Ui::default()
    };
    let mut previous = Vec::new();
    loop {
        let light = librecalc_abi::setting(setting::THEME) == Ok(1);
        let index = librecalc_abi::setting(setting::ACCENT).unwrap_or(0) as usize % ACCENTS.len();
        ui.theme = with_accent(if light { LIGHT } else { DARK }, light, ACCENTS[index]);
        ui.now = librecalc_abi::uptime().unwrap_or(0);
        // Widgets take the keys they use, so remember whether this frame had any.
        let keys = ui.keys;
        (
            ui.color,
            ui.focusables,
            ui.scroll,
            ui.motion,
            ui.clip,
            ui.animating,
            ui.repaint_at,
        ) = (ui.theme.text, 0, 0, 0, SCREEN, false, u64::MAX);
        ui.commands.clear();
        ui.math_seen = false;
        if let Some(mut input) = ui.math_input.take() {
            if input.field == ui.focus {
                let before = input.editor.text();
                ui.layer = input.layer;
                input.editor.keys(&mut ui);
                // Apps choose x/n/t before the generic field handles the remaining text.
                let xnt = ui.keys & (1 << Key::XNT as u8);
                ui.keys &= !xnt;
                while let Some(text) = ui.typed(InputMode::Math) {
                    input.editor.type_str(text);
                }
                ui.keys |= xnt;
                ui.layer = 0;
                input.dirty |= input.editor.text() != before;
            }
            ui.math_input = Some(input);
        }
        let background = ui.theme.background;
        let warning = ui.unsaved == Unsaved::Shown;
        ui.column().background(background).show(|ui| {
            let s = Lang::current();
            // The app would take the warning's keys.
            if warning {
                let (title, why) = (s.t("ui.not_saved"), s.t("ui.not_saved_why"));
                if ui.dialog(title, why, &["OK"]).0.is_some() {
                    ui.unsaved = Unsaved::Dismissed;
                }
                return;
            }
            app(ui);
            let Some((failed, error)) = ui.failed else {
                return;
            };
            let name = s.t(librecalc_abi::app::app_name(failed));
            let (title, why) = match error {
                Error::EFAULT => (s.t("ui.crashed"), s.t("ui.crashed_why")),
                Error::EINTR => (s.t("ui.force_closed"), s.t("ui.force_closed_why")),
                _ => (s.t("ui.not_opened"), s.t("ui.not_opened_why")),
            };
            let title = title.replace("{app}", name);
            if ui.dialog(&title, why, &["OK"]).0.is_some() {
                ui.failed = None;
            }
        });
        if !ui.math_seen && ui.behind.is_none() {
            ui.math_input = None;
        }
        if ui.unsaved == Unsaved::No && crate::shared::save_failed() {
            ui.unsaved = Unsaved::Shown;
        }
        let warn = ui.unsaved == Unsaved::Shown;
        if let Some(code) = ui.exit.filter(|_| !warn) {
            return code;
        }
        let overlays: Vec<usize> = (0..ui.elements.len())
            .filter(|&index| ui.elements[index].overlay.is_some())
            .collect();
        ui.measure(0);
        overlays.iter().for_each(|&overlay| ui.measure(overlay));
        ui.targets.resize(ui.focusables, Rect::default());
        ui.arrange(0, SCREEN);

        let to = if overlays.is_empty() { 0 } else { 256 };
        let shown = i32::from(ui.appear.value(to, ui.now, 180, &mut ui.animating));
        for overlay in overlays {
            let shape = Shape::Fill {
                radius: 0,
                alpha: (shown * 100 / 256) as u8,
            };
            ui.commands.push(Command {
                rect: SCREEN,
                clip: SCREEN,
                color: BLACK,
                shape,
            });
            let Rect { width, height, .. } = ui.elements[overlay].size;
            let rise = |distance: i16| (i32::from(distance) * (256 - shown) / 256) as i16;
            let rect = match ui.elements[overlay].overlay {
                Some(Align::End) => Rect {
                    x: 0,
                    y: 240 - height + rise(height),
                    width: 320,
                    height: height + 16,
                },
                _ => Rect {
                    x: (320 - width) / 2,
                    y: (240 - height) / 2 + rise(12),
                    width,
                    height,
                },
            };
            ui.arrange(overlay, rect);
        }
        ui.elements.clear();
        ui.focus_selector();

        let (focus, range) = match (ui.modal.take(), ui.behind) {
            (Some(range), None) => {
                ui.behind = Some(ui.focus);
                (range.start, range)
            }
            (Some(range), Some(_)) => (ui.focus, range),
            (None, Some(behind)) => (
                core::mem::take(&mut ui.behind).unwrap_or(behind),
                0..ui.targets.len(),
            ),
            (None, None) => (ui.focus, 0..ui.targets.len()),
        };
        let targets = &ui.targets[range.clone()];
        let focus = range.start + navigate(focus.saturating_sub(range.start), targets, ui.keys);
        if Key::Home.is_pressed(ui.keys) && librecalc_abi::pid() != Ok(1) {
            if warn && !warning {
                ui.exit = Some(0);
            } else {
                let _ = librecalc_abi::exit(0);
            }
        }
        if keys != 0 || focus != ui.focus || warn != warning {
            (ui.focus, ui.keys) = (focus, 0);
            continue;
        }
        match ui.entrance.take() {
            Some(from) => {
                let pending_focus = ui.pending_focus.take();
                let focus = pending_focus
                    .map(|(rect, radius, _key, only_ring)| (rect, radius, only_ring));
                slide(&ui.commands, from, focus, ui.theme);
                ui.held = librecalc_abi::wait_event(ui.held, 0).unwrap_or(ui.held);
                if ui.held & (0b1111 | 1 << Key::Backspace as u8) != 0 {
                    // A key still down from the old screen is not a new press: give it a fresh repeat delay.
                    ui.repeat = (librecalc_abi::uptime().unwrap_or(0) + 400_000, 0);
                }
                if let Some((rect, _radius, key, _only_ring)) = pending_focus {
                    let now = librecalc_abi::uptime().unwrap_or(0);
                    ui.highlight = Motion {
                        key,
                        to: rect,
                        gap: Rect::default(),
                        start: now,
                        duration: 1,
                    };
                    ui.animating = true;
                }
            }
            None => {
                if core::mem::take(&mut ui.stale) {
                    previous.clear();
                }
                render(&ui.commands, &previous)
            }
        }
        core::mem::swap(&mut previous, &mut ui.commands);

        ui.keys = next_keys(&mut ui.held, &mut ui.repeat, ui.animating, ui.repaint_at);
    }
}

/// The keys pressed next. Arrows and Backspace repeat while held: after 400 ms, then every 80 ms.
pub fn next_keys(held: &mut u64, repeat: &mut (u64, u32), animating: bool, repaint_at: u64) -> u64 {
    const REPEATING: u64 = 0b1111 | 1 << Key::Backspace as u8;
    let deadline = librecalc_abi::uptime()
        .unwrap_or(0)
        .saturating_add(1_000_000)
        .min(repaint_at);
    loop {
        let now = librecalc_abi::uptime().unwrap_or(0);
        let timeout = match *held & REPEATING {
            _ if animating => 0,
            0 => deadline.saturating_sub(now) as u32,
            _ => deadline.min(repeat.0).saturating_sub(now) as u32,
        };
        let keys = librecalc_abi::wait_event(*held, timeout).unwrap_or(*held);
        let after = librecalc_abi::uptime().unwrap_or(0);
        let mut pressed = keys & !*held;
        if pressed & REPEATING != 0 {
            *repeat = (after + 400_000, 0);
        } else if keys & REPEATING != 0 && after >= repeat.0 {
            (pressed, *repeat) = (keys & REPEATING, (after + 80_000, repeat.1 + 1));
        }
        // A modifier turning off presses nothing, but the status bar still has to show it.
        let modifiers = keys >> Key::ShiftOn as u8 != *held >> Key::ShiftOn as u8;
        // Releasing OK/EXE gives a frame so the press feedback can settle back.
        let released = *held & !keys & ((1 << Key::OK as u8) | (1 << Key::EXE as u8));
        *held = keys;
        if pressed != 0 || modifiers || released != 0 || animating || after >= deadline {
            return pressed;
        }
    }
}

#[inline(never)]
#[shared("librecalc_ui_render")]
fn render(commands: &[Command], previous: &[Command]) {
    fn strip(commands: &[Command], top: i16) -> impl Iterator<Item = &Command> {
        commands.iter().filter(move |command| {
            command.rect.y - 2 < top + ROWS && top < command.rect.y + command.rect.height + 2
        })
    }
    let mut pixels = [0; 320 * ROWS as usize];
    let changed = (0..240)
        .step_by(ROWS as usize)
        .filter(|&top| !strip(commands, top).eq(strip(previous, top)));
    for (index, top) in changed.enumerate() {
        let rect = Rect {
            y: top,
            height: ROWS,
            ..SCREEN
        };
        draw(commands, &mut pixels, rect);
        if index == 0 {
            let _ = librecalc_abi::display_wait_for_vblank();
        }
        let _ = librecalc_abi::display_push_rect(rect, &pixels);
    }
}

/// Slides the screen in from `from`, drawing the part that is in view again for every frame.
/// If the arriving page has a focused control, its selector morphs into place during the slide
/// and is exact by the last frame, so the transition adds no time after the slide.
#[inline(never)]
#[shared("librecalc_ui_slide")]
fn slide(
    commands: &[Command],
    from: i16,
    focus: Option<(Rect, u16, bool)>,
    theme: Theme,
) {
    const DURATION_US: u64 = 260_000;
    let mut pixels = [0; 320 * ROWS as usize];
    let mut overlay: Vec<Command> = Vec::with_capacity(4);
    let start = librecalc_abi::uptime().unwrap_or(0);
    let bounds = focus
        .map(|(target, ..)| {
            (
                (target.y - 8).max(0),
                (target.y + target.height + 8).min(240),
            )
        })
        .unwrap_or((0, 0));
    let to = Rect {
        x: from,
        ..Rect::default()
    };
    let mut motion = Motion {
        key: from.into(),
        to,
        ..Motion::default()
    };
    loop {
        let (now, mut moving) = (librecalc_abi::uptime().unwrap_or(0), false);
        let x = motion.value(0, now, 260, &mut moving);
        overlay.clear();
        if let Some((target, radius, only_ring)) = focus {
            let elapsed = now.saturating_sub(start).min(DURATION_US);
            let t = elapsed as f32 / DURATION_US as f32;
            selector_overlay(&mut overlay, target, radius, only_ring, t, theme);
        }
        let shown = Rect {
            x: (-x).max(0),
            y: 0,
            width: 320 - x.abs(),
            height: ROWS,
        };
        let pixels = &mut pixels[..shown.width as usize * ROWS as usize];
        let _ = librecalc_abi::display_wait_for_vblank();
        // Bottom up: do not write rows while the panel is scanning them right after the vblank.
        for row in (0..(240 / ROWS)).rev() {
            let y = row * ROWS;
            let area = Rect { y, ..shown };
            draw(commands, pixels, area);
            if !overlay.is_empty() && y + ROWS > bounds.0 && y < bounds.1 {
                draw(&overlay, pixels, area);
            }
            let _ = librecalc_abi::display_push_rect(
                Rect {
                    x: x.max(0),
                    ..area
                },
                pixels,
            );
        }
        if !moving {
            break;
        }
    }
}

/// The incoming selector at slide progress `t`: outline closes from 8 px around the target and
/// its focus fill fades in underneath. At `t == 1` it is exactly the normal focus selector.
fn selector_overlay(
    out: &mut Vec<Command>,
    target: Rect,
    radius: u16,
    only_ring: bool,
    t: f32,
    theme: Theme,
) {
    let Theme {
        accent,
        focus,
        focus_alpha,
        ring,
        ring_alpha,
        ..
    } = theme;
    let p = if t < 1.0 { t.max(0.0) } else { 1.0 };
    let ease = p * p * (3.0 - 2.0 * p);
    let outward = 1.0 - ease;
    let ox0 = (target.x - 8).max(0);
    let oy0 = (target.y - 8).max(0);
    let ox1 = (target.x + target.width + 8).min(320);
    let oy1 = (target.y + target.height + 8).min(240);
    let lerp = |out: i16, target: i16| -> i16 {
        (f32::from(target) + (f32::from(out) - f32::from(target)) * outward + 0.5) as i16
    };
    let rect = Rect {
        x: lerp(ox0, target.x),
        y: lerp(oy0, target.y),
        width: lerp(ox1 - ox0, target.width),
        height: lerp(oy1 - oy0, target.height),
    };
    let rad = (f32::from(radius) + 4.0 * outward + 0.5) as u16;
    if only_ring {
        let fade = if p < 0.25 { p / 0.25 } else { 1.0 };
        let alpha = (fade * 255.0 + 0.5) as u8;
        let inner = Rect {
            x: rect.x + 1,
            y: rect.y + 1,
            width: rect.width - 2,
            height: rect.height - 2,
        };
        for (rect, radius) in [(rect, rad), (inner, rad.saturating_sub(1))] {
            out.push(Command {
                rect,
                clip: SCREEN,
                color: accent,
                shape: Shape::Outline { radius, alpha },
            });
        }
        return;
    }
    let fill_p = if p <= 0.08 {
        0.0
    } else if p >= 0.72 {
        1.0
    } else {
        let q = (p - 0.08) / 0.64;
        q * q * (3.0 - 2.0 * q)
    };
    let fill_alpha = (f32::from(focus_alpha) * fill_p + 0.5) as u8;
    if fill_alpha > 0 {
        out.push(Command {
            rect: target,
            clip: SCREEN,
            color: focus,
            shape: Shape::Fill {
                radius,
                alpha: fill_alpha,
            },
        });
    }
    let rise = if p < 0.18 { p / 0.18 } else { 1.0 };
    let settle = if p > 0.72 {
        let q = (p - 0.72) / 0.28;
        let s = q * q * (3.0 - 2.0 * q);
        f32::from(ring_alpha) + (255.0 - f32::from(ring_alpha)) * (1.0 - s)
    } else {
        255.0
    };
    let alpha = (rise * settle + 0.5) as u8;
    if alpha > 0 && rect.width > 2 && rect.height > 2 {
        out.push(Command {
            rect,
            clip: SCREEN,
            color: ring,
            shape: Shape::Outline {
                radius: rad,
                alpha,
            },
        });
    }
}

impl Ui {
    /// Draws the focus selector for this frame: saved during a slide, grown while OK/EXE is
    /// held on a control that stays on screen, or drawn at its target.
    #[shared("librecalc_ui_focus", Ui)]
    pub fn focus_selector(&mut self) {
        if let Some((rect, radius, key, only_ring)) = self.focused.take() {
            if self.entrance.is_some() {
                self.pending_focus = Some((rect, radius, key, only_ring));
                self.press = None;
                self.last_focus_key = None;
            } else {
                let press_keys = (1u64 << Key::OK as u8) | (1u64 << Key::EXE as u8);
                let held_down = self.held & press_keys != 0;
                let pressed_now = self.keys & press_keys != 0;
                if self.press.map_or(false, |press| press.key != key) {
                    self.press = None;
                }
                if self.press.is_none() && pressed_now && self.last_focus_key == Some(key) {
                    self.press = Some(Press {
                        key,
                        start: self.now,
                        release: None,
                    });
                }
                self.last_focus_key = Some(key);
                let mut done = false;
                let mut pad = 0i16;
                if let Some(press) = self.press.as_mut() {
                    if press.release.is_none() && !held_down {
                        let grow = press_curve(press.start, self.now, PRESS_IN_US);
                        press.release = Some((self.now, grow));
                    }
                    match press.release {
                        None => {
                            let grow = press_curve(press.start, self.now, PRESS_IN_US);
                            if grow < 1000 {
                                self.animating = true;
                            }
                            pad = (i32::from(PRESS_PAD) * grow / 1000) as i16;
                        }
                        Some((release_start, from)) => {
                            if self.now.saturating_sub(release_start) >= PRESS_OUT_US {
                                done = true;
                            } else {
                                let back = press_curve(release_start, self.now, PRESS_OUT_US);
                                pad = (i32::from(PRESS_PAD) * from / 1000 * (1000 - back) / 1000)
                                    as i16;
                                self.animating = true;
                            }
                        }
                    }
                }
                if done {
                    self.press = None;
                }
                let Theme {
                    accent,
                    focus,
                    focus_alpha,
                    ring,
                    ring_alpha,
                    ..
                } = self.theme;
                let rect = self.highlight.at(key, rect, self.now, 150, &mut self.animating);
                let (rect, radius) = if pad > 0 {
                    let x0 = (rect.x - pad).max(0);
                    let y0 = (rect.y - pad).max(0);
                    let x1 = (rect.x + rect.width + pad).min(320);
                    let y1 = (rect.y + rect.height + pad).min(240);
                    (
                        Rect {
                            x: x0,
                            y: y0,
                            width: (x1 - x0).max(0),
                            height: (y1 - y0).max(0),
                        },
                        radius.saturating_add(pad as u16),
                    )
                } else {
                    (rect, radius)
                };
                if only_ring {
                    let inner = Rect {
                        x: rect.x + 1,
                        y: rect.y + 1,
                        width: rect.width - 2,
                        height: rect.height - 2,
                    };
                    for (rect, radius) in [(rect, radius), (inner, radius.saturating_sub(1))] {
                        let shape = Shape::Outline { radius, alpha: 255 };
                        self.commands.push(Command {
                            rect,
                            clip: SCREEN,
                            color: accent,
                            shape,
                        });
                    }
                } else {
                    let shape = Shape::Fill {
                        radius,
                        alpha: focus_alpha,
                    };
                    self.commands.push(Command {
                        rect,
                        clip: SCREEN,
                        color: focus,
                        shape,
                    });
                    let shape = Shape::Outline {
                        radius,
                        alpha: ring_alpha,
                    };
                    self.commands.push(Command {
                        rect,
                        clip: SCREEN,
                        color: ring,
                        shape,
                    });
                }
            }
        } else {
            self.press = None;
            self.last_focus_key = None;
        }    }

    pub fn column(&mut self) -> Node<'_> {
        self.push(Kind::Column)
    }

    pub fn row(&mut self) -> Node<'_> {
        self.push(Kind::Row)
    }

    pub fn grid(&mut self, columns: i16) -> Node<'_> {
        self.push(Kind::Grid(columns.max(1)))
    }

    pub fn text(&mut self, text: &str) -> Node<'_> {
        self.push(Kind::Text(text.into(), Font::Body))
    }

    pub fn icon(&mut self, icon: Icon) -> Node<'_> {
        self.push(Kind::Icon(icon, 20))
    }

    pub fn image(&mut self, data: &'static [u8], width: i16, height: i16) -> Node<'_> {
        self.push(Kind::Image(data, width, height))
    }

    /// `shapes` drawn in a `width` × `height` box, from its top left corner and clipped to it.
    pub fn shapes(&mut self, width: i16, height: i16, shapes: Vec<Command>) -> Node<'_> {
        self.push(Kind::Shapes(shapes)).width(width).height(height)
    }

    #[shared("librecalc_ui_math_editor", Ui)]
    pub fn math_editor(
        &mut self,
        label: &str,
        placeholder: &str,
        editor: &editor::Editor,
    ) -> Response {
        let focused = self.focusables == self.focus;
        let style = editor::Style {
            text: self.theme.text,
            faint: self.theme.secondary,
            accent: self.theme.accent,
            input: true,
        };
        let drawing = if focused {
            editor.draw(&style)
        } else {
            editor::draw(&editor.root, None, &style)
        };
        let secondary = self.theme.secondary;
        self.item(|ui| {
            if !label.is_empty() {
                ui.text(label).color(secondary);
            }
            if editor.root.is_empty() && !focused {
                ui.text(placeholder).color(secondary);
            } else {
                ui.push(Kind::Math(drawing)).grow(1);
            }
        })
    }

    pub fn spacer(&mut self) {
        self.column().grow(1);
    }

    pub fn overlay(&mut self, place: Align) -> Node<'_> {
        let mut node = self.column();
        node.element().overlay = Some(place);
        node
    }

    pub fn pressed(&self, key: Key) -> bool {
        key.is_pressed(self.keys) && (self.layer > 0 || self.behind.is_none())
    }

    /// True while `key` is down, or for SHIFT and ALPHA (`ShiftOn`, `AlphaOn`, `AlphaLock`),
    /// while they apply to the next press. `pressed` is only true for the frame of a press.
    pub fn held(&self, key: Key) -> bool {
        key.is_pressed(self.held)
    }

    /// How often the arrow or Backspace held down has repeated, 0 on its press.
    pub fn repeats(&self) -> u32 {
        self.repeat.1
    }

    pub fn take(&mut self, key: Key) -> bool {
        let pressed = self.pressed(key);
        if pressed {
            self.keys &= !(1 << key as u8);
        }
        pressed
    }

    #[shared("librecalc_ui_typed", Ui)]
    pub fn typed(&mut self, mode: InputMode) -> Option<&'static str> {
        let shift = Key::ShiftOn.is_pressed(self.held);
        let alpha = Key::AlphaOn.is_pressed(self.held) || Key::AlphaLock.is_pressed(self.held);
        let (key, typed) = (0..64)
            .filter(|&key| self.keys >> key & 1 != 0)
            .find_map(|key| Some((key, key_text(key, shift, alpha, mode)?)))
            .filter(|_| self.layer > 0 || self.behind.is_none())?;
        self.keys &= !(1 << key);
        Some(typed)
    }

    pub fn animate(&mut self, to: i16, milliseconds: u64) -> i16 {
        if self.motions.len() <= self.motion {
            self.motions.push(Motion {
                key: to.into(),
                ..Motion::default()
            });
        }
        self.motion += 1;
        self.motions[self.motion - 1].value(to, self.now, milliseconds, &mut self.animating)
    }

    /// Redraws the whole screen in the next frame, for an app that drew on it directly.
    pub fn repaint_all(&mut self) {
        self.stale = true;
    }

    /// Requests a redraw after the given delay, without blocking input.
    pub fn repaint_after(&mut self, milliseconds: u64) {
        self.repaint_at = self
            .repaint_at
            .min(self.now.saturating_add(milliseconds.saturating_mul(1_000)));
    }

    pub fn set_focus(&mut self, focus: usize) {
        (self.focus, self.motion) = (focus, 0);
        // A dialog that just closed gives this focus back, not the one from before it.
        self.behind = self.behind.map(|_| focus);
        self.math_input = None;
        self.scrolls.clear();
        self.motions.clear();
    }

    /// Slides forward to a screen, or back to the previous one.
    pub fn transition(&mut self, forward: bool) {
        self.set_focus(0);
        self.entrance = Some(if forward { 320 } else { -320 });
    }

    pub fn exit(&mut self, code: u32) {
        self.exit = Some(code);
    }

    pub fn launch(&mut self, app: u32) -> Result<u32, Error> {
        let result = librecalc_abi::launch(app);
        if matches!(result, Ok(_) | Err(Error::EFAULT | Error::EINTR)) {
            self.entrance = Some(-320);
        }
        self.failed = result.err().map(|error| (app, error));
        result
    }

    fn push(&mut self, kind: Kind) -> Node<'_> {
        let index = self.elements.len();
        self.elements.push(Element {
            kind,
            color: self.color,
            end: index + 1,
            ..Element::default()
        });
        Node { ui: self, index }
    }
}

pub struct Node<'a> {
    ui: &'a mut Ui,
    index: usize,
}

impl Node<'_> {
    fn element(&mut self) -> &mut Element {
        &mut self.ui.elements[self.index]
    }

    pub fn gap(mut self, gap: i16) -> Self {
        self.element().gap = gap;
        self
    }

    pub fn padding(mut self, x: i16, y: i16) -> Self {
        self.element().padding = (x, y);
        self
    }

    pub fn align(mut self, align: Align) -> Self {
        self.element().align = align;
        self
    }

    pub fn grow(mut self, share: i16) -> Self {
        self.element().grow = share;
        self
    }

    pub fn width(mut self, width: i16) -> Self {
        self.element().min.0 = width;
        self
    }

    pub fn height(mut self, height: i16) -> Self {
        self.element().min.1 = height;
        self
    }

    pub fn scroll(mut self) -> Self {
        self.element().scroll = true;
        self
    }

    pub fn background(mut self, color: u16) -> Self {
        self.element().background = Some(color);
        self
    }

    pub fn radius(mut self, radius: u16) -> Self {
        self.element().radius = radius;
        self
    }

    /// Puts the focus box on `rect`, from the top left of this element, as on one part of it.
    pub fn highlight(mut self, rect: Rect) -> Self {
        self.element().highlight = Some(rect);
        self
    }

    pub fn color(mut self, color: u16) -> Self {
        self.element().color = color;
        self
    }

    pub fn font(mut self, font: Font) -> Self {
        if let Kind::Text(_, current) = &mut self.element().kind {
            *current = font;
        }
        self
    }

    pub fn size(mut self, size: i16) -> Self {
        if let Kind::Icon(_, current) = &mut self.element().kind {
            *current = size;
        }

        self
    }

    pub fn focusable(mut self) -> Self {
        let place = self.ui.focusables;
        self.ui.focusables += 1;
        let focused = place == self.ui.focus;
        let element = self.element();
        (element.focusable, element.focused) = (Some(place), focused);
        self
    }

    pub fn ring(mut self) -> Self {
        self.element().ring = true;
        self
    }

    pub fn show(self, content: impl FnOnce(&mut Ui)) -> Response {
        let Node { ui, index } = self;
        let (focused, outer, first) = (ui.elements[index].focused, ui.color, ui.focusables);
        let overlay = ui.elements[index].overlay.is_some();
        if focused {
            ui.color = ui.theme.focus_text;
        }
        ui.layer += usize::from(overlay);
        content(ui);
        ui.layer -= usize::from(overlay);
        if overlay {
            ui.modal = Some(first..ui.focusables);
        }
        ui.color = outer;
        ui.elements[index].end = ui.elements.len();
        let clicked = focused && (ui.pressed(Key::OK) || ui.pressed(Key::EXE));
        Response { focused, clicked }
    }
}

fn turn(rect: Rect, column: bool) -> Rect {
    match column {
        true => Rect {
            x: rect.y,
            y: rect.x,
            width: rect.height,
            height: rect.width,
        },
        false => rect,
    }
}

impl Ui {
    #[shared("librecalc_ui_children", Ui)]
    fn children(&self, index: usize) -> Vec<usize> {
        let inside = |child: usize| (child < self.elements[index].end).then_some(child);
        core::iter::successors(inside(index + 1), |&child| inside(self.elements[child].end))
            .filter(|&child| self.elements[child].overlay.is_none())
            .collect()
    }

    #[shared("librecalc_ui_measure", Ui)]
    fn measure(&mut self, index: usize) {
        let children = self.children(index);
        children.iter().for_each(|&child| self.measure(child));
        let element = &self.elements[index];
        let gaps = |count: usize| element.gap * (count as i16 - 1).max(0);
        let column = matches!(element.kind, Kind::Column);
        let sizes = children
            .iter()
            .map(|&child| turn(self.elements[child].size, column));
        let widest = sizes.clone().map(|size| size.width).max().unwrap_or(0);
        let tallest = sizes.clone().map(|size| size.height).max().unwrap_or(0);
        let size = match element.kind {
            Kind::Math(ref drawing) => Rect {
                height: drawing.height,
                ..Rect::default()
            },
            Kind::Text(ref text, font) => text_size(text, font),
            Kind::Icon(_, size) => Rect {
                width: size,
                height: size,
                ..Rect::default()
            },
            Kind::Image(_, width, height) => Rect {
                width,
                height,
                ..Rect::default()
            },
            Kind::Grid(columns) => {
                let rows = children.len().div_ceil(columns as usize);
                let width = columns * widest + gaps(columns as usize);
                Rect {
                    width,
                    height: rows as i16 * tallest + gaps(rows),
                    ..Rect::default()
                }
            }
            _ if element.scroll => turn(
                Rect {
                    height: tallest,
                    ..Rect::default()
                },
                column,
            ),
            _ => {
                let width = sizes.map(|size| size.width).sum::<i16>() + gaps(children.len());
                turn(
                    Rect {
                        width,
                        height: tallest,
                        ..Rect::default()
                    },
                    column,
                )
            }
        };
        let ((x, y), (width, height)) = (element.padding, element.min);
        self.elements[index].size = Rect {
            width: (size.width + 2 * x).max(width),
            height: (size.height + 2 * y).max(height),
            ..size
        };
    }

    #[shared("librecalc_ui_arrange", Ui)]
    fn arrange(&mut self, index: usize, rect: Rect) {
        let children = self.children(index);
        let clip = self.clip;
        let Element {
            ref kind,
            gap,
            padding: (x, y),
            align,
            scroll,
            background,
            radius,
            color,
            focusable,
            focused,
            ring,
            highlight,
            ..
        } = self.elements[index];
        let mut draw = |rect, color, shape| {
            self.commands.push(Command {
                rect,
                clip,
                color,
                shape,
            })
        };
        if let Some(background) = background {
            draw(rect, background, Shape::Fill { radius, alpha: 255 });
        }
        if focused {
            let inside = highlight.unwrap_or(Rect {
                width: rect.width,
                height: rect.height,
                ..Rect::default()
            });
            let target = Rect {
                x: rect.x + inside.x,
                y: rect.y + inside.y,
                ..inside
            };
            let key = (self.focus as i32) << 20 | i32::from(inside.x) << 10 | i32::from(inside.y);
            self.focused = Some((target, radius, key, ring));
        }
        match *kind {
            Kind::Text(ref text, font) => draw(rect, color, Shape::Text(text.clone(), font)),
            Kind::Icon(icon, size) => draw(
                Rect {
                    width: size,
                    height: size,
                    ..rect
                },
                color,
                Shape::Icon(icon),
            ),
            Kind::Image(data, width, height) => draw(
                Rect {
                    width,
                    height,
                    ..rect
                },
                color,
                Shape::Image(data, radius),
            ),
            Kind::Shapes(_) | Kind::Math(_) => {
                let (shapes, offset) = match kind {
                    Kind::Shapes(shapes) => (shapes, 0),
                    Kind::Math(drawing) => {
                        (&drawing.shapes, (drawing.caret + 2 - rect.width).max(0))
                    }
                    _ => unreachable!(),
                };
                let (left, top) = (rect.x.max(clip.x), rect.y.max(clip.y));
                let clip = Rect {
                    x: left,
                    y: top,
                    width: ((rect.x + rect.width).min(clip.x + clip.width) - left).max(0),
                    height: ((rect.y + rect.height).min(clip.y + clip.height) - top).max(0),
                };
                for shape in shapes {
                    let rect = Rect {
                        x: rect.x + shape.rect.x - offset,
                        y: rect.y + shape.rect.y,
                        ..shape.rect
                    };
                    self.commands.push(Command {
                        rect,
                        clip,
                        ..shape.clone()
                    });
                }
            }
            _ => {}
        }
        if let Some(place) = focusable {
            self.targets[place] = rect;
        }
        let content = Rect {
            x: rect.x + x,
            y: rect.y + y,
            width: rect.width - 2 * x,
            height: rect.height - 2 * y,
        };
        let column = matches!(kind, Kind::Column);
        if let Kind::Grid(columns) = *kind {
            let width = (content.width - (columns - 1) * gap) / columns;
            let height = children
                .iter()
                .map(|&child| self.elements[child].size.height)
                .max()
                .unwrap_or(0);
            for (cell, child) in (0..).zip(children) {
                let x = content.x + cell % columns * (width + gap);
                let y = content.y + cell / columns * (height + gap);
                self.arrange(
                    child,
                    Rect {
                        x,
                        y,
                        width,
                        height,
                    },
                );
            }
            return;
        }

        let slot = self.scroll;
        if scroll {
            self.scroll += 1;
            if self.scrolls.len() <= slot {
                self.scrolls.push(Motion::default());
            }
            self.clip = content;
        }
        let content = turn(content, column);
        let used = children
            .iter()
            .map(|&child| turn(self.elements[child].size, column).width)
            .sum::<i16>()
            + gap * (children.len() as i16 - 1).max(0);
        let shares: i16 = children
            .iter()
            .map(|&child| self.elements[child].grow)
            .sum();
        let extra = (content.width - used).max(0);
        let commands = self.commands.len();
        let outside = if scroll { self.focused.take() } else { None };
        let mut offset = if scroll {
            self.scrolls[slot].shown(self.now).x
        } else {
            0
        };
        loop {
            let mut x = content.x - offset;
            for &child in &children {
                let size = turn(self.elements[child].size, column);
                let share = self.elements[child].grow;
                let width = size.width
                    + if shares > 0 {
                        (i32::from(extra) * i32::from(share) / i32::from(shares)) as i16
                    } else {
                        0
                    };
                let free = content.height - size.height;
                let (y, height) = match align {
                    Align::Start => (content.y, size.height),
                    Align::Center => (content.y + free / 2, size.height),
                    Align::End => (content.y + free, size.height),
                    Align::Stretch => (content.y, content.height),
                };
                self.arrange(
                    child,
                    turn(
                        Rect {
                            x,
                            y,
                            width,
                            height,
                        },
                        column,
                    ),
                );
                x += width + gap;
            }
            if !scroll {
                return;
            }
            let logical = self.scrolls[slot].to.x;
            let mut wanted = logical;
            if let Some((target, ..)) = self.focused {
                let target = turn(target, column);
                let x = target.x + offset - logical;
                let (start, end) = (x - content.x, x + target.width - content.x - content.width);
                wanted += if start < 0 {
                    start
                } else {
                    end.clamp(0, start)
                };
            }
            let wanted = wanted.clamp(0, (used - content.width).max(0));
            let shown = self.scrolls[slot].value(wanted, self.now, 220, &mut self.animating);
            if shown == offset {
                break;
            }
            offset = shown;
            self.commands.truncate(commands);
            self.focused = None;
            self.scroll = slot + 1;
        }
        (self.clip, self.focused) = (clip, self.focused.or(outside));
        if used > content.width {
            let outer = turn(rect, column);
            let length =
                (i32::from(content.width) * i32::from(content.width) / i32::from(used)) as i16;
            let start =
                content.x + (i32::from(offset) * i32::from(content.width) / i32::from(used)) as i16;
            let bar = Rect {
                x: start,
                y: outer.y + outer.height - 3,
                width: length,
                height: 2,
            };
            let shape = Shape::Fill {
                radius: 1,
                alpha: 255,
            };
            self.commands.push(Command {
                rect: turn(bar, column),
                clip,
                color: NEUTRAL_600,
                shape,
            });
        }
    }
}

fn navigate(focus: usize, targets: &[Rect], keys: u64) -> usize {
    let focus = focus.min(targets.len().saturating_sub(1));
    let center = |rect: Rect| {
        (
            i32::from(rect.x + rect.width / 2),
            i32::from(rect.y + rect.height / 2),
        )
    };
    let arrows = [
        (Key::Left, -1, 0),
        (Key::Right, 1, 0),
        (Key::Up, 0, -1),
        (Key::Down, 0, 1),
    ];
    let (Some(&from), Some((_, dx, dy))) = (
        targets.get(focus),
        arrows.into_iter().find(|(key, ..)| key.is_pressed(keys)),
    ) else {
        return focus;
    };
    let (x, y) = center(from);
    let nearest = (0..).zip(targets).filter_map(|(index, &target)| {
        let (tx, ty) = center(target);
        let (main, cross) = (
            (tx - x) * dx + (ty - y) * dy,
            ((tx - x) * dy + (ty - y) * dx).abs(),
        );
        (main > 0).then_some((main + 2 * cross, index))
    });
    let next = focus.wrapping_add_signed(dx as isize);
    nearest
        .min()
        .map(|(_, index)| index)
        .or((dx != 0 && next < targets.len()).then_some(next))
        .unwrap_or(focus)
}
