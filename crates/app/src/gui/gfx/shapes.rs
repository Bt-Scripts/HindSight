use anyhow::{Context, Result};
use std::collections::HashMap;
use windows::Foundation::Numerics::Vector2;
use windows::Win32::Graphics::Direct2D::Common::{
    D2D_SIZE_F, D2D1_FIGURE_BEGIN_FILLED, D2D1_FIGURE_BEGIN_HOLLOW, D2D1_FIGURE_END_CLOSED, D2D1_FIGURE_END_OPEN,
    D2D1_FILL_MODE_WINDING,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_ARC_SEGMENT, D2D1_ARC_SIZE_LARGE, D2D1_ARC_SIZE_SMALL, D2D1_CAP_STYLE_ROUND, D2D1_DASH_STYLE_SOLID,
    D2D1_LINE_JOIN_ROUND, D2D1_STROKE_STYLE_PROPERTIES, D2D1_SWEEP_DIRECTION_CLOCKWISE,
    D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE, ID2D1Factory, ID2D1Factory1, ID2D1GeometrySink, ID2D1PathGeometry1, ID2D1StrokeStyle,
};

pub const ICON_UNITS: f32 = 16.0;
pub const ICON_STROKE: f32 = 1.5;
pub const RING_RADIUS: f32 = 0.36;
pub const RING_STROKE: f32 = 0.15;
pub const DOT_RADIUS: f32 = 0.14;
pub const PLATE_RADIUS: f32 = 0.22;
pub const PLATE_SCALE: f32 = 0.64;
const GAP_START_DEG: f32 = 95.0;
const GAP_END_DEG: f32 = 160.0;
const ARROW_HALF_BASE: f32 = 0.13;
const ARROW_APEX_DEG: f32 = 125.0;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Icon {
    Clips,
    Settings,
    Folder,
    Play,
    Pause,
    Volume,
    Muted,
    Back,
    ChevronDown,
    Copy,
    Trash,
    External,
    Check,
    Screen,
    App,
}

const ALL_ICONS: [Icon; 15] = [
    Icon::Clips,
    Icon::Settings,
    Icon::Folder,
    Icon::Play,
    Icon::Pause,
    Icon::Volume,
    Icon::Muted,
    Icon::Back,
    Icon::ChevronDown,
    Icon::Copy,
    Icon::Trash,
    Icon::External,
    Icon::Check,
    Icon::Screen,
    Icon::App,
];

pub struct IconGeometry {
    pub stroke: ID2D1PathGeometry1,
    pub filled: bool,
}

pub struct Shapes {
    icons: HashMap<Icon, IconGeometry>,
    pub round: ID2D1StrokeStyle,
    pub ring: ID2D1PathGeometry1,
    pub arrow: ID2D1PathGeometry1,
}

impl Shapes {
    pub fn new(factory: &ID2D1Factory1) -> Result<Self> {
        let props = D2D1_STROKE_STYLE_PROPERTIES {
            startCap: D2D1_CAP_STYLE_ROUND,
            endCap: D2D1_CAP_STYLE_ROUND,
            dashCap: D2D1_CAP_STYLE_ROUND,
            lineJoin: D2D1_LINE_JOIN_ROUND,
            miterLimit: 10.0,
            dashStyle: D2D1_DASH_STYLE_SOLID,
            dashOffset: 0.0,
        };
        let base: &ID2D1Factory = factory;
        let round = unsafe { base.CreateStrokeStyle(&props, None) }.context("creating stroke style")?;
        let mut icons = HashMap::new();
        for icon in ALL_ICONS {
            let stroke = build(factory, |pen| draw_icon(icon, pen))?;
            icons.insert(icon, IconGeometry { stroke, filled: matches!(icon, Icon::Play | Icon::Pause) });
        }
        let ring = build(factory, |pen| {
            let (sx, sy) = polar(GAP_END_DEG, RING_RADIUS);
            let (ex, ey) = polar(GAP_START_DEG, RING_RADIUS);
            pen.start(sx, sy, false);
            pen.arc(ex, ey, RING_RADIUS, false, true);
        })?;
        let arrow = build(factory, |pen| {
            let points = [
                polar(GAP_START_DEG, RING_RADIUS - ARROW_HALF_BASE),
                polar(GAP_START_DEG, RING_RADIUS + ARROW_HALF_BASE),
                polar(ARROW_APEX_DEG, RING_RADIUS),
            ];
            pen.poly(&points, true, true);
        })?;
        Ok(Self { icons, round, ring, arrow })
    }

