use std::collections::HashMap;
use std::path::{Path, PathBuf};
use windows::Foundation::Numerics::{Matrix3x2, Vector2};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D_RECT_F, D2D_SIZE_U, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_ANTIALIAS_MODE_ALIASED, D2D1_BITMAP_BRUSH_PROPERTIES, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
    D2D1_BITMAP_PROPERTIES, D2D1_BRUSH_PROPERTIES, D2D1_DRAW_TEXT_OPTIONS_NONE, D2D1_ELLIPSE, D2D1_EXTEND_MODE_CLAMP,
    D2D1_ROUNDED_RECT, ID2D1Bitmap, ID2D1Brush, ID2D1HwndRenderTarget, ID2D1SolidColorBrush,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;

use super::shapes::{DOT_RADIUS, ICON_STROKE, ICON_UNITS, Icon, PLATE_RADIUS, PLATE_SCALE, RING_STROKE, Shapes};
use super::text::{Align, TextStyle, TextSystem};
use crate::gui::geom::{Color, Rect};
use crate::gui::model::Thumb;

pub type BitmapCache = HashMap<PathBuf, Option<ID2D1Bitmap>>;

pub const ICON_KEY_PREFIX: &str = "\u{1}icon:";

pub struct Canvas<'a> {
    pub(super) rt: &'a ID2D1HwndRenderTarget,
    pub(super) brush: &'a ID2D1SolidColorBrush,
    pub(super) text: &'a mut TextSystem,
    pub(super) shapes: &'a Shapes,
    pub(super) bitmaps: &'a mut BitmapCache,
    pub scale: f32,
}

pub fn d2_color(c: Color) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r: c.r, g: c.g, b: c.b, a: c.a }
}

fn d2_rect(r: Rect) -> D2D_RECT_F {
    D2D_RECT_F { left: r.x, top: r.y, right: r.right(), bottom: r.bottom() }
}

fn rounded(r: Rect, radius: f32) -> D2D1_ROUNDED_RECT {
    D2D1_ROUNDED_RECT { rect: d2_rect(r), radiusX: radius, radiusY: radius }
}

