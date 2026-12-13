use super::settings_controls::{control_width, draw_control};
use super::settings_model::{autosave_enabled, autosave_length_enabled, needs_restart, ptt_enabled, ptt_key_enabled};
use super::source_model::{NOT_RUNNING, SourceView};
use crate::config::Config;
use crate::gui::format;
use crate::gui::geom::Rect;
use crate::gui::gfx::{Align, TextStyle};
use crate::gui::model::StatusModel;
use crate::gui::scroll::{self, Scroll};
use crate::gui::tokens::{
    BORDER, CONTROL_H, LABEL_COL_W, PAGE_PAD_X, PAGE_PAD_Y, RADIUS_CARD, ROW_MIN_H, SECTION_GAP, SETTINGS_MAX_W, SURFACE, TEXT,
    TEXT_FAINT, TEXT_MUTED,
};
use crate::gui::ui::{Field, Frame, ScrollId};

const RESTART_NOTE: &str = "The replay buffer restarts to apply this.";
const ROW_PAD_X: f32 = 16.0;
const ROW_PAD_Y: f32 = 10.0;
const NOTE_H: f32 = 22.0;
const STACK_GAP: f32 = 10.0;
const AUTOSAVE_HELPER: &str = "Only when recording an application";
const PICK_APP_HELPER: &str = "Pick an application above to use this";
const PTT_HELPER: &str = "Record the mic only while the key is held";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Control {
    Seg(Field),
    Switch(Field),
    Encoder,
    Source,
    Autosave,
    AutosaveLength,
    Shortcut,
    PushToTalk,
    PttKey,
    Folder,
    Deck,
    Plugin,
    Logs,
    ConfigFile,
    About,
}

impl Control {
    fn field(&self) -> Option<Field> {
        match self {
            Control::Seg(f) | Control::Switch(f) => Some(*f),
            Control::Encoder => Some(Field::Encoder),
            Control::Source => Some(Field::Source),
            Control::Autosave => Some(Field::Autosave),
            Control::AutosaveLength => Some(Field::AutosaveLength),
            Control::PushToTalk => Some(Field::PushToTalk),
            _ => None,
        }
    }
}

struct Row {
    label: &'static str,
    helper: Option<String>,
    control: Control,
    disabled: bool,
}

struct Section {
    title: &'static str,
    rows: Vec<Row>,
}

fn row(label: &'static str, control: Control) -> Row {
    Row { label, helper: None, control, disabled: false }
}

fn helped(label: &'static str, helper: String, control: Control) -> Row {
    Row { label, helper: Some(helper), control, disabled: false }
}

fn autosave_rows(config: &Config) -> [Row; 2] {
    let app = autosave_enabled(config);
    let toggle_helper = if app { AUTOSAVE_HELPER } else { PICK_APP_HELPER };
    [
        Row { disabled: !app, ..helped("Save when the app closes", toggle_helper.to_string(), Control::Autosave) },
        Row {
            helper: (!app).then(|| PICK_APP_HELPER.to_string()),
            disabled: !autosave_length_enabled(config),
            ..row("Clip length", Control::AutosaveLength)
        },
    ]
}

#[derive(Default)]
pub struct SettingsPage {
    pub scroll: Scroll,
    pub capturing: bool,
    pub capturing_ptt: bool,
    pub capture_hint: Option<String>,
    pub note: Option<Field>,
}

pub struct SettingsContext<'a> {
    pub config: &'a Config,
    pub status: &'a StatusModel,
    pub clips_dir: &'a str,
    pub encoder_open: bool,
    pub source: &'a SourceView,
    pub source_open: bool,
    pub version: &'a str,
}