    pub fn icon(&self, icon: Icon) -> Option<&IconGeometry> {
        self.icons.get(&icon)
    }
}

fn polar(deg: f32, radius: f32) -> (f32, f32) {
    let rad = deg.to_radians();
    (0.5 + radius * rad.cos(), 0.5 - radius * rad.sin())
}

pub struct Pen {
    sink: ID2D1GeometrySink,
    open: bool,
}

impl Pen {
    fn start(&mut self, x: f32, y: f32, filled: bool) {
        if self.open {
            unsafe { self.sink.EndFigure(D2D1_FIGURE_END_OPEN) };
        }
        let begin = if filled { D2D1_FIGURE_BEGIN_FILLED } else { D2D1_FIGURE_BEGIN_HOLLOW };
        unsafe { self.sink.BeginFigure(Vector2 { x, y }, begin) };
        self.open = true;
    }

    fn line(&mut self, x: f32, y: f32) {
        unsafe { self.sink.AddLine(Vector2 { x, y }) };
    }

    fn arc(&mut self, x: f32, y: f32, radius: f32, clockwise: bool, large: bool) {
        let segment = D2D1_ARC_SEGMENT {
            point: Vector2 { x, y },
            size: D2D_SIZE_F { width: radius, height: radius },
            rotationAngle: 0.0,
            sweepDirection: if clockwise { D2D1_SWEEP_DIRECTION_CLOCKWISE } else { D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE },
            arcSize: if large { D2D1_ARC_SIZE_LARGE } else { D2D1_ARC_SIZE_SMALL },
        };
        unsafe { self.sink.AddArc(&segment) };
    }

    fn close(&mut self) {
        unsafe { self.sink.EndFigure(D2D1_FIGURE_END_CLOSED) };
        self.open = false;
    }

    fn poly(&mut self, points: &[(f32, f32)], closed: bool, filled: bool) {
        let Some((&(x0, y0), rest)) = points.split_first() else {
            return;
        };
        self.start(x0, y0, filled);
        for &(x, y) in rest {
            self.line(x, y);
        }
        if closed {
            self.close();
        }
    }

    fn round_rect(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32, filled: bool) {
        self.start(x + r, y, filled);
        self.line(x + w - r, y);
        self.arc(x + w, y + r, r, true, false);
        self.line(x + w, y + h - r);
        self.arc(x + w - r, y + h, r, true, false);
        self.line(x + r, y + h);
        self.arc(x, y + h - r, r, true, false);
        self.line(x, y + r);
        self.arc(x + r, y, r, true, false);
        self.close();
    }

    fn circle(&mut self, cx: f32, cy: f32, r: f32) {
        self.start(cx - r, cy, false);
        self.arc(cx + r, cy, r, true, false);
        self.arc(cx - r, cy, r, true, false);
        self.close();
    }

    fn segment(&mut self, x0: f32, y0: f32, x1: f32, y1: f32) {
        self.poly(&[(x0, y0), (x1, y1)], false, false);
    }

    fn finish(mut self) -> Result<()> {
        if self.open {
            unsafe { self.sink.EndFigure(D2D1_FIGURE_END_OPEN) };
            self.open = false;
        }
        unsafe { self.sink.Close() }.context("closing geometry")
    }
}

fn build(factory: &ID2D1Factory1, draw: impl FnOnce(&mut Pen)) -> Result<ID2D1PathGeometry1> {
    let geometry = unsafe { factory.CreatePathGeometry() }.context("creating path geometry")?;
    let sink = unsafe { geometry.Open() }.context("opening path geometry")?;
    unsafe { sink.SetFillMode(D2D1_FILL_MODE_WINDING) };
    let mut pen = Pen { sink, open: false };
    draw(&mut pen);
    pen.finish()?;
    Ok(geometry)
}

