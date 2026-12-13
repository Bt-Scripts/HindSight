use super::geom::Rect;
use super::gfx::{Align, Icon, TextStyle};
use super::model::{AppChoice, ScreenChoice};
use super::pages::source_model::{SourceLists, SourceRow, display_title};
use super::pages::source_picker::{app_glyph, name_and_detail, screen_glyph};
use super::scroll::{self, Scroll};
use super::tokens::{BORDER_STRONG, RADIUS_CARD, SURFACE_ACTIVE, SURFACE_HOVER, TEXT, TEXT_MUTED};
use super::ui::{Frame, Id, ScrollId};
use super::widgets::{self, Button, Kind};

const WIDTH: f32 = 380.0;
const PAD: f32 = 4.0;
const LABEL_H: f32 = 30.0;
const ROW_H: f32 = 36.0;
const GROUP_GAP: f32 = 6.0;
const FOOTER_H: f32 = 44.0;
const MAX_LIST_H: f32 = 380.0;
const GAP: f32 = 4.0;
const MARGIN: f32 = 8.0;
const COLUMN: f32 = 20.0;
const APP_ICON: f32 = 20.0;
const SCREEN_ICON: f32 = 16.0;
const EMPTY_APPS: &str = "No open applications";
const MAX_ROWS: usize = u8::MAX as usize;

#[derive(Clone, Debug, PartialEq)]
pub struct SourcesPopover {
    pub anchor: Rect,
    pub lists: SourceLists,
    pub selected: Option<SourceRow>,
    pub scroll: Scroll,
}

impl SourcesPopover {
    pub fn new(anchor: Rect, lists: SourceLists, selected: Option<SourceRow>) -> Self {
        Self { anchor, lists, selected, scroll: Scroll::default() }
    }

    pub fn with_lists(&self, lists: SourceLists, selected: Option<SourceRow>) -> Self {
        Self { lists, selected, ..self.clone() }
    }
}

fn shown(count: usize) -> usize {
    count.min(MAX_ROWS)
}

pub fn content_units(screens: usize, apps: usize) -> f32 {
    let app_rows = shown(apps).max(1) as f32;
    2.0 * PAD + 2.0 * LABEL_H + GROUP_GAP + ROW_H * (shown(screens) as f32 + app_rows)
}

pub fn place(anchor: Rect, w: f32, h: f32, client: Rect, gap: f32, margin: f32) -> Rect {
    let below = anchor.bottom() + gap;
    let fits_below = below + h <= client.bottom() - margin;
    let y = if fits_below || anchor.y - gap - h < client.y + margin { below } else { anchor.y - gap - h };
    let x = anchor.x.min(client.right() - margin - w).max(client.x + margin);
    let y = y.min(client.bottom() - margin - h).max(client.y + margin);
    Rect::new(x.round(), y.round(), w.round(), h.round())
}

fn layout(f: &Frame, pop: &SourcesPopover, client: Rect) -> (Rect, f32, f32) {
    let w = pop.anchor.w.max(f.px(WIDTH));
    let content = f.px(content_units(pop.lists.screens.len(), pop.lists.apps.len()));
    let (gap, margin, footer) = (f.px(GAP), f.px(MARGIN), f.px(FOOTER_H));
    let below = client.bottom() - margin - pop.anchor.bottom() - gap;
    let above = pop.anchor.y - gap - margin - client.y;
    let room = below.max(above) - footer;
    let list_h = content.min(f.px(MAX_LIST_H)).min(room).max(f.px(ROW_H));
    (place(pop.anchor, w, list_h + footer, client, gap, margin), list_h, content)
}

pub fn draw(f: &mut Frame, pop: &mut SourcesPopover, client: Rect) {
    let (r, list_h, content) = layout(f, pop, client);
    f.hit_passive(Id::Popover, r);
    f.c.outline(r, f.px(RADIUS_CARD), SURFACE_HOVER, BORDER_STRONG);
    scroll::animate(f, ScrollId::Sources, &mut pop.scroll);
    let line = f.c.line_w();
    let viewport = Rect::new(r.x + line, r.y + line, r.w - 2.0 * line, list_h - line);
    let top = r.y - pop.scroll.offset.round();
    let state: &SourcesPopover = pop;
    f.with_clip(viewport, |f| draw_list(f, state, r.x, top, r.w));
    pop.scroll.set_extent(content, list_h);
    scroll::draw_scrollbar(f, ScrollId::Sources, viewport, &pop.scroll);
    draw_footer(f, Rect::new(r.x, r.y + list_h, r.w, r.h - list_h));
}

