pub type Color = [u8; 4];

pub mod palette {
    use super::Color;

    pub const INK: Color = [0x17, 0x19, 0x1E, 0xFF];
    pub const PAPER: Color = [0xF2, 0xF3, 0xF5, 0xFF];
    pub const RED: Color = [0xE5, 0x48, 0x4D, 0xFF];
    pub const GREY: Color = [0x8A, 0x8F, 0x98, 0xFF];
    pub const AMBER: Color = [0xF0, 0xA3, 0x3A, 0xFF];
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MarkStyle {
    pub plate: Option<Color>,
    pub glyph: Color,
    pub dot: Color,
}

const SAMPLES: u32 = 4;
const PLATE_RADIUS: f32 = 0.22;
const PLATE_GLYPH_SCALE: f32 = 0.64;
const RING_RADIUS: f32 = 0.36;
const RING_HALF_STROKE: f32 = 0.075;
const GAP_START_DEG: f32 = 95.0;
const GAP_END_DEG: f32 = 160.0;
const ARROW_HALF_BASE: f32 = 0.13;
const ARROW_APEX_DEG: f32 = 125.0;
const DOT_RADIUS: f32 = 0.14;

pub fn render_mark(size: u32, style: &MarkStyle) -> Vec<u8> {
    let mut out = Vec::with_capacity((size * size * 4) as usize);
    let glyph_scale = if style.plate.is_some() {
        PLATE_GLYPH_SCALE
    } else {
        1.0
    };
    let arrow = arrow_triangle();
    for y in 0..size {
        for x in 0..size {
            let pixel = sample_pixel(x, y, size, style, glyph_scale, &arrow);
            out.extend_from_slice(&pixel);
        }
    }
    out
}

fn sample_pixel(
    x: u32,
    y: u32,
    size: u32,
    style: &MarkStyle,
    glyph_scale: f32,
    arrow: &[(f32, f32); 3],
) -> Color {
    let mut acc = [0.0f32; 4];
    for sy in 0..SAMPLES {
        for sx in 0..SAMPLES {
            let px = (x as f32 + (sx as f32 + 0.5) / SAMPLES as f32) / size as f32;
            let py = (y as f32 + (sy as f32 + 0.5) / SAMPLES as f32) / size as f32;
            let c = shade(px, py, style, glyph_scale, arrow);
            for (a, v) in acc.iter_mut().zip(c) {
                *a += v;
            }
        }
    }
    let n = (SAMPLES * SAMPLES) as f32;
    unpremultiply(acc.map(|v| v / n))
}

fn shade(px: f32, py: f32, style: &MarkStyle, scale: f32, arrow: &[(f32, f32); 3]) -> [f32; 4] {
    let mut color = [0.0f32; 4];
    if let Some(plate) = style.plate
        && in_rounded_square(px, py, PLATE_RADIUS)
    {
        color = over(color, plate);
    }
    let gx = (px - 0.5) / scale + 0.5;
    let gy = (py - 0.5) / scale + 0.5;
    if in_ring(gx, gy) || in_triangle((gx, gy), arrow) {
        color = over(color, style.glyph);
    }
    if distance(gx, gy, 0.5, 0.5) <= DOT_RADIUS {
        color = over(color, style.dot);
    }
    color
}

fn in_rounded_square(px: f32, py: f32, radius: f32) -> bool {
    let qx = ((px - 0.5).abs() - (0.5 - radius)).max(0.0);
    let qy = ((py - 0.5).abs() - (0.5 - radius)).max(0.0);
    (qx * qx + qy * qy).sqrt() <= radius
}

fn in_ring(gx: f32, gy: f32) -> bool {
    let d = distance(gx, gy, 0.5, 0.5);
    if (d - RING_RADIUS).abs() > RING_HALF_STROKE {
        return false;
    }
    let angle = (-(gy - 0.5)).atan2(gx - 0.5).to_degrees().rem_euclid(360.0);
    !(GAP_START_DEG..=GAP_END_DEG).contains(&angle)
}

fn polar(deg: f32, radius: f32) -> (f32, f32) {
    let rad = deg.to_radians();
    (0.5 + radius * rad.cos(), 0.5 - radius * rad.sin())
}

fn arrow_triangle() -> [(f32, f32); 3] {
    [
        polar(GAP_START_DEG, RING_RADIUS - ARROW_HALF_BASE),
        polar(GAP_START_DEG, RING_RADIUS + ARROW_HALF_BASE),
        polar(ARROW_APEX_DEG, RING_RADIUS),
    ]
}

fn in_triangle(p: (f32, f32), t: &[(f32, f32); 3]) -> bool {
    let edge = |a: (f32, f32), b: (f32, f32)| (b.0 - a.0) * (p.1 - a.1) - (b.1 - a.1) * (p.0 - a.0);
    let d1 = edge(t[0], t[1]);
    let d2 = edge(t[1], t[2]);
    let d3 = edge(t[2], t[0]);
    let has_neg = d1 < 0.0 || d2 < 0.0 || d3 < 0.0;
    let has_pos = d1 > 0.0 || d2 > 0.0 || d3 > 0.0;
    !(has_neg && has_pos)
}

fn distance(ax: f32, ay: f32, bx: f32, by: f32) -> f32 {
    ((ax - bx).powi(2) + (ay - by).powi(2)).sqrt()
}

fn over(dst: [f32; 4], src: Color) -> [f32; 4] {
    let a = src[3] as f32 / 255.0;
    let s = [
        src[0] as f32 / 255.0 * a,
        src[1] as f32 / 255.0 * a,
        src[2] as f32 / 255.0 * a,
        a,
    ];
    [
        s[0] + dst[0] * (1.0 - a),
        s[1] + dst[1] * (1.0 - a),
        s[2] + dst[2] * (1.0 - a),
        s[3] + dst[3] * (1.0 - a),
    ]
}

fn unpremultiply(c: [f32; 4]) -> Color {
    let a = c[3];
    if a <= 0.0 {
        return [0, 0, 0, 0];
    }
    let to_byte = |v: f32| (v * 255.0).round().clamp(0.0, 255.0) as u8;
    [to_byte(c[0] / a), to_byte(c[1] / a), to_byte(c[2] / a), to_byte(a)]
}

#[cfg(test)]
mod tests {
    use super::*;