fn draw_icon(icon: Icon, pen: &mut Pen) {
    match icon {
        Icon::Clips => {
            for (x, y) in [(2.0, 2.0), (9.0, 2.0), (2.0, 9.0), (9.0, 9.0)] {
                pen.round_rect(x, y, 5.0, 5.0, 1.5, false);
            }
        }
        Icon::Settings => {
            for (y, knob) in [(3.5, 10.0), (8.0, 5.0), (12.5, 11.0)] {
                pen.segment(2.0, y, knob - 1.75, y);
                pen.segment(knob + 1.75, y, 14.0, y);
                pen.circle(knob, y, 1.75);
            }
        }
        Icon::Folder => pen.poly(&[(2.0, 12.5), (2.0, 3.5), (6.0, 3.5), (7.5, 5.0), (14.0, 5.0), (14.0, 12.5)], true, false),
        Icon::Play => pen.poly(&[(5.0, 3.0), (13.0, 8.0), (5.0, 13.0)], true, true),
        Icon::Pause => {
            pen.round_rect(3.75, 3.0, 3.0, 10.0, 0.75, true);
            pen.round_rect(9.25, 3.0, 3.0, 10.0, 0.75, true);
        }
        Icon::Volume | Icon::Muted => {
            pen.poly(&[(2.0, 6.0), (4.5, 6.0), (8.0, 3.0), (8.0, 13.0), (4.5, 10.0), (2.0, 10.0)], true, false);
            if icon == Icon::Volume {
                pen.start(10.5, 6.0, false);
                pen.arc(10.5, 10.0, 2.9, true, false);
                pen.start(12.25, 3.75, false);
                pen.arc(12.25, 12.25, 6.0, true, false);
            } else {
                pen.segment(10.75, 6.0, 14.0, 10.0);
                pen.segment(14.0, 6.0, 10.75, 10.0);
            }
        }
        Icon::Back => pen.poly(&[(10.0, 3.0), (5.0, 8.0), (10.0, 13.0)], false, false),
        Icon::ChevronDown => pen.poly(&[(4.0, 6.0), (8.0, 10.0), (12.0, 6.0)], false, false),
        Icon::Copy => {
            pen.round_rect(5.5, 5.5, 8.0, 8.0, 1.5, false);
            pen.start(2.5, 10.5, false);
            pen.line(2.5, 4.0);
            pen.arc(4.0, 2.5, 1.5, true, false);
            pen.line(10.5, 2.5);
        }
        Icon::Trash => {
            pen.segment(2.5, 4.5, 13.5, 4.5);
            pen.poly(&[(6.0, 4.5), (6.0, 2.5), (10.0, 2.5), (10.0, 4.5)], false, false);
            pen.poly(&[(3.75, 4.5), (4.5, 13.5), (11.5, 13.5), (12.25, 4.5)], false, false);
            pen.segment(6.75, 7.0, 6.75, 11.0);
            pen.segment(9.25, 7.0, 9.25, 11.0);
        }
        Icon::External => {
            pen.poly(&[(7.0, 3.0), (3.0, 3.0), (3.0, 13.0), (13.0, 13.0), (13.0, 9.0)], false, false);
            pen.poly(&[(9.5, 3.0), (13.0, 3.0), (13.0, 6.5)], false, false);
            pen.segment(13.0, 3.0, 7.5, 8.5);
        }
        Icon::Check => pen.poly(&[(3.5, 8.5), (6.5, 11.5), (12.5, 4.5)], false, false),
        Icon::Screen => {
            pen.round_rect(1.75, 2.5, 12.5, 8.5, 1.5, false);
            pen.segment(8.0, 11.0, 8.0, 13.25);
            pen.segment(5.0, 13.25, 11.0, 13.25);
        }
        Icon::App => {
            pen.round_rect(2.0, 2.5, 12.0, 11.0, 2.0, false);
            pen.segment(2.0, 5.75, 14.0, 5.75);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn polar_matches_art_orientation() {
        let (x, y) = polar(90.0, 0.36);
        assert!((x - 0.5).abs() < 1e-6);
        assert!((y - 0.14).abs() < 1e-6);
    }

    #[test]
    fn every_icon_has_a_definition() {
        assert_eq!(ALL_ICONS.len(), 15);
    }
}
