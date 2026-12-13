use super::geom::Color;

pub const BG: Color = Color::hex(0x111215);
pub const SIDEBAR: Color = Color::hex(0x15171B);
pub const BORDER: Color = Color::hex(0x24272D);
pub const SURFACE: Color = Color::hex(0x1B1D22);
pub const SURFACE_HOVER: Color = Color::hex(0x22252B);
pub const SURFACE_ACTIVE: Color = Color::hex(0x2A2D34);
pub const BORDER_STRONG: Color = Color::hex(0x3A3E46);
pub const STATUS_BUTTON_HOVER: Color = Color::hex(0x31343C);
pub const TEXT: Color = Color::hex(0xECEDEE);
pub const TEXT_MUTED: Color = Color::hex(0x8A8F98);
pub const TEXT_FAINT: Color = Color::hex(0x5A5F68);
pub const ACCENT: Color = Color::hex(0xE5484D);
pub const ACCENT_HOVER: Color = Color::hex(0xEC5D61);
pub const SUCCESS: Color = Color::hex(0x30A46C);
pub const WARNING: Color = Color::hex(0xF0A33A);
pub const WHITE: Color = Color::hex(0xFFFFFF);
pub const BLACK: Color = Color::hex(0x000000);
pub const OVERLAY: Color = Color::hex(0x000000).alpha(0.72);
pub const PLATE: Color = Color::hex(0x17191E);
pub const GLYPH: Color = Color::hex(0xF2F3F5);
pub const HINT_ON_ACCENT: Color = Color::hex(0xFFE4E5);
pub const CAPTION_COLORREF: u32 = 0x0015_1211;

pub const SIDEBAR_W: f32 = 232.0;
pub const PAGE_PAD_X: f32 = 32.0;
pub const PAGE_PAD_Y: f32 = 28.0;
pub const GAP: f32 = 16.0;
pub const CARD_MIN_W: f32 = 260.0;
pub const RADIUS_CARD: f32 = 8.0;
pub const RADIUS_CONTROL: f32 = 6.0;
pub const CONTROL_H: f32 = 32.0;
pub const BUTTON_PAD: f32 = 14.0;
pub const SEGMENT_H: f32 = 30.0;
pub const ROW_MIN_H: f32 = 52.0;
pub const LABEL_COL_W: f32 = 220.0;
pub const SETTINGS_MAX_W: f32 = 820.0;
pub const SECTION_GAP: f32 = 28.0;

pub const DEFAULT_W: f32 = 1180.0;
pub const DEFAULT_H: f32 = 760.0;
pub const MIN_W: f32 = 960.0;
pub const MIN_H: f32 = 620.0;

pub const ANIM_MS: u64 = 120;
pub const SCROLL_MS: u64 = 160;
pub const WHEEL_STEP: f32 = 120.0;
pub const SEEK_STEP: f64 = 5.0;