fn sections(config: &Config) -> Vec<Section> {
    let quality = format!("About {:.1} GB per 15 minutes", format::recording_gb(config.video.bitrate_kbps, 15));
    let buffer = format!(
        "Uses about {:.1} GB of disk space",
        format::buffer_gb(config.video.bitrate_kbps, config.buffer.minutes)
    );
    let [autosave, autosave_length] = autosave_rows(config);
    vec![
        Section {
            title: "Recording",
            rows: vec![
                helped("Record", "What Hindsight captures".to_string(), Control::Source),
                autosave,
                autosave_length,
                row("Resolution", Control::Seg(Field::Resolution)),
                row("Frame rate", Control::Seg(Field::FrameRate)),
                helped("Quality", quality, Control::Seg(Field::Quality)),
                row("Encoder", Control::Encoder),
                row("Capture mouse cursor", Control::Switch(Field::Cursor)),
            ],
        },
        Section { title: "Replay buffer", rows: vec![helped("Length", buffer, Control::Seg(Field::Buffer))] },
        Section {
            title: "Audio",
            rows: vec![
                row("Desktop audio", Control::Switch(Field::Desktop)),
                row("Microphone", Control::Switch(Field::Microphone)),
                Row {
                    disabled: !ptt_enabled(config),
                    ..helped("Push to talk", PTT_HELPER.to_string(), Control::PushToTalk)
                },
                Row { disabled: !ptt_key_enabled(config), ..row("Push-to-talk key", Control::PttKey) },
                row("Audio quality", Control::Seg(Field::AudioQuality)),
            ],
        },
        Section {
            title: "Shortcut",
            rows: vec![row("Save clip", Control::Shortcut), row("Clip length", Control::Seg(Field::ClipLength))],
        },
        Section { title: "Storage", rows: vec![row("Clips folder", Control::Folder)] },
        Section {
            title: "Stream Deck",
            rows: vec![
                row("Status", Control::Deck),
                helped("Plugin", "Pairing is automatic on this PC.".to_string(), Control::Plugin),
            ],
        },
        Section {
            title: "General",
            rows: vec![
                row("Start with Windows", Control::Switch(Field::StartWithWindows)),
                row("Logs", Control::Logs),
                row("Settings file", Control::ConfigFile),
                row("About", Control::About),
            ],
        },
    ]
}

struct RowGeometry {
    main_h: f32,
    label_h: f32,
    stacked: bool,
    note_below: bool,
    note: bool,
    sub: Option<&'static str>,
}

fn sub_line(row: &Row, ctx: &SettingsContext) -> Option<&'static str> {
    (row.control == Control::Source && ctx.source.missing).then_some(NOT_RUNNING)
}

fn measure_row(f: &mut Frame, row: &Row, page: &SettingsPage, column_w: f32, ctx: &SettingsContext) -> RowGeometry {
    let label_h = if row.helper.is_some() { 36.0 } else { 20.0 };
    let control_w = control_width(f, &row.control);
    let stacked = control_w > column_w;
    let main_h = if stacked {
        f.px(label_h + STACK_GAP + CONTROL_H + 2.0 * ROW_PAD_Y)
    } else {
        f.px((label_h + 2.0 * ROW_PAD_Y).max(ROW_MIN_H))
    };
    let note = row.control.field().is_some_and(|field| needs_restart(field) && page.note == Some(field));
    let note_below = note && (stacked || control_w + f.px(12.0) + f.c.text_width(RESTART_NOTE, TextStyle::Small) > column_w);
    RowGeometry { main_h, label_h, stacked, note_below, note, sub: sub_line(row, ctx) }
}

impl RowGeometry {
    fn below_lines(&self) -> f32 {
        f32::from(u8::from(self.note_below) + u8::from(self.sub.is_some()))
    }

    fn height(&self, f: &Frame) -> f32 {
        self.main_h + f.px(NOTE_H) * self.below_lines()
    }
}

