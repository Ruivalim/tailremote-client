//! Where the video sits inside the view, and how a pointer position in the
//! view maps to the normalized coordinates the host expects.

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

/// The largest rect with the video's aspect ratio that fits in the view,
/// centred (what `resizeAspect` gravity draws). `None` while either size is
/// unknown or degenerate.
pub fn fit(view_w: f64, view_h: f64, video_w: f64, video_h: f64) -> Option<Rect> {
    let ok = |v: f64| v.is_finite() && v > 0.0;
    if !(ok(view_w) && ok(view_h) && ok(video_w) && ok(video_h)) {
        return None;
    }
    let scale = (view_w / video_w).min(view_h / video_h);
    let (w, h) = (video_w * scale, video_h * scale);
    Some(Rect {
        x: (view_w - w) / 2.0,
        y: (view_h - h) / 2.0,
        w,
        h,
    })
}

/// Whether two sizes have (nearly) the same aspect ratio, so one can replace
/// the other without reshaping the window.
pub fn same_shape(a: (u32, u32), b: (u32, u32)) -> bool {
    let cross = |x: u32, y: u32| f64::from(x) * f64::from(y);
    let (p, q) = (cross(a.0, b.1), cross(b.0, a.1));
    (p - q).abs() <= 0.01 * p.max(q)
}

/// Map a point in view coordinates (origin top left, y down) to 0..=1 on
/// each axis of the video rect. Points in the letterbox bars clamp to the
/// nearest edge, so dragging off the picture keeps the remote pointer at the
/// border instead of jumping.
pub fn normalize(r: Rect, px: f64, py: f64) -> (f64, f64) {
    let n = |p: f64, o: f64, len: f64| {
        let v = (p - o) / len;
        if v.is_finite() {
            v.clamp(0.0, 1.0)
        } else {
            0.0
        }
    };
    (n(px, r.x, r.w), n(py, r.y, r.h))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wide_video_in_tall_view_gets_bars_top_and_bottom() {
        // 2560x1080 into 1280x1000: width bound, scale 0.5, height 540.
        let r = fit(1280.0, 1000.0, 2560.0, 1080.0).unwrap();
        assert_eq!(r.w, 1280.0);
        assert_eq!(r.h, 540.0);
        assert_eq!(r.x, 0.0);
        assert_eq!(r.y, 230.0);
    }

    #[test]
    fn tall_video_in_wide_view_gets_side_bars() {
        let r = fit(1000.0, 500.0, 1000.0, 1000.0).unwrap();
        assert_eq!((r.x, r.y, r.w, r.h), (250.0, 0.0, 500.0, 500.0));
    }

    #[test]
    fn shape_ignores_scale_and_rounding_but_not_another_monitor() {
        assert!(same_shape((1920, 1080), (1280, 720)));
        assert!(same_shape((1920, 1080), (1366, 768)));
        assert!(!same_shape((1920, 1080), (2560, 1080)));
        assert!(!same_shape((1920, 1080), (1080, 1920)));
        assert!(!same_shape((1920, 1080), (0, 1080)));
    }

    #[test]
    fn unknown_or_bad_sizes_give_none() {
        assert!(fit(0.0, 100.0, 10.0, 10.0).is_none());
        assert!(fit(100.0, 100.0, 0.0, 10.0).is_none());
        assert!(fit(100.0, 100.0, f64::NAN, 10.0).is_none());
        assert!(fit(-5.0, 100.0, 10.0, 10.0).is_none());
        assert!(fit(f64::INFINITY, 100.0, 10.0, 10.0).is_none());
    }

    #[test]
    fn corners_and_centre_map_exactly() {
        let r = fit(1280.0, 1000.0, 2560.0, 1080.0).unwrap();
        assert_eq!(normalize(r, 0.0, 230.0), (0.0, 0.0));
        assert_eq!(normalize(r, 1280.0, 770.0), (1.0, 1.0));
        assert_eq!(normalize(r, 640.0, 500.0), (0.5, 0.5));
    }

    #[test]
    fn points_in_the_bars_clamp_to_the_edge() {
        let r = fit(1280.0, 1000.0, 2560.0, 1080.0).unwrap();
        assert_eq!(normalize(r, 640.0, 10.0), (0.5, 0.0));
        assert_eq!(normalize(r, -50.0, 990.0), (0.0, 1.0));
    }

    #[test]
    fn nan_point_does_not_poison_the_output() {
        let r = fit(100.0, 100.0, 100.0, 100.0).unwrap();
        assert_eq!(normalize(r, f64::NAN, 50.0), (0.0, 0.5));
    }
}
