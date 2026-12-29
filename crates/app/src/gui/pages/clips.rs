use crate::gui::format::{self, Today};
use crate::gui::geom::Rect;
use crate::gui::gfx::{Align, Icon, TextStyle};
use crate::gui::model::{ClipItem, ClipsBackend};
use crate::gui::scroll::{self, Scroll};
use crate::gui::tokens::{
    BLACK, BORDER, CARD_MIN_W, CONTROL_H, GAP, OVERLAY, PAGE_PAD_X, PAGE_PAD_Y, RADIUS_CARD, SURFACE, SURFACE_ACTIVE,
    SURFACE_HOVER, TEXT, TEXT_FAINT, TEXT_MUTED, WHITE,
};
use crate::gui::transfer::Transfers;
use crate::gui::ui::{Frame, Id, ScrollId};
use crate::gui::widgets::{self, Button, Kind};
use crate::notice;

const CARD_BODY_H: f32 = 12.0 + 18.0 + 2.0 + 16.0 + 12.0;
const HEADER_GAP: f32 = 20.0;
const SORT_W: f32 = 132.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SortMode {
    Newest,
    Oldest,
    Longest,
    Largest,
}

impl SortMode {
    pub const ALL: [SortMode; 4] = [SortMode::Newest, SortMode::Oldest, SortMode::Longest, SortMode::Largest];

    pub fn label(self) -> &'static str {
        match self {
            SortMode::Newest => "Newest",
            SortMode::Oldest => "Oldest",
            SortMode::Longest => "Longest",
            SortMode::Largest => "Largest",
        }
    }
}