    const TRAY: MarkStyle = MarkStyle {
        plate: None,
        glyph: palette::PAPER,
        dot: palette::RED,
    };
    const APP: MarkStyle = MarkStyle {
        plate: Some(palette::INK),
        glyph: palette::PAPER,
        dot: palette::RED,
    };

    fn pixel(buf: &[u8], size: u32, x: u32, y: u32) -> Color {
        let i = ((y * size + x) * 4) as usize;
        [buf[i], buf[i + 1], buf[i + 2], buf[i + 3]]
    }

    #[test]
    fn output_has_rgba_per_pixel() {
        assert_eq!(render_mark(16, &TRAY).len(), 16 * 16 * 4);
    }

    #[test]
    fn centre_is_the_dot_colour() {
        let buf = render_mark(64, &TRAY);
        assert_eq!(pixel(&buf, 64, 32, 32), palette::RED);
    }

    #[test]
    fn tray_corners_are_transparent() {
        let buf = render_mark(32, &TRAY);
        assert_eq!(pixel(&buf, 32, 0, 0)[3], 0);
        assert_eq!(pixel(&buf, 32, 31, 31)[3], 0);
    }

    #[test]
    fn ring_bottom_is_glyph_colour() {
        let size = 128;
        let buf = render_mark(size, &TRAY);
        let y = ((0.5 + RING_RADIUS) * size as f32) as u32;
        assert_eq!(pixel(&buf, size, size / 2, y), palette::PAPER);
    }

    #[test]
    fn gap_area_is_empty() {
        let size = 128;
        let buf = render_mark(size, &TRAY);
        let (x, y) = polar(150.0, RING_RADIUS);
        let p = pixel(&buf, size, (x * size as f32) as u32, (y * size as f32) as u32);
        assert_eq!(p[3], 0);
    }

    #[test]
    fn plate_fills_edges_but_not_rounded_corners() {
        let size = 64;
        let buf = render_mark(size, &APP);
        assert_eq!(pixel(&buf, size, size / 2, 1), palette::INK);
        assert_eq!(pixel(&buf, size, 0, 0)[3], 0);
    }
}
