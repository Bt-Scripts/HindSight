use std::path::PathBuf;

use super::geom::Rect;
use super::gfx::{Align, Icon, TextStyle};
use super::pages::clips::SortMode;
use super::sources_popover::{self, SourcesPopover};
use super::tokens::{ACCENT, BORDER_STRONG, OVERLAY, RADIUS_CARD, SURFACE, SURFACE_ACTIVE, SURFACE_HOVER, TEXT, TEXT_MUTED};
use super::ui::{Frame, Id};
use super::widgets::{self, Button, Kind};
use crate::config::EncoderChoice;

const ITEM_H: f32 = 32.0;
const MENU_PAD: f32 = 4.0;
const SEP_H: f32 = 9.0;
const DIALOG_W: f32 = 400.0;
const DIALOG_PAD: f32 = 20.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MenuAction {
    Sort(SortMode),
    Encoder(EncoderChoice),
    Play(usize),
    Reveal(usize),
    Copy(usize),
    Share(usize),
    Delete(usize),
}

#[derive(Clone, Debug, PartialEq)]
pub struct MenuItem {
    pub label: String,
    pub icon: Option<Icon>,
    pub checked: bool,
    pub danger: bool,
    pub separator_before: bool,
    pub action: MenuAction,
}

impl MenuItem {
    pub fn new(label: &str, action: MenuAction) -> Self {
        Self { label: label.to_string(), icon: None, checked: false, danger: false, separator_before: false, action }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Menu {
    pub items: Vec<MenuItem>,
    pub anchor: Rect,
    pub below: bool,
    pub min_width: f32,
    pub highlight: Option<usize>,
    pub owner: Option<Id>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum DialogAction {
    Delete(PathBuf),
    ForgetUpload(PathBuf),
    ReplaceWithTrim,
    Dismiss,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Dialog {
    pub title: String,
    pub emphasis: String,
    pub body: String,
    pub confirm: Option<String>,
    pub action: DialogAction,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Overlay {
    Menu(Menu),
    Dialog(Dialog),
    Sources(SourcesPopover),
}

impl Overlay {
    pub fn owner(&self) -> Option<Id> {
        match self {
            Overlay::Menu(menu) => menu.owner,
            Overlay::Dialog(_) => None,
            Overlay::Sources(_) => Some(Id::Source),
        }
    }
}

pub fn draw(f: &mut Frame, overlay: &mut Overlay, client: Rect) {
    f.input.begin_modal(client);
    match overlay {
        Overlay::Menu(menu) => draw_menu(f, menu, client),
        Overlay::Dialog(dialog) => draw_dialog(f, dialog, client),
        Overlay::Sources(popover) => sources_popover::draw(f, popover, client),
    }
}

fn item_extent(f: &mut Frame, item: &MenuItem) -> f32 {
    let icon = if item.icon.is_some() { f.px(26.0) } else { 0.0 };
    let check = if item.checked { f.px(36.0) } else { 0.0 };
    f.c.text_width(&item.label, TextStyle::Body) + icon + check + 2.0 * f.px(8.0)
}

pub fn menu_rect(f: &mut Frame, menu: &Menu, client: Rect) -> Rect {
    let pad = f.px(MENU_PAD);
    let widest = menu.items.iter().map(|i| item_extent(f, i)).fold(0.0, f32::max);
    let w = (widest + 2.0 * pad).max(menu.min_width).round();
    let seps = menu.items.iter().filter(|i| i.separator_before).count() as f32;
    let h = 2.0 * pad + f.px(ITEM_H) * menu.items.len() as f32 + f.px(SEP_H) * seps;
    let margin = f.px(8.0);
    let (x, y) = if menu.below {
        let y = menu.anchor.bottom() + f.px(4.0);
        let flipped = if y + h > client.bottom() - margin { menu.anchor.y - f.px(4.0) - h } else { y };
        (menu.anchor.x, flipped)
    } else {
        (menu.anchor.x, menu.anchor.y)
    };
    let x = x.min(client.right() - margin - w).max(client.x + margin);
    let y = y.min(client.bottom() - margin - h).max(client.y + margin);
    Rect::new(x.round(), y.round(), w, h)
}

fn draw_menu(f: &mut Frame, menu: &Menu, client: Rect) {
    let r = menu_rect(f, menu, client);
    f.hit_passive(Id::Backdrop, r);
    f.c.outline(r, f.px(RADIUS_CARD), SURFACE_HOVER, BORDER_STRONG);
    let pad = f.px(MENU_PAD);
    let mut y = r.y + pad;
    for (i, item) in menu.items.iter().enumerate() {
        if item.separator_before {
            f.c.hline(r.x, (y + f.px(SEP_H) / 2.0).floor(), r.w, BORDER_STRONG);
            y += f.px(SEP_H);
        }
        let row = Rect::new(r.x + pad, y, r.w - 2.0 * pad, f.px(ITEM_H));
        draw_item(f, Id::MenuItem(i as u8), row, item, menu.highlight == Some(i));
        y += row.h;
    }
}

fn draw_item(f: &mut Frame, id: Id, row: Rect, item: &MenuItem, highlighted: bool) {
    let t = f.hover(id).max(if highlighted { 1.0 } else { 0.0 });
    f.hit(id, row);
    f.c.fill_round(row, f.px(4.0), SURFACE_ACTIVE.alpha(t));
    let hot_color = if item.danger { ACCENT } else { TEXT };
    let fg = TEXT.mix(hot_color, t);
    let size = f.px(16.0);
    let mut x = row.x + f.px(8.0);
    let icon_y = (row.center_y() - size / 2.0).round();
    if let Some(icon) = item.icon {
        f.c.icon(icon, x, icon_y, size, if item.danger { TEXT_MUTED.mix(ACCENT, t) } else { TEXT_MUTED });
        x += f.px(26.0);
    }
    let right = row.right() - f.px(8.0);
    f.c.text(&item.label, TextStyle::Body, fg, Rect::new(x, row.y, right - x, row.h), Align::Left);
    if item.checked {
        f.c.icon(Icon::Check, right - size, icon_y, size, TEXT);
    }
}

pub fn dialog_rect(f: &Frame, client: Rect) -> Rect {
    let w = f.px(DIALOG_W);
    let h = f.px(2.0 * DIALOG_PAD + 22.0 + 8.0 + 20.0 + 20.0 + 20.0 + 32.0);
    Rect::new((client.center_x() - w / 2.0).round(), (client.center_y() - h / 2.0).round(), w, h)
}

fn draw_dialog(f: &mut Frame, dialog: &Dialog, client: Rect) {
    f.c.fill(client, OVERLAY);
    let r = dialog_rect(f, client);
    f.hit_passive(Id::Backdrop, r);
    f.c.outline(r, f.px(RADIUS_CARD), SURFACE, BORDER_STRONG);
    let pad = f.px(DIALOG_PAD);
    let inner_w = r.w - 2.0 * pad;
    let mut y = r.y + pad;
    f.c.text(&dialog.title, TextStyle::Heading, TEXT, Rect::new(r.x + pad, y, inner_w, f.px(22.0)), Align::Left);
    y += f.px(30.0);
    if !dialog.emphasis.is_empty() {
        f.c.text(&dialog.emphasis, TextStyle::Body, TEXT, Rect::new(r.x + pad, y, inner_w, f.px(20.0)), Align::Left);
    }
    y += f.px(20.0);
    f.c.text(&dialog.body, TextStyle::Body, TEXT_MUTED, Rect::new(r.x + pad, y, inner_w, f.px(20.0)), Align::Left);
    let by = r.bottom() - pad - f.px(32.0);
    let mut bx = r.right() - pad;
    if let Some(label) = &dialog.confirm {
        let confirm = Button::new(label, Kind::Primary);
        let w = widgets::button_width(f, &confirm);
        bx -= w;
        widgets::button(f, Id::DialogConfirm, Rect::new(bx, by, w, f.px(32.0)), &confirm);
        bx -= f.px(8.0);
    }
    let cancel_label = if dialog.confirm.is_some() { "Cancel" } else { "Close" };
    let cancel = Button::new(cancel_label, Kind::Secondary);
    let w = widgets::button_width(f, &cancel);
    widgets::button(f, Id::DialogCancel, Rect::new(bx - w, by, w, f.px(32.0)), &cancel);
}

pub fn draw_snack(f: &mut Frame, text: &str, area: Rect, alpha: f32) {
    if alpha <= 0.0 || text.is_empty() {
        return;
    }
    let w = f.c.text_width(text, TextStyle::Body) + 2.0 * f.px(14.0);
    let h = f.px(34.0);
    let r = Rect::new((area.center_x() - w / 2.0).round(), area.bottom() - f.px(24.0) - h, w.round(), h);
    f.c.outline(r, f.px(6.0), SURFACE_ACTIVE.alpha(alpha), BORDER_STRONG.alpha(alpha));
    f.c.text(text, TextStyle::Body, TEXT.alpha(alpha), r, Align::Center);
}
