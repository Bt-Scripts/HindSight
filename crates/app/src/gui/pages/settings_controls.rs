use super::settings::{Control, SettingsContext, SettingsPage};
use super::settings_model::{
    autosave_enabled, autosave_length_enabled, encoder_label, labels, ptt_enabled, ptt_key_enabled, selected, switch_value,
};
use super::source_picker;
use crate::gui::format;
use crate::gui::gfx::{Align, Icon, TextStyle};
use crate::gui::geom::Rect;
use crate::gui::model::LinkState;
use crate::gui::tokens::{ACCENT, BG, SUCCESS, SURFACE, TEXT, TEXT_FAINT, TEXT_MUTED, WARNING};
use crate::gui::ui::{Field, Frame, Id};
use crate::gui::widgets::{self, Button, Kind, SegLook};
use crate::plugin_install;

const ENCODER_W: f32 = 300.0;
const PATH_MAX_W: f32 = 360.0;
const GAP: f32 = 12.0;

pub fn control_width(f: &mut Frame, control: &Control) -> f32 {
    match control {
        Control::Seg(field) => widgets::segmented_width(f, labels(*field)),
        Control::AutosaveLength => widgets::segmented_width(f, labels(Field::AutosaveLength)),
        Control::Switch(_) | Control::Autosave | Control::PushToTalk => f.px(36.0),
        Control::Encoder | Control::Source => f.px(ENCODER_W),
        _ => 0.0,
    }
}

pub fn draw_control(f: &mut Frame, control: &Control, x: f32, cy: f32, w: f32, ctx: &SettingsContext, page: &SettingsPage) -> f32 {
    match control {
        Control::Seg(field) => {
            let current = selected(ctx.config, *field).unwrap_or(usize::MAX);
            widgets::segmented(f, *field, x, cy, labels(*field), current, BG).right()
        }
        Control::Switch(field) => widgets::toggle(f, Id::Switch(*field), x, cy, switch_value(ctx.config, *field)).right(),
        Control::Autosave => {
            let on = switch_value(ctx.config, Field::Autosave);
            widgets::toggle_with(f, Id::Switch(Field::Autosave), x, cy, on, autosave_enabled(ctx.config)).right()
        }
        Control::AutosaveLength => {
            let field = Field::AutosaveLength;
            let current = selected(ctx.config, field).unwrap_or(usize::MAX);
            let look = SegLook { selected: current, track: BG, enabled: autosave_length_enabled(ctx.config) };
            widgets::segmented_with(f, field, x, cy, labels(field), look).right()
        }
        Control::Encoder => {
            let r = widgets::control_rect(f, x, cy, f.px(ENCODER_W));
            widgets::dropdown(f, Id::Encoder, r, encoder_label(ctx.config.video.encoder), ctx.encoder_open, BG);
            r.right()
        }
        Control::Source => {
            let r = widgets::control_rect(f, x, cy, f.px(ENCODER_W));
            source_picker::button(f, r, ctx.source, ctx.source_open, BG);
            r.right()
        }
        Control::Shortcut => shortcut(f, x, cy, ctx, page),
        Control::PushToTalk => {
            let on = switch_value(ctx.config, Field::PushToTalk);
            widgets::toggle_with(f, Id::Switch(Field::PushToTalk), x, cy, on, ptt_enabled(ctx.config)).right()
        }
        Control::PttKey => ptt_key(f, x, cy, ctx, page),
        Control::Folder => folder(f, x, cy, w, ctx),
        Control::Deck => deck(f, x, cy, w, ctx.status.stream_deck),
        Control::Plugin => {
            let install = Button::new("Install plugin", Kind::Secondary).enabled(plugin_install::is_bundled());
            let copy = Button::new("Copy token", Kind::Secondary).icon(Icon::Copy);
            let after = button_at(f, Id::InstallPlugin, x, cy, &install);
            button_at(f, Id::CopyToken, after + f.px(GAP), cy, &copy)
        }
        Control::Logs => button_at(f, Id::OpenLogs, x - f.px(10.0), cy, &Button::new("Open logs folder", Kind::Ghost).icon(Icon::Folder)),
        Control::ConfigFile => {
            button_at(f, Id::OpenConfig, x - f.px(10.0), cy, &Button::new("Open config.toml", Kind::Ghost).icon(Icon::External))
        }
        Control::About => {
            let text = format!("Hindsight {}", ctx.version);
            let tw = f.c.text_width(&text, TextStyle::Body);
            f.c.text(&text, TextStyle::Body, TEXT_MUTED, Rect::new(x, cy - f.px(10.0), tw + 1.0, f.px(20.0)), Align::Left);
            x + tw
        }
    }
}

fn button_at(f: &mut Frame, id: Id, x: f32, cy: f32, button: &Button) -> f32 {
    let w = widgets::button_width(f, button);
    let r = widgets::control_rect(f, x, cy, w);
    widgets::button(f, id, r, button);
    r.right()
}