pub fn draw(f: &mut Frame, page: &mut SettingsPage, r: Rect, ctx: &SettingsContext) {
    scroll::animate(f, ScrollId::Settings, &mut page.scroll);
    let pad_x = f.px(PAGE_PAD_X);
    let width = (r.w - 2.0 * pad_x).min(f.px(SETTINGS_MAX_W));
    let x = r.x + pad_x;
    let top = r.y + f.px(PAGE_PAD_Y) - page.scroll.offset.round();
    let all = sections(ctx.config);
    let state: &SettingsPage = page;
    let mut bottom = top;
    f.with_clip(r, |f| {
        let title_h = f.px(28.0);
        f.c.text("Settings", TextStyle::Title, TEXT, Rect::new(x, top, width, title_h), Align::Left);
        let mut y = top + title_h + f.px(24.0);
        for section in &all {
            y = draw_section(f, section, x, y, width, ctx, state) + f.px(SECTION_GAP);
        }
        bottom = y;
    });
    let content = bottom - top + f.px(PAGE_PAD_Y + 12.0);
    page.scroll.set_extent(content, r.h);
    scroll::draw_scrollbar(f, ScrollId::Settings, r, &page.scroll);
}

fn draw_section(f: &mut Frame, section: &Section, x: f32, y: f32, w: f32, ctx: &SettingsContext, page: &SettingsPage) -> f32 {
    let label_h = f.px(16.0);
    let title = section.title.to_uppercase();
    f.c.text(&title, TextStyle::Label, TEXT_MUTED, Rect::new(x, y, w, label_h), Align::Left);
    let card_y = y + label_h + f.px(8.0);
    let column_x = x + f.px(ROW_PAD_X + LABEL_COL_W + 16.0);
    let column_w = x + w - f.px(ROW_PAD_X) - column_x;
    let rows: Vec<RowGeometry> = section.rows.iter().map(|row| measure_row(f, row, page, column_w, ctx)).collect();
    let card_h: f32 = rows.iter().map(|g| g.height(f)).sum::<f32>() + 2.0 * f.c.line_w();
    f.c.outline(Rect::new(x, card_y, w, card_h), f.px(RADIUS_CARD), SURFACE, BORDER);
    let mut ry = card_y + f.c.line_w();
    for (i, (row, geometry)) in section.rows.iter().zip(&rows).enumerate() {
        if i > 0 {
            f.c.hline(x, ry, w, BORDER);
        }
        draw_row(f, row, geometry, Rect::new(x, ry, w, geometry.height(f)), column_x, ctx, page);
        ry += geometry.height(f);
    }
    card_y + card_h
}

fn row_anchors(f: &Frame, g: &RowGeometry, r: Rect, column_x: f32) -> (f32, f32, f32) {
    if !g.stacked {
        let cy = (r.y + g.main_h / 2.0).round();
        return (cy, cy, column_x);
    }
    let block = f.px(g.label_h);
    let label_cy = (r.y + f.px(ROW_PAD_Y) + block / 2.0).round();
    let cy = (r.y + f.px(ROW_PAD_Y) + block + f.px(STACK_GAP) + f.px(CONTROL_H) / 2.0).round();
    (label_cy, cy, r.x + f.px(ROW_PAD_X))
}

fn draw_label(f: &mut Frame, row: &Row, x: f32, cy: f32) {
    let w = f.px(LABEL_COL_W);
    let (label_color, helper_color) = if row.disabled { (TEXT_FAINT, TEXT_FAINT) } else { (TEXT, TEXT_MUTED) };
    match &row.helper {
        Some(helper) => {
            let top = cy - f.px(18.0);
            f.c.text(row.label, TextStyle::Body, label_color, Rect::new(x, top, w, f.px(20.0)), Align::Left);
            let helper_r = Rect::new(x, top + f.px(20.0), w, f.px(16.0));
            f.c.text(helper, TextStyle::Small, helper_color, helper_r, Align::Left);
        }
        None => f.c.text(row.label, TextStyle::Body, label_color, Rect::new(x, cy - f.px(10.0), w, f.px(20.0)), Align::Left),
    }
}

