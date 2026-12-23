// SPDX-License-Identifier: GPL-3.0-only
//! Settings are store keys holding a little-endian u32: see `setting` and `set_setting`.
/// 0 = Sombre, 1 = Clair
pub const THEME: &[u8] = b"settings/theme";
/// Accent colour: 0 = Bleu, 1 = Violet, 2 = Vert, 3 = Orange, 4 = Rose
pub const ACCENT: &[u8] = b"settings/accent";
/// 0 = Radians, 1 = Degrés, 2 = Grad
pub const ANGLE_UNIT: &[u8] = b"settings/angle_unit";
/// 0 = Décimal, 1 = Scientifique, 2 = Ingénieur
pub const DISPLAY_MODE: &[u8] = b"settings/display_mode";
/// Nombre de chiffres significatifs (1..=14, 0 = défaut 10)
pub const PRECISION: &[u8] = b"settings/precision";
/// 0 = Naturelle, 1 = En ligne
pub const INPUT_FORMAT: &[u8] = b"settings/input_format";
/// 0 = Réel, 1 = Algébrique (a+bi), 2 = Exponentielle (r·e^iθ)
pub const COMPLEX_FORMAT: &[u8] = b"settings/complex_format";
/// 0 = Grand, 1 = Petit
pub const PYTHON_FONT: &[u8] = b"settings/python_font";
/// Language ID: 0 = Français, 1 = English, 2 = Nederlands. English until one is picked.
pub const LANGUAGE: &[u8] = b"settings/language";
/// Luminosité (1..=15, 0 = défaut 8)
pub const BRIGHTNESS: &[u8] = b"settings/brightness";
/// Dernière heure réglée : (heures << 16) | (minutes << 8) | secondes
pub const TIME: &[u8] = b"settings/time";
/// Minutes without a key press before the calculator goes to sleep: 0 = default 5,
/// `u32::MAX` = never. It doesn't while USB powers it.
pub const AUTO_OFF: &[u8] = b"settings/auto_off";
/// 1 = LED green while charging (default), 0 = off.
pub const CHARGING_LED: &[u8] = b"settings/charging_led";
