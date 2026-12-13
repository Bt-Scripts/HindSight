use std::sync::Arc;

use super::model::{AppChoice, ScreenChoice, SourcesBackend, Thumb};

const ICON_PX: u32 = 32;
const SUPERSAMPLE: u32 = 4;
const CORNER: f32 = 7.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Shape {
    Circle,
    Triangle,
    Diamond,
    Ring,
    Bars,
    Plus,
}

pub struct FakeSources;

impl SourcesBackend for FakeSources {
    fn screens(&self) -> Vec<ScreenChoice> {
        vec![
            screen("\\\\.\\DISPLAY1", "Display 1", "2560 \u{00D7} 1440 \u{00B7} 144 Hz \u{00B7} Primary", true),
            screen("\\\\.\\DISPLAY2", "Display 2", "1920 \u{00D7} 1080 \u{00B7} 60 Hz", false),
        ]
    }

    fn apps(&self) -> Vec<AppChoice> {
        [
            ("valorant.exe", "VALORANT", 0xE5484D, Shape::Triangle),
            ("cs2.exe", "Counter-Strike 2", 0xD9822B, Shape::Diamond),
            ("RocketLeague.exe", "Rocket League", 0x3E7BD6, Shape::Circle),
            ("eldenring.exe", "ELDEN RING", 0xB89B5E, Shape::Ring),
            ("Discord.exe", "#general | Hindsight testers - Discord", 0x5865F2, Shape::Bars),
            ("Spotify.exe", "Spotify Premium", 0x1DB954, Shape::Plus),
        ]
        .into_iter()
        .map(|(exe, title, color, shape)| AppChoice {
            exe: exe.to_string(),
            title: title.to_string(),
            detail: exe.to_string(),
            icon: Some(icon(color, shape)),
        })
        .collect()
    }
}

fn screen(device: &str, name: &str, detail: &str, primary: bool) -> ScreenChoice {
    ScreenChoice { device: device.to_string(), name: name.to_string(), detail: detail.to_string(), primary }
}

fn icon(color: u32, shape: Shape) -> Thumb {
    let bgra: Vec<u8> = (0..ICON_PX * ICON_PX).flat_map(|i| pixel(i % ICON_PX, i / ICON_PX, color, shape)).collect();
    Thumb { width: ICON_PX, height: ICON_PX, bgra: Arc::from(bgra) }
}

fn pixel(x: u32, y: u32, color: u32, shape: Shape) -> [u8; 4] {
    let samples = SUPERSAMPLE * SUPERSAMPLE;
    let (mut plate, mut mark) = (0u32, 0u32);
    for s in 0..samples {
        let px = x as f32 + ((s % SUPERSAMPLE) as f32 + 0.5) / SUPERSAMPLE as f32;
        let py = y as f32 + ((s / SUPERSAMPLE) as f32 + 0.5) / SUPERSAMPLE as f32;
        if in_plate(px, py) {
            plate += 1;
            if in_shape(shape, px - 16.0, py - 16.0) {
                mark += 1;
            }
        }
    }
    let alpha = plate as f32 / samples as f32;
    let white = if plate == 0 { 0.0 } else { mark as f32 / plate as f32 };
    let channel = |shift: u32| {
        let base = ((color >> shift) & 0xFF) as f32;
        let mixed = base + (255.0 - base) * white;
        (mixed * alpha).round() as u8
    };
    [channel(0), channel(8), channel(16), (alpha * 255.0).round() as u8]
}

fn in_plate(x: f32, y: f32) -> bool {
    let size = ICON_PX as f32;
    let dx = (CORNER - x).max(x - (size - CORNER)).max(0.0);
    let dy = (CORNER - y).max(y - (size - CORNER)).max(0.0);
    dx * dx + dy * dy <= CORNER * CORNER
}

fn in_shape(shape: Shape, x: f32, y: f32) -> bool {
    let r = (x * x + y * y).sqrt();
    match shape {
        Shape::Circle => r <= 8.0,
        Shape::Ring => (5.0..=9.0).contains(&r),
        Shape::Diamond => x.abs() + y.abs() <= 9.0,
        Shape::Triangle => (-8.0..=7.0).contains(&y) && x.abs() <= (y + 8.0) * 0.6,
        Shape::Bars => x.abs() <= 8.0 && [-6.0f32, 0.0, 6.0].iter().any(|row| (y - row).abs() <= 1.75),
        Shape::Plus => (x.abs() <= 2.25 && y.abs() <= 8.0) || (y.abs() <= 2.25 && x.abs() <= 8.0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_screens_with_one_primary() {
        let screens = FakeSources.screens();
        assert_eq!(screens.len(), 2);
        assert_eq!(screens.iter().filter(|s| s.primary).count(), 1);
    }

    #[test]
    fn apps_have_full_size_icons() {
        let apps = FakeSources.apps();
        assert_eq!(apps.len(), 6);
        for app in &apps {
            let icon = app.icon.as_ref().expect("icon");
            assert_eq!((icon.width, icon.height), (32, 32));
            assert_eq!(icon.bgra.len(), 32 * 32 * 4);
            assert_eq!(app.detail, app.exe);
        }
    }

    #[test]
    fn icon_corners_are_transparent_and_centre_is_opaque() {
        let thumb = icon(0x3E7BD6, Shape::Circle);
        assert_eq!(thumb.bgra[3], 0);
        let centre = ((16 * 32 + 16) * 4) as usize;
        assert_eq!(thumb.bgra[centre + 3], 255);
        assert_eq!(&thumb.bgra[centre..centre + 3], &[255, 255, 255]);
    }

    #[test]
    fn plate_colour_is_premultiplied_bgra() {
        let thumb = icon(0x102030, Shape::Circle);
        let edge = ((16 * 32 + 2) * 4) as usize;
        assert_eq!(&thumb.bgra[edge..edge + 4], &[0x30, 0x20, 0x10, 255]);
    }
}