fn draw_row(f: &mut Frame, row: &Row, g: &RowGeometry, r: Rect, column_x: f32, ctx: &SettingsContext, page: &SettingsPage) {
    let (label_cy, cy, control_x) = row_anchors(f, g, r, column_x);
    draw_label(f, row, r.x + f.px(ROW_PAD_X), label_cy);
    let column_w = r.right() - f.px(ROW_PAD_X) - control_x;
    let right = draw_control(f, &row.control, control_x, cy, column_w, ctx, page);
    let mut below_y = cy + f.px(18.0);
    if let Some(sub) = g.sub {
        f.c.text(sub, TextStyle::Small, TEXT_MUTED, Rect::new(control_x, below_y, column_w, f.px(18.0)), Align::Left);
        below_y += f.px(NOTE_H);
    }
    if !g.note {
        return;
    }
    let note_r = if g.note_below {
        Rect::new(control_x, below_y, column_w, f.px(18.0))
    } else {
        let nx = right + f.px(12.0);
        Rect::new(nx, cy - f.px(9.0), (r.right() - f.px(ROW_PAD_X) - nx).max(0.0), f.px(18.0))
    };
    f.c.text(RESTART_NOTE, TextStyle::Small, TEXT_MUTED, note_r, Align::Left);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sections_follow_spec_order() {
        let titles: Vec<&str> = sections(&Config::default()).iter().map(|s| s.title).collect();
        assert_eq!(titles, ["Recording", "Replay buffer", "Audio", "Shortcut", "Storage", "Stream Deck", "General"]);
    }

    #[test]
    fn helpers_show_estimates() {
        let all = sections(&Config::default());
        assert_eq!(all[0].rows[5].helper.as_deref(), Some("About 1.7 GB per 15 minutes"));
        assert_eq!(all[1].rows[0].helper.as_deref(), Some("Uses about 1.9 GB of disk space"));
    }

    #[test]
    fn record_row_comes_first() {
        let all = sections(&Config::default());
        let first = &all[0].rows[0];
        assert_eq!(first.label, "Record");
        assert_eq!(first.helper.as_deref(), Some("What Hindsight captures"));
        assert_eq!(first.control, Control::Source);
    }

    #[test]
    fn restart_fields_map_from_controls() {
        assert_eq!(Control::Source.field(), Some(Field::Source));
        assert_eq!(Control::Encoder.field(), Some(Field::Encoder));
        assert_eq!(Control::Logs.field(), None);
        assert_eq!(Control::Autosave.field(), Some(Field::Autosave));
    }

    fn app_config() -> Config {
        Config { capture: crate::config::Capture::window("valorant.exe", "VALORANT"), ..Config::default() }
    }

    #[test]
    fn autosave_rows_follow_the_record_row() {
        let all = sections(&app_config());
        let rows = &all[0].rows;
        assert_eq!(rows[1].label, "Save when the app closes");
        assert_eq!(rows[1].helper.as_deref(), Some("Only when recording an application"));
        assert_eq!(rows[1].control, Control::Autosave);
        assert!(!rows[1].disabled);
        assert_eq!(rows[2].label, "Clip length");
        assert_eq!(rows[2].control, Control::AutosaveLength);
        assert_eq!(rows[2].helper, None);
        assert!(!rows[2].disabled);
    }

    #[test]
    fn screen_target_disables_both_autosave_rows() {
        let all = sections(&Config::default());
        let rows = &all[0].rows;
        assert!(rows[1].disabled && rows[2].disabled);
        assert_eq!(rows[1].helper.as_deref(), Some("Pick an application above to use this"));
        assert_eq!(rows[2].helper.as_deref(), Some("Pick an application above to use this"));
    }

    #[test]
    fn toggle_off_disables_only_the_clip_length() {
        let base = app_config();
        let off = Config {
            capture: crate::config::Capture { autosave_on_close: false, ..base.capture.clone() },
            ..base
        };
        let all = sections(&off);
        assert!(!all[0].rows[1].disabled);
        assert!(all[0].rows[2].disabled);
        assert_eq!(all[0].rows[2].helper, None);
    }
}
