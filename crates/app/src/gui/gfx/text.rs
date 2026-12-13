use anyhow::{Context, Result};
use std::collections::HashMap;
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_FEATURE, DWRITE_FONT_FEATURE_TAG_TABULAR_FIGURES,
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT, DWRITE_FONT_WEIGHT_NORMAL,
    DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_LINE_METRICS, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_TRAILING,
    DWRITE_TEXT_METRICS, DWRITE_TEXT_RANGE, DWRITE_TRIMMING, DWRITE_TRIMMING_GRANULARITY_CHARACTER,
    DWRITE_WORD_WRAPPING_NO_WRAP, DWriteCreateFactory, IDWriteFactory, IDWriteFontCollection,
    IDWriteTextFormat, IDWriteTextLayout, IDWriteTextLayout1, IDWriteTypography,
};
use windows::core::{BOOL, HSTRING, Interface, w};

const LAYOUT_CACHE_LIMIT: usize = 800;
const MEASURE_EXTENT: f32 = 100_000.0;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum TextStyle {
    Title,
    Heading,
    Label,
    Body,
    Strong,
    Small,
    Badge,
    Keycap,
    Hint,
}

pub const ALL_STYLES: [TextStyle; 9] = [
    TextStyle::Title,
    TextStyle::Heading,
    TextStyle::Label,
    TextStyle::Body,
    TextStyle::Strong,
    TextStyle::Small,
    TextStyle::Badge,
    TextStyle::Keycap,
    TextStyle::Hint,
];

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Align {
    Left,
    Center,
    Right,
}

struct Spec {
    display: bool,
    size: f32,
    weight: DWRITE_FONT_WEIGHT,
    tracking_em: f32,
}

fn spec(style: TextStyle) -> Spec {
    let (display, size, weight, tracking_em) = match style {
        TextStyle::Title => (true, 22.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, 0.0),
        TextStyle::Heading => (true, 15.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, 0.0),
        TextStyle::Label => (false, 11.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, 0.08),
        TextStyle::Body => (false, 13.0, DWRITE_FONT_WEIGHT_NORMAL, 0.0),
        TextStyle::Strong => (false, 13.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, 0.0),
        TextStyle::Small => (false, 12.0, DWRITE_FONT_WEIGHT_NORMAL, 0.0),
        TextStyle::Badge => (false, 11.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, 0.0),
        TextStyle::Keycap => (false, 12.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, 0.0),
        TextStyle::Hint => (false, 11.0, DWRITE_FONT_WEIGHT_NORMAL, 0.0),
    };
    Spec { display, size, weight, tracking_em }
}

#[derive(Hash, PartialEq, Eq)]
struct LayoutKey {
    text: String,
    style: TextStyle,
    width: u32,
    height: u32,
    align: Align,
}

pub struct TextSystem {
    factory: IDWriteFactory,
    text_family: HSTRING,
    display_family: HSTRING,
    typography: IDWriteTypography,
    formats: HashMap<TextStyle, IDWriteTextFormat>,
    layouts: HashMap<LayoutKey, IDWriteTextLayout>,
    lines: HashMap<TextStyle, (f32, f32)>,
    scale: f32,
}

