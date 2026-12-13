#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub left: u32,
    pub top: u32,
    pub right: u32,
    pub bottom: u32,
}

impl Rect {
    pub fn full(width: u32, height: u32) -> Self {
        Self {
            left: 0,
            top: 0,
            right: width,
            bottom: height,
        }
    }

    pub fn width(&self) -> u32 {
        self.right - self.left
    }

    pub fn height(&self) -> u32 {
        self.bottom - self.top
    }
}

pub fn letterbox(src_w: u32, src_h: u32, dst_w: u32, dst_h: u32) -> Rect {
    if src_w == 0 || src_h == 0 || dst_w == 0 || dst_h == 0 {
        return Rect::full(dst_w, dst_h);
    }
    let (sw, sh, dw, dh) = (
        u64::from(src_w),
        u64::from(src_h),
        u64::from(dst_w),
        u64::from(dst_h),
    );
    let (w, h) = if sw * dh >= sh * dw {
        (dw, round_div(sh * dw, sw))
    } else {
        (round_div(sw * dh, sh), dh)
    };
    let w = even_within(w, dw);
    let h = even_within(h, dh);
    let left = ((dw - w) / 2) & !1;
    let top = ((dh - h) / 2) & !1;
    Rect {
        left: left as u32,
        top: top as u32,
        right: (left + w) as u32,
        bottom: (top + h) as u32,
    }
}

fn round_div(numerator: u64, denominator: u64) -> u64 {
    (numerator + denominator / 2) / denominator
}

fn even_within(value: u64, max: u64) -> u64 {
    let even = (value + 1) & !1;
    even.min(max).max(2.min(max))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(left: u32, top: u32, right: u32, bottom: u32) -> Rect {
        Rect {
            left,
            top,
            right,
            bottom,
        }
    }

    #[test]
    fn same_aspect_fills_output() {
        assert_eq!(letterbox(2560, 1440, 1920, 1080), rect(0, 0, 1920, 1080));
        assert_eq!(letterbox(1920, 1080, 1920, 1080), rect(0, 0, 1920, 1080));
    }

    #[test]
    fn taller_source_gets_pillarbox() {
        assert_eq!(letterbox(1920, 1200, 1920, 1080), rect(96, 0, 1824, 1080));
    }

    #[test]
    fn wider_source_gets_letterbox() {
        assert_eq!(letterbox(3440, 1440, 1920, 1080), rect(0, 138, 1920, 942));
    }

    #[test]
    fn portrait_source_is_centered() {
        let r = letterbox(1080, 1920, 1920, 1080);
        assert_eq!(r, rect(656, 0, 1264, 1080));
        assert_eq!(r.width(), 608);
    }

    #[test]
    fn edges_are_even_for_nv12() {
        for (sw, sh) in [
            (1366, 768),
            (1600, 900),
            (1280, 1024),
            (800, 600),
            (3840, 1600),
        ] {
            let r = letterbox(sw, sh, 1920, 1080);
            for v in [r.left, r.top, r.right, r.bottom] {
                assert_eq!(v % 2, 0, "{sw}x{sh} gave {r:?}");
            }
            assert!(r.right <= 1920 && r.bottom <= 1080);
        }
    }

    #[test]
    fn degenerate_source_uses_full_output() {
        assert_eq!(letterbox(0, 1080, 1920, 1080), rect(0, 0, 1920, 1080));
        assert_eq!(letterbox(1920, 0, 1280, 720), rect(0, 0, 1280, 720));
    }

    #[test]
    fn extreme_aspect_keeps_minimum_size() {
        let r = letterbox(10000, 1, 1920, 1080);
        assert_eq!(r.height(), 2);
        assert_eq!(r.width(), 1920);
    }
}
