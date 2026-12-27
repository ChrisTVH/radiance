//! Shared viewport dimensions and bounds, independent of a renderer.
pub(in crate::linux::browser) const MAX_EDGE: i32 = 8192;
pub(in crate::linux::browser) const MAX_PIXELS: i64 = 16_777_216;

#[cfg(any(feature = "offscreen", test))]
pub(in crate::linux::browser) fn bounded_size((w, h): (i32, i32), limit: i32) -> bool {
    (1..=limit.min(MAX_EDGE)).contains(&w)
        && (1..=limit.min(MAX_EDGE)).contains(&h)
        && i64::from(w) * i64::from(h) <= MAX_PIXELS
}

#[derive(Copy, Clone, PartialEq, Debug)]
#[cfg_attr(not(feature = "offscreen"), allow(dead_code))]
pub(in crate::linux::browser) struct Dimensions {
    pub logical: (i32, i32),
    pub physical: (i32, i32),
    pub scale: f64,
}
impl Dimensions {
    pub(in crate::linux::browser) fn new([w, h]: [u32; 2], scale: f32) -> Self {
        let (w, h) = (
            w.clamp(1, MAX_EDGE as u32) as f64,
            h.clamp(1, MAX_EDGE as u32) as f64,
        );
        let s = if scale.is_finite() {
            (scale as f64).clamp(0.5, 4.)
        } else {
            1.
        };
        let s = s
            .min(f64::from(MAX_EDGE) / w.max(h))
            .min((MAX_PIXELS as f64 / (w * h)).sqrt());
        Self {
            logical: (w as _, h as _),
            physical: ((w * s).floor().max(1.) as _, (h * s).floor().max(1.) as _),
            scale: s,
        }
    }
}

/// Physical pixels of a bounded private output for a logical viewport.
pub fn frame_size(size: [u32; 2], scale: f32) -> [u32; 2] {
    let (width, height) = Dimensions::new(size, scale).physical;
    [width as u32, height as u32]
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn buffer_dimensions_are_checked_with_no_signed_overflow() {
        assert!(bounded_size((4096, 4096), MAX_EDGE));
        assert!(bounded_size((8192, 2048), MAX_EDGE));
        assert!(!bounded_size((8192, 2049), MAX_EDGE));
        assert!(!bounded_size((4096, 1), 2048));
        assert!(!bounded_size((0, 1), MAX_EDGE));
        assert!(!bounded_size((i32::MAX, i32::MAX), MAX_EDGE));
        assert!(!bounded_size((i32::MIN, 1), MAX_EDGE));
    }
    #[test]
    fn bounded_pixels_despite_extreme_scale() {
        for s in [1., f32::NAN, 0., f32::INFINITY, 4.] {
            let d = Dimensions::new([u32::MAX, u32::MAX], s);
            assert!(i64::from(d.physical.0) * i64::from(d.physical.1) <= 16_777_216);
        }
        assert_eq!(Dimensions::new([200, 100], 1.5).physical, (300, 150));
    }
}