fn draw_list(f: &mut Frame, pop: &SourcesPopover, x: f32, top: f32, w: f32) {
    let pad = f.px(PAD);
    let row_x = x + pad;
    let row_w = w - 2.0 * pad;
    let mut y = top + pad;
    y = section_label(f, "Screens", row_x, y, row_w);
    for (i, screen) in pop.lists.screens.iter().take(MAX_ROWS).enumerate() {
        let row = Rect::new(row_x, y, row_w, f.px(ROW_H));
        screen_row(f, i, row, screen, pop.selected == Some(SourceRow::Screen(i)));
        y += row.h;
    }
    y = section_label(f, "Applications", row_x, y + f.px(GROUP_GAP), row_w);
    if pop.lists.apps.is_empty() {
        let text_x = row_x + f.px(8.0);
        f.c.text(EMPTY_APPS, TextStyle::Body, TEXT_MUTED, Rect::new(text_x, y, row_w - f.px(16.0), f.px(ROW_H)), Align::Left);
    }
    for (i, app) in pop.lists.apps.iter().take(MAX_ROWS).enumerate() {
        let row = Rect::new(row_x, y, row_w, f.px(ROW_H));
        app_row(f, i, row, app, pop.selected == Some(SourceRow::App(i)));
        y += row.h;
    }
}

fn section_label(f: &mut Frame, title: &str, x: f32, y: f32, w: f32) -> f32 {
    let h = f.px(LABEL_H);
    let text = title.to_uppercase();
    let label = Rect::new(x + f.px(8.0), y + f.px(10.0), w - f.px(16.0), f.px(16.0));
    f.c.text(&text, TextStyle::Label, TEXT_MUTED, label, Align::Left);
    y + h
}

struct RowParts {
    text: Rect,
    column_x: f32,
}

fn row_frame(f: &mut Frame, id: Id, row: Rect, selected: bool) -> RowParts {
    let t = f.hover(id);
    f.hit(id, row);
    f.c.fill_round(row, f.px(4.0), SURFACE_ACTIVE.alpha(t));
    let size = f.px(16.0);
    let right = row.right() - f.px(8.0);
    if selected {
        f.c.icon(Icon::Check, right - size, (row.center_y() - size / 2.0).round(), size, TEXT);
    }
    f.focus_ring(id, row, f.px(4.0));
    let column_x = row.x + f.px(8.0);
    let text_x = column_x + f.px(COLUMN) + f.px(10.0);
    let text_right = right - size - f.px(10.0);
    RowParts { text: Rect::new(text_x, row.y, (text_right - text_x).max(0.0), row.h), column_x }
}

fn screen_row(f: &mut Frame, i: usize, row: Rect, screen: &ScreenChoice, selected: bool) {
    let parts = row_frame(f, Id::SourceScreen(i as u8), row, selected);
    let size = f.px(SCREEN_ICON);
    screen_glyph(f, parts.column_x + (f.px(COLUMN) - size) / 2.0, row.center_y(), size);
    name_and_detail(f, &screen.name, &screen.detail, parts.text, true);
}

fn app_row(f: &mut Frame, i: usize, row: Rect, app: &AppChoice, selected: bool) {
    let parts = row_frame(f, Id::SourceApp(i as u8), row, selected);
    let size = f.px(APP_ICON);
    app_glyph(f, &app.exe, app.icon.as_ref(), parts.column_x + (f.px(COLUMN) - size) / 2.0, row.center_y(), size);
    name_and_detail(f, display_title(app), &app.detail, parts.text, true);
}

fn draw_footer(f: &mut Frame, r: Rect) {
    f.c.hline(r.x, r.y, r.w, BORDER_STRONG);
    let refresh = Button::new("Refresh", Kind::Ghost);
    let w = widgets::button_width(f, &refresh);
    let h = f.px(32.0);
    let x = r.right() - f.px(PAD + 4.0) - w;
    let y = (r.y + (r.h - h) / 2.0).round();
    widgets::button(f, Id::SourcesRefresh, Rect::new(x, y, w, h), &refresh);
}

#[cfg(test)]
mod tests {
    use super::*;

    const CLIENT: Rect = Rect::new(0.0, 0.0, 1000.0, 700.0);

    #[test]
    fn opens_below_when_there_is_room() {
        let anchor = Rect::new(500.0, 100.0, 300.0, 32.0);
        let r = place(anchor, 380.0, 300.0, CLIENT, 4.0, 8.0);
        assert_eq!((r.x, r.y), (500.0, 136.0));
    }

    #[test]
    fn flips_above_near_the_bottom() {
        let anchor = Rect::new(100.0, 600.0, 300.0, 32.0);
        let r = place(anchor, 380.0, 300.0, CLIENT, 4.0, 8.0);
        assert_eq!(r.y, 296.0);
    }

    #[test]
    fn stays_inside_the_client() {
        let anchor = Rect::new(900.0, 100.0, 300.0, 32.0);
        let r = place(anchor, 380.0, 300.0, CLIENT, 4.0, 8.0);
        assert_eq!(r.right(), 992.0);
    }

    #[test]
    fn empty_app_list_keeps_one_row_for_the_hint() {
        assert_eq!(content_units(2, 0), content_units(2, 1));
        assert!(content_units(2, 6) > content_units(2, 1));
    }

    #[test]
    fn refresh_keeps_anchor_and_scroll() {
        let mut pop = SourcesPopover::new(Rect::new(1.0, 2.0, 3.0, 4.0), SourceLists::default(), None);
        pop.scroll.target = 40.0;
        let next = pop.with_lists(SourceLists::default(), Some(SourceRow::Screen(0)));
        assert_eq!(next.anchor, pop.anchor);
        assert_eq!(next.scroll.target, 40.0);
        assert_eq!(next.selected, Some(SourceRow::Screen(0)));
    }
}