impl TextSystem {
    pub fn new(scale: f32) -> Result<Self> {
        let factory: IDWriteFactory =
            unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED) }.context("creating DirectWrite factory")?;
        let text_family = pick_family(&factory, "Segoe UI Variable Text");
        let display_family = pick_family(&factory, "Segoe UI Variable Display");
        let typography = unsafe { factory.CreateTypography() }.context("creating typography")?;
        unsafe {
            typography
                .AddFontFeature(DWRITE_FONT_FEATURE { nameTag: DWRITE_FONT_FEATURE_TAG_TABULAR_FIGURES, parameter: 1 })
                .context("enabling tabular figures")?;
        }
        let mut system = Self {
            factory,
            text_family,
            display_family,
            typography,
            formats: HashMap::new(),
            layouts: HashMap::new(),
            lines: HashMap::new(),
            scale,
        };
        system.set_scale(scale)?;
        Ok(system)
    }

    pub fn set_scale(&mut self, scale: f32) -> Result<()> {
        self.scale = scale;
        self.layouts.clear();
        self.lines.clear();
        let mut formats = HashMap::new();
        for style in ALL_STYLES {
            formats.insert(style, self.create_format(style)?);
        }
        self.formats = formats;
        Ok(())
    }

    fn create_format(&self, style: TextStyle) -> Result<IDWriteTextFormat> {
        let spec = spec(style);
        let family = if spec.display { &self.display_family } else { &self.text_family };
        unsafe {
            let format = self
                .factory
                .CreateTextFormat(
                    family,
                    None::<&IDWriteFontCollection>,
                    spec.weight,
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    spec.size * self.scale,
                    w!("en-us"),
                )
                .context("creating text format")?;
            format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
            let sign = self.factory.CreateEllipsisTrimmingSign(&format)?;
            let trimming = DWRITE_TRIMMING {
                granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                delimiter: 0,
                delimiterCount: 0,
            };
            format.SetTrimming(&trimming, &sign)?;
            Ok(format)
        }
    }

    pub fn layout(&mut self, text: &str, style: TextStyle, width: f32, height: f32, align: Align) -> Result<IDWriteTextLayout> {
        let key = LayoutKey {
            text: text.to_string(),
            style,
            width: width.max(0.0).round() as u32,
            height: height.max(0.0).round() as u32,
            align,
        };
        if let Some(found) = self.layouts.get(&key) {
            return Ok(found.clone());
        }
        let made = self.create_layout(&key)?;
        if self.layouts.len() >= LAYOUT_CACHE_LIMIT {
            self.layouts.clear();
        }
        self.layouts.insert(key, made.clone());
        Ok(made)
    }

    fn create_layout(&self, key: &LayoutKey) -> Result<IDWriteTextLayout> {
        let format = self.formats.get(&key.style).context("missing text format")?;
        let wide: Vec<u16> = key.text.encode_utf16().collect();
        let range = DWRITE_TEXT_RANGE { startPosition: 0, length: wide.len() as u32 };
        let alignment = match key.align {
            Align::Left => DWRITE_TEXT_ALIGNMENT_LEADING,
            Align::Center => DWRITE_TEXT_ALIGNMENT_CENTER,
            Align::Right => DWRITE_TEXT_ALIGNMENT_TRAILING,
        };
        let spec = spec(key.style);
        unsafe {
            let layout = self
                .factory
                .CreateTextLayout(&wide, format, key.width as f32, key.height as f32)
                .context("creating text layout")?;
            layout.SetTextAlignment(alignment)?;
            layout.SetTypography(&self.typography, range)?;
            if spec.tracking_em > 0.0 {
                let spacing = spec.tracking_em * spec.size * self.scale;
                layout.cast::<IDWriteTextLayout1>()?.SetCharacterSpacing(0.0, spacing, 0.0, range)?;
            }
            Ok(layout)
        }
    }

    pub fn width(&mut self, text: &str, style: TextStyle) -> f32 {
        let measured = self.layout(text, style, MEASURE_EXTENT, MEASURE_EXTENT, Align::Left).and_then(|layout| {
            let mut metrics = DWRITE_TEXT_METRICS::default();
            unsafe { layout.GetMetrics(&mut metrics)? };
            Ok(metrics.widthIncludingTrailingWhitespace)
        });
        match measured {
            Ok(w) => w.ceil(),
            Err(e) => {
                tracing::warn!("measuring text: {e:#}");
                0.0
            }
        }
    }

    pub fn line(&mut self, style: TextStyle) -> (f32, f32) {
        if let Some(found) = self.lines.get(&style) {
            return *found;
        }
        let measured = self.layout("Ag", style, MEASURE_EXTENT, 0.0, Align::Left).and_then(|layout| {
            let mut lines = [DWRITE_LINE_METRICS::default()];
            let mut count = 0u32;
            unsafe { layout.GetLineMetrics(Some(&mut lines), &mut count)? };
            Ok((lines[0].height, lines[0].baseline))
        });
        let value = measured.unwrap_or_else(|e| {
            tracing::warn!("measuring line: {e:#}");
            let size = spec(style).size * self.scale;
            (size * 1.33, size)
        });
        self.lines.insert(style, value);
        value
    }
}

fn pick_family(factory: &IDWriteFactory, preferred: &str) -> HSTRING {
    let wanted = HSTRING::from(preferred);
    let mut collection = None;
    let found = unsafe {
        factory.GetSystemFontCollection(&mut collection, false).ok().and_then(|()| {
            let collection = collection?;
            let mut index = 0u32;
            let mut exists = BOOL(0);
            collection.FindFamilyName(&wanted, &mut index, &mut exists).ok()?;
            exists.as_bool().then_some(())
        })
    };
    match found {
        Some(()) => wanted,
        None => HSTRING::from("Segoe UI"),
    }
}