pub fn sort_clips(items: &mut [ClipItem], mode: SortMode) {
    match mode {
        SortMode::Newest => items.sort_by_key(|c| std::cmp::Reverse(c.created)),
        SortMode::Oldest => items.sort_by_key(|c| c.created),
        SortMode::Longest => items.sort_by(|a, b| b.duration_ms.cmp(&a.duration_ms).then(b.created.cmp(&a.created))),
        SortMode::Largest => items.sort_by(|a, b| b.bytes.cmp(&a.bytes).then(b.created.cmp(&a.created))),
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GridLayout {
    pub cols: usize,
    pub card_w: f32,
    pub thumb_h: f32,
    pub card_h: f32,
    pub gap: f32,
}

impl GridLayout {
    pub fn new(width: f32, scale: f32) -> Self {
        let gap = (GAP * scale).round();
        let min_w = CARD_MIN_W * scale;
        let cols = (((width + gap) / (min_w + gap)).floor() as usize).max(1);
        let card_w = ((width - gap * (cols - 1) as f32) / cols as f32).floor().max(1.0);
        let thumb_h = (card_w * 9.0 / 16.0).round();
        let card_h = thumb_h + (CARD_BODY_H * scale).round();
        Self { cols, card_w, thumb_h, card_h, gap }
    }

    pub fn rows(&self, count: usize) -> usize {
        count.div_ceil(self.cols)
    }

    pub fn content_height(&self, count: usize) -> f32 {
        let rows = self.rows(count) as f32;
        (rows * (self.card_h + self.gap) - self.gap).max(0.0)
    }

    pub fn cell(&self, index: usize, origin_x: f32, origin_y: f32) -> Rect {
        let col = index % self.cols;
        let row = index / self.cols;
        Rect::new(
            origin_x + col as f32 * (self.card_w + self.gap),
            origin_y + row as f32 * (self.card_h + self.gap),
            self.card_w,
            self.card_h,
        )
    }

    pub fn visible_rows(&self, offset: f32, viewport: f32, count: usize) -> std::ops::Range<usize> {
        let stride = self.card_h + self.gap;
        let first = (offset / stride).floor().max(0.0) as usize;
        let last = ((offset + viewport) / stride).ceil() as usize + 1;
        first.min(self.rows(count))..last.min(self.rows(count))
    }
}

pub struct ClipsPage {
    pub items: Vec<ClipItem>,
    pub sort: SortMode,
    pub scroll: Scroll,
    pub active_card: Option<usize>,
}

impl ClipsPage {
    pub fn new() -> Self {
        Self { items: Vec::new(), sort: SortMode::Newest, scroll: Scroll::default(), active_card: None }
    }

    pub fn set_items(&mut self, items: Vec<ClipItem>) {
        self.items = items;
        sort_clips(&mut self.items, self.sort);
    }

    pub fn set_sort(&mut self, sort: SortMode) {
        self.sort = sort;
        sort_clips(&mut self.items, sort);
    }

    pub fn total_bytes(&self) -> u64 {
        self.items.iter().filter(|c| !c.is_remote()).map(|c| c.bytes).sum()
    }
}

pub struct ClipsContext<'a> {
    pub backend: &'a dyn ClipsBackend,
    pub transfers: &'a Transfers,
    pub now: u64,
    pub today: Option<Today>,
    pub shortcut: &'a str,
    pub clip_seconds: u32,
    pub sort_open: bool,
}

pub fn draw(f: &mut Frame, page: &mut ClipsPage, r: Rect, ctx: &ClipsContext) {
    let pad_x = f.px(PAGE_PAD_X);
    let header = Rect::new(r.x + pad_x, r.y + f.px(PAGE_PAD_Y), r.w - 2.0 * pad_x, f.px(CONTROL_H));
    draw_header(f, page, header, ctx);
    let top = header.bottom() + f.px(HEADER_GAP);
    let viewport = Rect::new(r.x, top, r.w, r.bottom() - top);
    if page.items.is_empty() {
        draw_empty(f, viewport, ctx);
        return;
    }
    draw_grid(f, page, viewport, ctx);
}

fn draw_header(f: &mut Frame, page: &ClipsPage, r: Rect, ctx: &ClipsContext) {
    let open = Button::new("Open folder", Kind::Secondary).icon(Icon::Folder);
    let open_w = widgets::button_width(f, &open);
    let open_r = Rect::new(r.right() - open_w, r.y, open_w, r.h);
    let sort_w = f.px(SORT_W);
    let sort_r = Rect::new(open_r.x - f.px(8.0) - sort_w, r.y, sort_w, r.h);
    widgets::dropdown(f, Id::Sort, sort_r, page.sort.label(), ctx.sort_open, SURFACE);
    widgets::button(f, Id::OpenFolder, open_r, &open);
    let (title_h, title_base) = f.c.line_box(TextStyle::Title);
    let baseline = (r.center_y() - title_h / 2.0 + title_base).round();
    let title_w = f.c.text_width("Clips", TextStyle::Title);
    f.c.text_on_baseline("Clips", TextStyle::Title, TEXT, r.x, baseline, title_w + 2.0);
    let meta = format::clips_meta(page.items.len(), page.total_bytes());
    let meta_x = r.x + title_w + f.px(12.0);
    f.c.text_on_baseline(&meta, TextStyle::Body, TEXT_MUTED, meta_x, baseline, (sort_r.x - meta_x - f.px(12.0)).max(0.0));
}

fn draw_empty(f: &mut Frame, area: Rect, ctx: &ClipsContext) {
    let mark = f.px(48.0);
    let block = mark + f.px(16.0) + f.px(22.0) + f.px(4.0) + f.px(20.0);
    let top = (area.center_y() - block / 2.0 - f.px(24.0)).round();
    f.c.mark((area.center_x() - mark / 2.0).round(), top, mark, TEXT_FAINT, TEXT_FAINT, None);
    let title_y = top + mark + f.px(16.0);
    f.c.text("No clips yet", TextStyle::Heading, TEXT, Rect::new(area.x, title_y, area.w, f.px(22.0)), Align::Center);
    let body = format!(
        "Press {} or a Stream Deck key to save the last {}.",
        ctx.shortcut,
        notice::duration_words(ctx.clip_seconds)
    );
    let body_y = title_y + f.px(26.0);
    f.c.text(&body, TextStyle::Body, TEXT_MUTED, Rect::new(area.x, body_y, area.w, f.px(20.0)), Align::Center);
}

fn draw_grid(f: &mut Frame, page: &mut ClipsPage, viewport: Rect, ctx: &ClipsContext) {
    let pad_x = f.px(PAGE_PAD_X);
    let bottom_pad = f.px(32.0);
    let layout = GridLayout::new(viewport.w - 2.0 * pad_x, f.c.scale);
    page.scroll.set_extent(layout.content_height(page.items.len()) + bottom_pad, viewport.h);
    scroll::animate(f, ScrollId::Grid, &mut page.scroll);
    let offset = page.scroll.offset.round();
    let rows = layout.visible_rows(offset, viewport.h, page.items.len());
    let origin_x = viewport.x + pad_x;
    let origin_y = viewport.y - offset;
    let items = &page.items;
    let active = page.active_card;
    f.with_clip(viewport, |f| {
        let first = rows.start * layout.cols;
        let last = (rows.end * layout.cols).min(items.len());
        for (index, item) in items.iter().enumerate().take(last).skip(first) {
            let cell = layout.cell(index, origin_x, origin_y);
            draw_card(f, index, item, cell, layout.thumb_h, ctx, active == Some(index));
        }
    });
    scroll::draw_scrollbar(f, ScrollId::Grid, viewport, &page.scroll);
}

fn draw_card(f: &mut Frame, index: usize, item: &ClipItem, r: Rect, thumb_h: f32, ctx: &ClipsContext, active: bool) {
    let id = Id::Card(index);
    let t = f.hover(id).max(if active { 1.0 } else { 0.0 });
    f.hit(id, r);
    let radius = f.px(RADIUS_CARD);
    f.c.outline(r, radius, SURFACE.mix(SURFACE_HOVER, t), BORDER);
    let b = f.c.line_w();
    let thumb = Rect::new(r.x + b, r.y + b, r.w - 2.0 * b, thumb_h);
    let inner_radius = radius - b;
    f.c.push_clip(thumb);
    f.c.fill_round(thumb.with_h(thumb.h + inner_radius), inner_radius, BLACK);
    f.c.pop_clip();
    let backend = ctx.backend;
    let shown = f.c.thumbnail(&item.path, thumb, inner_radius, || backend.thumbnail(&item.path));
    if !shown {
        f.c.push_clip(thumb);
        f.c.fill_round(thumb.with_h(thumb.h + inner_radius), inner_radius, SURFACE_ACTIVE);
        f.c.pop_clip();
    }
    if item.duration_ms > 0 {
        draw_badge(f, thumb, &format::clock(item.duration_ms / 1000), Corner::BottomRight);
    }
    if let Some(tag) = card_tag(item, ctx) {
        draw_badge(f, thumb, &tag, Corner::TopLeft);
    }
    if t > 0.0 {
        let size = f.px(44.0);
        f.c.circle(thumb.center_x(), thumb.center_y(), size / 2.0, OVERLAY.alpha(OVERLAY.a * t));
        let icon = f.px(18.0);
        let x = (thumb.center_x() - icon / 2.0 + f.px(1.0)).round();
        f.c.icon(Icon::Play, x, (thumb.center_y() - icon / 2.0).round(), icon, WHITE.alpha(t));
    }
    let pad = f.px(12.0);
    let text_x = r.x + pad;
    let text_w = r.w - 2.0 * pad;
    let title_y = thumb.bottom() + pad;
    f.c.text(&item.title, TextStyle::Strong, TEXT, Rect::new(text_x, title_y, text_w, f.px(18.0)), Align::Left);
    let meta = format::card_meta(item.created, item.bytes, ctx.today);
    let meta_r = Rect::new(text_x, title_y + f.px(20.0), text_w, f.px(16.0));
    f.c.text(&meta, TextStyle::Small, TEXT_MUTED, meta_r, Align::Left);
    f.focus_ring(id, r, radius);
}

fn card_tag(item: &ClipItem, ctx: &ClipsContext) -> Option<String> {
    let downloading = ctx.transfers.download_label(&item.path);
    downloading.or_else(|| item.upload.map(|upload| format::upload_tag(upload, ctx.now)))
}

#[derive(Clone, Copy)]
enum Corner {
    TopLeft,
    BottomRight,
}

fn draw_badge(f: &mut Frame, thumb: Rect, label: &str, corner: Corner) {
    let w = f.c.text_width(label, TextStyle::Badge) + 2.0 * f.px(6.0);
    let h = f.px(20.0);
    let inset = f.px(8.0);
    let badge = match corner {
        Corner::TopLeft => Rect::new(thumb.x + inset, thumb.y + inset, w, h),
        Corner::BottomRight => Rect::new(thumb.right() - inset - w, thumb.bottom() - inset - h, w, h),
    };
    f.c.fill_round(badge, f.px(4.0), OVERLAY);
    f.c.text(label, TextStyle::Badge, WHITE, badge, Align::Center);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gui::model::Upload;
    use std::path::PathBuf;
    use std::time::{Duration, UNIX_EPOCH};

    fn clip(n: u64, duration: u64, bytes: u64) -> ClipItem {
        ClipItem {
            path: PathBuf::from(format!("{n}.mp4")),
            title: n.to_string(),
            created: UNIX_EPOCH + Duration::from_secs(n),
            bytes,
            duration_ms: duration,
            upload: None,
        }
    }

    #[test]
    fn clips_only_on_the_server_do_not_count_as_disk_space() {
        let remote = ClipItem { upload: Some(Upload { expires_at: 9, local: false }), ..clip(1, 5, 300) };
        let uploaded = ClipItem { upload: Some(Upload { expires_at: 9, local: true }), ..clip(2, 5, 200) };
        let mut page = ClipsPage::new();
        page.set_items(vec![remote, uploaded, clip(3, 5, 100)]);
        assert_eq!(page.items.len(), 3);
        assert_eq!(page.total_bytes(), 300);
    }

    #[test]
    fn columns_follow_minimum_card_width() {
        assert_eq!(GridLayout::new(884.0, 1.0).cols, 3);
        assert_eq!(GridLayout::new(500.0, 1.0).cols, 1);
        assert_eq!(GridLayout::new(1200.0, 1.0).cols, 4);
        assert_eq!(GridLayout::new(100.0, 1.0).cols, 1);
        let layout = GridLayout::new(884.0, 1.0);
        assert_eq!(layout.card_w, 284.0);
        assert_eq!(layout.thumb_h, 160.0);
    }

    #[test]
    fn content_height_and_visible_rows() {
        let layout = GridLayout::new(884.0, 1.0);
        let stride = layout.card_h + layout.gap;
        assert_eq!(layout.content_height(0), 0.0);
        assert_eq!(layout.content_height(7), 3.0 * stride - layout.gap);
        assert_eq!(layout.visible_rows(0.0, stride * 1.5, 30), 0..3);
        assert_eq!(layout.visible_rows(stride * 9.5, stride, 30), 9..10);
    }

    #[test]
    fn sorting_modes() {
        let mut items = vec![clip(1, 5, 300), clip(3, 9, 100), clip(2, 9, 200)];
        sort_clips(&mut items, SortMode::Newest);
        assert_eq!(items.iter().map(|c| c.title.as_str()).collect::<Vec<_>>(), ["3", "2", "1"]);
        sort_clips(&mut items, SortMode::Oldest);
        assert_eq!(items[0].title, "1");
        sort_clips(&mut items, SortMode::Longest);
        assert_eq!(items[0].title, "3");
        sort_clips(&mut items, SortMode::Largest);
        assert_eq!(items[0].title, "1");
    }
}
