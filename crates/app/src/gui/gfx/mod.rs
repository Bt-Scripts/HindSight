mod canvas;
mod shapes;
mod text;

pub use canvas::Canvas;
pub use shapes::Icon;
pub use text::{Align, TextStyle};

use anyhow::{Context, Result};
use std::path::Path;
use windows::Foundation::Numerics::Matrix3x2;
use windows::Win32::Foundation::{D2DERR_RECREATE_TARGET, HWND};
use windows::Win32::Graphics::Direct2D::Common::{D2D_SIZE_U, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_PIXEL_FORMAT};
use windows::Win32::Graphics::Direct2D::{
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_FEATURE_LEVEL_DEFAULT, D2D1_HWND_RENDER_TARGET_PROPERTIES,
    D2D1_PRESENT_OPTIONS_NONE, D2D1_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_TYPE_DEFAULT,
    D2D1_RENDER_TARGET_USAGE_NONE, D2D1CreateFactory, ID2D1Factory1, ID2D1HwndRenderTarget, ID2D1SolidColorBrush,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;

use super::geom::Color;
use canvas::{BitmapCache, ICON_KEY_PREFIX, d2_color};
use shapes::Shapes;
use text::TextSystem;

struct Target {
    rt: ID2D1HwndRenderTarget,
    brush: ID2D1SolidColorBrush,
    bitmaps: BitmapCache,
}

pub struct Gfx {
    factory: ID2D1Factory1,
    text: TextSystem,
    shapes: Shapes,
    target: Option<Target>,
    scale: f32,
}

pub enum Rendered {
    Done,
    Lost,
}

impl Gfx {
    pub fn new(scale: f32) -> Result<Self> {
        let factory: ID2D1Factory1 = unsafe { D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None) }
            .context("creating Direct2D factory")?;
        let shapes = Shapes::new(&factory)?;
        Ok(Self { text: TextSystem::new(scale)?, factory, shapes, target: None, scale })
    }

    pub fn scale(&self) -> f32 {
        self.scale
    }

    pub fn set_scale(&mut self, scale: f32) -> Result<()> {
        self.scale = scale;
        self.text.set_scale(scale)
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        let Some(target) = &self.target else {
            return;
        };
        let size = D2D_SIZE_U { width: width.max(1), height: height.max(1) };
        if let Err(e) = unsafe { target.rt.Resize(&size) } {
            tracing::warn!("resizing render target: {e}");
            self.target = None;
        }
    }

    pub fn release_target(&mut self) {
        self.target = None;
    }

    pub fn forget_missing_thumbnails(&mut self) {
        if let Some(target) = &mut self.target {
            target.bitmaps.retain(|_, bitmap| bitmap.is_some());
        }
    }

    pub fn forget_icons(&mut self) {
        if let Some(target) = &mut self.target {
            target.bitmaps.retain(|key, _| !key.to_string_lossy().starts_with(ICON_KEY_PREFIX));
        }
    }

    pub fn forget_thumbnail(&mut self, path: &Path) {
        if let Some(target) = &mut self.target {
            target.bitmaps.remove(path);
        }
    }

    pub fn render(&mut self, hwnd: HWND, width: u32, height: u32, background: Color, draw: impl FnOnce(&mut Canvas)) -> Result<Rendered> {
        if self.target.is_none() {
            self.target = Some(create_target(&self.factory, hwnd, width, height)?);
        }
        let Some(target) = self.target.as_mut() else {
            return Ok(Rendered::Lost);
        };
        unsafe {
            target.rt.BeginDraw();
            target.rt.SetTransform(&Matrix3x2::identity());
            target.rt.Clear(Some(&d2_color(background)));
        }
        let mut canvas = Canvas {
            rt: &target.rt,
            brush: &target.brush,
            text: &mut self.text,
            shapes: &self.shapes,
            bitmaps: &mut target.bitmaps,
            scale: self.scale,
        };
        draw(&mut canvas);
        match unsafe { target.rt.EndDraw(None, None) } {
            Ok(()) => Ok(Rendered::Done),
            Err(e) if e.code() == D2DERR_RECREATE_TARGET => {
                tracing::info!("render target lost, recreating");
                self.target = None;
                Ok(Rendered::Lost)
            }
            Err(e) => Err(e).context("presenting frame"),
        }
    }
}

fn create_target(factory: &ID2D1Factory1, hwnd: HWND, width: u32, height: u32) -> Result<Target> {
    let props = D2D1_RENDER_TARGET_PROPERTIES {
        r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
        pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
        dpiX: 96.0,
        dpiY: 96.0,
        usage: D2D1_RENDER_TARGET_USAGE_NONE,
        minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
    };
    let hwnd_props = D2D1_HWND_RENDER_TARGET_PROPERTIES {
        hwnd,
        pixelSize: D2D_SIZE_U { width: width.max(1), height: height.max(1) },
        presentOptions: D2D1_PRESENT_OPTIONS_NONE,
    };
    unsafe {
        let rt = factory.CreateHwndRenderTarget(&props, &hwnd_props).context("creating render target")?;
        let brush = rt.CreateSolidColorBrush(&d2_color(Color::hex(0xFFFFFF)), None).context("creating brush")?;
        Ok(Target { rt, brush, bitmaps: BitmapCache::new() })
    }
}