fn shortcut(f: &mut Frame, x: f32, cy: f32, ctx: &SettingsContext, page: &SettingsPage) -> f32 {
    if !page.capturing {
        let keys = format::shortcut_keys(&ctx.config.hotkey.keys);
        let width = widgets::keycaps(f, x, cy, &keys);
        let change = Button::new("Change", Kind::Secondary);
        return button_at(f, Id::ShortcutChange, x + width + f.px(GAP), cy, &change);
    }
    let prompt = page.capture_hint.as_deref().unwrap_or("Press a shortcut\u{2026}");
    let escape = "Esc to cancel";
    let pad = f.px(12.0);
    let prompt_w = f.c.text_width(prompt, TextStyle::Body);
    let escape_w = f.c.text_width(escape, TextStyle::Body);
    let r = widgets::control_rect(f, x, cy, prompt_w + escape_w + f.px(10.0) + 2.0 * pad);
    f.c.outline(r, f.px(6.0), SURFACE, ACCENT);
    f.c.text(prompt, TextStyle::Body, TEXT_MUTED, Rect::new(r.x + pad, r.y, prompt_w + 1.0, r.h), Align::Left);
    let escape_x = r.x + pad + prompt_w + f.px(10.0);
    f.c.text(escape, TextStyle::Body, TEXT_FAINT, Rect::new(escape_x, r.y, escape_w + 1.0, r.h), Align::Left);
    button_at(f, Id::ShortcutCancel, r.right() + f.px(GAP), cy, &Button::new("Cancel", Kind::Secondary))
}

fn ptt_key(f: &mut Frame, x: f32, cy: f32, ctx: &SettingsContext, page: &SettingsPage) -> f32 {
    let enabled = ptt_key_enabled(ctx.config);
    if !page.capturing_ptt {
        let keys = [ctx.config.audio.push_to_talk_key.clone()];
        let width = widgets::keycaps(f, x, cy, &keys);
        let change = Button::new("Change", Kind::Secondary).enabled(enabled);
        return button_at(f, Id::PttChange, x + width + f.px(GAP), cy, &change);
    }
    let prompt = "Press a key or mouse button\u{2026}";
    let escape = "Esc to cancel";
    let pad = f.px(12.0);
    let prompt_w = f.c.text_width(prompt, TextStyle::Body);
    let escape_w = f.c.text_width(escape, TextStyle::Body);
    let r = widgets::control_rect(f, x, cy, prompt_w + escape_w + f.px(10.0) + 2.0 * pad);
    f.c.outline(r, f.px(6.0), SURFACE, ACCENT);
    f.c.text(prompt, TextStyle::Body, TEXT_MUTED, Rect::new(r.x + pad, r.y, prompt_w + 1.0, r.h), Align::Left);
    let escape_x = r.x + pad + prompt_w + f.px(10.0);
    f.c.text(escape, TextStyle::Body, TEXT_FAINT, Rect::new(escape_x, r.y, escape_w + 1.0, r.h), Align::Left);
    button_at(f, Id::PttCancel, r.right() + f.px(GAP), cy, &Button::new("Cancel", Kind::Secondary))
}

fn folder(f: &mut Frame, x: f32, cy: f32, w: f32, ctx: &SettingsContext) -> f32 {
    let change = Button::new("Change\u{2026}", Kind::Secondary);
    let open = Button::new("Open", Kind::Secondary).icon(Icon::External);
    let change_w = widgets::button_width(f, &change);
    let open_w = widgets::button_width(f, &open);
    let gap = f.px(GAP);
    let path_w = (w - change_w - open_w - 2.0 * gap).min(f.px(PATH_MAX_W)).max(f.px(40.0));
    let shown = format::middle_ellipsis(ctx.clips_dir, path_w, |s| f.c.text_width(s, TextStyle::Body));
    let path_r = Rect::new(x, cy - f.px(10.0), path_w, f.px(20.0));
    f.c.text(&shown, TextStyle::Body, TEXT, path_r, Align::Left);
    let used = f.c.text_width(&shown, TextStyle::Body).min(path_w);
    let after = button_at(f, Id::PickFolder, x + used + gap, cy, &change);
    button_at(f, Id::OpenClips, after + f.px(8.0), cy, &open)
}

pub fn deck_label(state: LinkState) -> &'static str {
    match state {
        LinkState::Connected => "Connected",
        LinkState::Waiting => "Waiting for the plugin",
        LinkState::Off => "Off",
    }
}

fn deck(f: &mut Frame, x: f32, cy: f32, w: f32, state: LinkState) -> f32 {
    let color = match state {
        LinkState::Connected => SUCCESS,
        LinkState::Waiting => WARNING,
        LinkState::Off => TEXT_FAINT,
    };
    widgets::dot(f, x + f.px(4.0), cy, color);
    let label = deck_label(state);
    let tx = x + f.px(16.0);
    let tw = f.c.text_width(label, TextStyle::Body).min(w);
    f.c.text(label, TextStyle::Body, TEXT, Rect::new(tx, cy - f.px(10.0), tw + 1.0, f.px(20.0)), Align::Left);
    tx + tw
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deck_labels() {
        assert_eq!(deck_label(LinkState::Waiting), "Waiting for the plugin");
        assert_eq!(deck_label(LinkState::Off), "Off");
    }
}