impl Canvas<'_> {
    pub fn px(&self, logical: f32) -> f32 {
        (logical * self.scale).round()
    }

    pub fn line_w(&self) -> f32 {
        self.scale.floor().max(1.0)
    }

    fn paint(&self, c: Color) -> &ID2D1SolidColorBrush {
        unsafe { self.brush.SetColor(&d2_color(c)) };
        self.brush
    }

    pub fn fill(&self, r: Rect, c: Color) {
        unsafe { self.rt.FillRectangle(&d2_rect(r), self.paint(c)) };
    }

    pub fn fill_round(&self, r: Rect, radius: f32, c: Color) {
        if radius <= 0.0 {
            return self.fill(r, c);
        }
        unsafe { self.rt.FillRoundedRectangle(&rounded(r, radius), self.paint(c)) };
    }

    pub fn outline(&self, r: Rect, radius: f32, fill: Color, border: Color) {
        let b = self.line_w();
        self.fill_round(r, radius, border);
        self.fill_round(r.inset(b, b), (radius - b).max(0.0), fill);
    }

    pub fn stroke_round(&self, r: Rect, radius: f32, width: f32, c: Color) {
        let half = width / 2.0;
        unsafe { self.rt.DrawRoundedRectangle(&rounded(r.inset(half, half), radius), self.paint(c), width, None) };
    }

    pub fn circle(&self, cx: f32, cy: f32, radius: f32, c: Color) {
        let ellipse = D2D1_ELLIPSE { point: Vector2 { x: cx, y: cy }, radiusX: radius, radiusY: radius };
        unsafe { self.rt.FillEllipse(&ellipse, self.paint(c)) };
    }

    pub fn hline(&self, x: f32, y: f32, w: f32, c: Color) {
        self.fill(Rect::new(x, y, w, self.line_w()), c);
    }

    pub fn text(&mut self, text: &str, style: TextStyle, color: Color, r: Rect, align: Align) {
        if text.is_empty() || r.w <= 0.0 {
            return;
        }
        match self.text.layout(text, style, r.w, r.h, align) {
            Ok(layout) => unsafe {
                let origin = Vector2 { x: r.x.round(), y: r.y.round() };
                self.rt.DrawTextLayout(origin, &layout, self.paint(color), D2D1_DRAW_TEXT_OPTIONS_NONE);
            },
            Err(e) => tracing::warn!("drawing text: {e:#}"),
        }
    }

    pub fn text_width(&mut self, text: &str, style: TextStyle) -> f32 {
        self.text.width(text, style)
    }

    pub fn line_box(&mut self, style: TextStyle) -> (f32, f32) {
        self.text.line(style)
    }

    pub fn text_on_baseline(&mut self, text: &str, style: TextStyle, color: Color, x: f32, baseline: f32, w: f32) {
        let (height, base) = self.line_box(style);
        let top = (baseline - base).round();
        self.text(text, style, color, Rect::new(x, top, w, height.ceil()), Align::Left);
    }

    pub fn icon(&self, icon: Icon, x: f32, y: f32, size: f32, color: Color) {
        let Some(geometry) = self.shapes.icon(icon) else {
            return;
        };
        let k = size / ICON_UNITS;
        let transform = Matrix3x2 { m11: k, m12: 0.0, m21: 0.0, m22: k, m31: x.round(), m32: y.round() };
        unsafe {
            self.rt.SetTransform(&transform);
            let brush = self.paint(color);
            if geometry.filled {
                self.rt.FillGeometry(&geometry.stroke, brush, None::<&ID2D1Brush>);
            }
            self.rt.DrawGeometry(&geometry.stroke, brush, ICON_STROKE, &self.shapes.round);
            self.rt.SetTransform(&Matrix3x2::identity());
        }
    }

    pub fn mark(&self, x: f32, y: f32, size: f32, glyph: Color, dot: Color, plate: Option<Color>) {
        if let Some(plate_color) = plate {
            self.fill_round(Rect::new(x, y, size, size), size * PLATE_RADIUS, plate_color);
        }
        let k = if plate.is_some() { size * PLATE_SCALE } else { size };
        let offset = (size - k) / 2.0;
        let transform = Matrix3x2 { m11: k, m12: 0.0, m21: 0.0, m22: k, m31: x + offset, m32: y + offset };
        unsafe {
            self.rt.SetTransform(&transform);
            self.rt.DrawGeometry(&self.shapes.ring, self.paint(glyph), RING_STROKE, None);
            self.rt.FillGeometry(&self.shapes.arrow, self.paint(glyph), None::<&ID2D1Brush>);
            let ellipse = D2D1_ELLIPSE { point: Vector2 { x: 0.5, y: 0.5 }, radiusX: DOT_RADIUS, radiusY: DOT_RADIUS };
            self.rt.FillEllipse(&ellipse, self.paint(dot));
            self.rt.SetTransform(&Matrix3x2::identity());
        }
    }

    pub fn push_clip(&self, r: Rect) {
        unsafe { self.rt.PushAxisAlignedClip(&d2_rect(r.snapped()), D2D1_ANTIALIAS_MODE_ALIASED) };
    }

    pub fn pop_clip(&self) {
        unsafe { self.rt.PopAxisAlignedClip() };
    }

    pub fn thumbnail(&mut self, path: &Path, r: Rect, radius: f32, load: impl FnOnce() -> Option<Thumb>) -> bool {
        let cached = match self.bitmaps.get(path) {
            Some(entry) => entry.clone(),
            None => {
                let made = load().and_then(|thumb| self.make_bitmap(&thumb));
                self.bitmaps.insert(path.to_path_buf(), made.clone());
                made
            }
        };
        let Some(bitmap) = cached else {
            return false;
        };
        self.draw_cover(&bitmap, r, radius);
        true
    }

    pub fn app_icon(&mut self, key: &str, thumb: &Thumb, r: Rect) -> bool {
        let path = PathBuf::from(format!("{ICON_KEY_PREFIX}{}", key.to_ascii_lowercase()));
        self.thumbnail(&path, r, 0.0, || Some(thumb.clone()))
    }

    fn draw_cover(&self, bitmap: &ID2D1Bitmap, r: Rect, radius: f32) {
        let size = unsafe { bitmap.GetSize() };
        if size.width <= 0.0 || size.height <= 0.0 {
            return;
        }
        let k = (r.w / size.width).max(r.h / size.height);
        let ox = r.x + (r.w - size.width * k) / 2.0;
        let oy = r.y + (r.h - size.height * k) / 2.0;
        let props = D2D1_BITMAP_BRUSH_PROPERTIES {
            extendModeX: D2D1_EXTEND_MODE_CLAMP,
            extendModeY: D2D1_EXTEND_MODE_CLAMP,
            interpolationMode: D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
        };
        let brush_props = D2D1_BRUSH_PROPERTIES {
            opacity: 1.0,
            transform: Matrix3x2 { m11: k, m12: 0.0, m21: 0.0, m22: k, m31: ox, m32: oy },
        };
        match unsafe { self.rt.CreateBitmapBrush(bitmap, Some(&props), Some(&brush_props)) } {
            Ok(brush) => unsafe {
                self.push_clip(r);
                self.rt.FillRoundedRectangle(&rounded(r.with_h(r.h + radius), radius), &brush);
                self.pop_clip();
            },
            Err(e) => tracing::warn!("creating thumbnail brush: {e}"),
        }
    }

    fn make_bitmap(&self, thumb: &Thumb) -> Option<ID2D1Bitmap> {
        let needed = thumb.width as usize * thumb.height as usize * 4;
        if thumb.width == 0 || thumb.height == 0 || thumb.bgra.len() < needed {
            tracing::warn!("thumbnail has {} bytes for {}x{}", thumb.bgra.len(), thumb.width, thumb.height);
            return None;
        }
        let props = D2D1_BITMAP_PROPERTIES {
            pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
            dpiX: 96.0,
            dpiY: 96.0,
        };
        let size = D2D_SIZE_U { width: thumb.width, height: thumb.height };
        let created = unsafe { self.rt.CreateBitmap(size, Some(thumb.bgra.as_ptr().cast()), thumb.width * 4, &props) };
        created.map_err(|e| tracing::warn!("creating thumbnail bitmap: {e}")).ok()
    }
}
