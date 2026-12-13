use super::settings_controls::{control_width, draw_control};
use super::settings_model::needs_restart;
use super::source_model::{NOT_RUNNING, SourceView};
use crate::config::Config;
use crate::gui::format;
use crate::gui::geom::Rect;
use crate::gui::gfx::{Align, TextStyle};
use crate::gui::model::StatusModel;
use crate::gui::scroll::{self, Scroll};
use crate::gui::tokens::{
    BORDER, LABEL_COL_W, PAGE_PAD_X, PAGE_PAD_Y, RADIUS_CARD, ROW_MIN_H, SECTION_GAP, SETTINGS_MAX_W, SURFACE, TEXT,
    TEXT_MUTED,
};
use crate::gui::ui::{Field, Frame, ScrollId};

const RESTART_NOTE: &str = "The replay buffer restarts to apply this.";
const ROW_PAD_X: f32 = 16.0;
const ROW_PAD_Y: f32 = 10.0;
const NOTE_H: f32 = 22.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Control {
    Seg(Field),
    Switch(Field),
    Encoder,
    Source,
    Shortcut,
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
            _ => None,
        }
    }
}

struct Row {
    label: &'static str,
    helper: Option<String>,
    control: Control,
}

struct Section {
    title: &'static str,
    rows: Vec<Row>,
}

fn row(label: &'static str, control: Control) -> Row {
    Row { label, helper: None, control }
}

fn helped(label: &'static str, helper: String, control: Control) -> Row {
    Row { label, helper: Some(helper), control }
}

#[derive(Default)]
pub struct SettingsPage {
    pub scroll: Scroll,
    pub capturing: bool,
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
    vec![
        Section {
            title: "Recording",
            rows: vec![
                helped("Record", "What Hindsight captures".to_string(), Control::Source),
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
    note_below: bool,
    note: bool,
    sub: Option<&'static str>,
}

fn sub_line(row: &Row, ctx: &SettingsContext) -> Option<&'static str> {
    (row.control == Control::Source && ctx.source.missing).then_some(NOT_RUNNING)
}

fn measure_row(f: &mut Frame, row: &Row, page: &SettingsPage, column_w: f32, ctx: &SettingsContext) -> RowGeometry {
    let label_h = if row.helper.is_some() { 36.0 } else { 20.0 };
    let main_h = f.px((label_h + 2.0 * ROW_PAD_Y).max(ROW_MIN_H));
    let note = row.control.field().is_some_and(|field| needs_restart(field) && page.note == Some(field));
    let note_below = note && {
        let need = control_width(f, &row.control) + f.px(12.0) + f.c.text_width(RESTART_NOTE, TextStyle::Small);
        need > column_w
    };
    RowGeometry { main_h, note_below, note, sub: sub_line(row, ctx) }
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

fn draw_row(f: &mut Frame, row: &Row, g: &RowGeometry, r: Rect, column_x: f32, ctx: &SettingsContext, page: &SettingsPage) {
    let label_x = r.x + f.px(ROW_PAD_X);
    let label_w = f.px(LABEL_COL_W);
    let cy = (r.y + g.main_h / 2.0).round();
    match &row.helper {
        Some(helper) => {
            let top = cy - f.px(18.0);
            f.c.text(row.label, TextStyle::Body, TEXT, Rect::new(label_x, top, label_w, f.px(20.0)), Align::Left);
            let helper_r = Rect::new(label_x, top + f.px(20.0), label_w, f.px(16.0));
            f.c.text(helper, TextStyle::Small, TEXT_MUTED, helper_r, Align::Left);
        }
        None => f.c.text(row.label, TextStyle::Body, TEXT, Rect::new(label_x, cy - f.px(10.0), label_w, f.px(20.0)), Align::Left),
    }
    let column_w = r.right() - f.px(ROW_PAD_X) - column_x;
    let right = draw_control(f, &row.control, column_x, cy, column_w, ctx, page);
    let mut below_y = cy + f.px(18.0);
    if let Some(sub) = g.sub {
        f.c.text(sub, TextStyle::Small, TEXT_MUTED, Rect::new(column_x, below_y, column_w, f.px(18.0)), Align::Left);
        below_y += f.px(NOTE_H);
    }
    if !g.note {
        return;
    }
    let note_r = if g.note_below {
        Rect::new(column_x, below_y, column_w, f.px(18.0))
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
        assert_eq!(all[0].rows[3].helper.as_deref(), Some("About 1.7 GB per 15 minutes"));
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
    }
}
