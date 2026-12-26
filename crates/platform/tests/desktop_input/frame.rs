//! Locate real UI fields without assuming a font metric.
use std::{fs, path::PathBuf};
#[derive(Default)]
pub(super) struct Frame {
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) rgba: Vec<u8>,
}

impl Frame {
    pub(super) fn pixel(&self, x: u32, y: u32) -> [u8; 3] {
        self.rgba[((y * self.width + x) * 4) as usize..][..3]
            .try_into()
            .unwrap()
    }

    pub(super) fn field(&self, xmin: u32, xmax: u32, ymin: u32, ymax: u32) -> Option<[f32; 2]> {
        let [x, y, right, bottom] = self.field_bounds(xmin, xmax, ymin, ymax)?;
        Some([(x + right) as f32 / 2., (y + bottom) as f32 / 2.])
    }

    pub(super) fn field_bounds(
        &self,
        xmin: u32,
        xmax: u32,
        ymin: u32,
        ymax: u32,
    ) -> Option<[u32; 4]> {
        self.exact_field_bounds(xmin, xmax, ymin, ymax)
            .or_else(|| self.blended_field_bounds(xmin, xmax, ymin, ymax))
    }

    fn exact_field_bounds(&self, xmin: u32, xmax: u32, ymin: u32, ymax: u32) -> Option<[u32; 4]> {
        // The reproducible dark theme uses these two border colours. Require
        // four straight edges, rather than assuming a particular font metric.
        let near = |a: [u8; 3], b: [u8; 3]| a.into_iter().zip(b).all(|(a, b)| a.abs_diff(b) <= 16);
        for y in ymin..ymax.min(self.height.saturating_sub(50)) {
            let mut x = xmin;
            while x < xmax.min(self.width) {
                let Some(color) = [[90, 77, 86], [139, 176, 192]]
                    .into_iter()
                    .find(|color| near(self.pixel(x, y), *color))
                else {
                    x += 1;
                    continue;
                };
                let start = x;
                while x < xmax.min(self.width) && near(self.pixel(x, y), color) {
                    x += 1;
                }
                if x - start < 100 {
                    continue;
                }
                let end = x - 1;
                for bottom in y + 20..=y + 45 {
                    // The desktop renderer can antialias corners and tile seams
                    // while preserving the snapped straight edges.
                    let vertical = |x| (y + 1..bottom).all(|i| near(self.pixel(x, i), color));
                    if (start..=end).all(|i| near(self.pixel(i, bottom), color))
                        && (vertical(start) || vertical(start.saturating_sub(1)))
                        && (vertical(end) || (end + 1 < self.width && vertical(end + 1)))
                    {
                        return Some([start, y, end, bottom]);
                    }
                }
            }
        }
        None
    }

    /// Iced can split a focused border across two neighboring pixels when
    /// the input is fractionally centered. Recognize palette blends, but
    /// still require a closed, contrasting rectangle with the field fill.
    fn blended_field_bounds(&self, xmin: u32, xmax: u32, ymin: u32, ymax: u32) -> Option<[u32; 4]> {
        const PANEL: [u8; 3] = [40, 33, 39];
        const FIELD: [u8; 3] = [30, 24, 28];
        const BORDERS: [[u8; 3]; 2] = [[90, 77, 86], [139, 176, 192]];
        let near = |a: [u8; 3], b: [u8; 3], tolerance| {
            a.into_iter()
                .zip(b)
                .all(|(a, b)| a.abs_diff(b) <= tolerance)
        };
        // The stronger pixel of an antialiased one-pixel line covers at
        // least roughly half the pixel. Match its hue to the actual border.
        let edge = |rgb: [u8; 3], border: [u8; 3]| {
            if rgb.iter().zip(PANEL).all(|(a, b)| a.abs_diff(b) < 17) {
                return false;
            }
            [PANEL, FIELD].into_iter().any(|bg| {
                let alpha = (f32::from(rgb[1]) - f32::from(bg[1]))
                    / (f32::from(border[1]) - f32::from(bg[1]));
                (0.30..=1.07).contains(&alpha)
                    && (0..3).all(|i| {
                        (f32::from(bg[i]) + alpha * (f32::from(border[i]) - f32::from(bg[i]))
                            - f32::from(rgb[i]))
                        .abs()
                            <= 5.
                    })
            })
        };
        let xmax = xmax.min(self.width.saturating_sub(2));
        let ymin = ymin.max(2);
        let ymax = ymax.min(self.height.saturating_sub(50));
        for y in ymin..ymax {
            for border in BORDERS {
                let mut x = xmin.max(2);
                while x < xmax {
                    let first = self.pixel(x, y);
                    if !edge(first, border) {
                        x += 1;
                        continue;
                    }
                    let start = x;
                    let aligned =
                        |xx| edge(self.pixel(xx, y), border) && near(self.pixel(xx, y), first, 8);
                    while x < xmax {
                        if aligned(x) {
                            x += 1;
                        } else if x + 1 < xmax && aligned(x + 1) {
                            // Tile boundaries can cover one isolated pixel.
                            x += 2;
                        } else {
                            break;
                        }
                    }
                    if x - start < 100 {
                        continue;
                    }
                    let end = x - 1;
                    // The matching run can omit the two mixed corner
                    // pixels. Sample adjacent columns to locate each side.
                    let check_vertical = |x: u32, bottom: u32| {
                        (y + 2..bottom.saturating_sub(1)).all(|yy| edge(self.pixel(x, yy), border))
                    };
                    for bottom in y + 20..=(y + 90).min(self.height.saturating_sub(3)) {
                        if end - start < (bottom - y) * 2
                            || !(start + 2..end - 1).all(|xx| edge(self.pixel(xx, bottom), border))
                        {
                            continue;
                        }
                        if !(start.saturating_sub(2)..=start + 2)
                            .any(|xx| check_vertical(xx, bottom))
                            || !(end.saturating_sub(2)..=(end + 2).min(self.width - 1))
                                .any(|xx| check_vertical(xx, bottom))
                        {
                            continue;
                        }
                        // Text/caret/selection can cover part of the input.
                        // A background row next to the edge remains plain,
                        // unlike a tab underline or an unrelated panel.
                        if !(start + 4..end - 3).step_by(5).all(|xx| {
                            near(self.pixel(xx, y + 3), FIELD, 5)
                                && near(self.pixel(xx, bottom - 3), FIELD, 5)
                        }) {
                            continue;
                        }
                        return Some([start, y, end, bottom]);
                    }
                }
            }
        }
        None
    }

    /// Locate a long vertical rule independent of font glyphs and anti-aliased
    /// edges. A software divider blends into two pixels, whereas Vulkan can
    /// draw the unblended theme color in one pixel.
    pub(super) fn vertical_rule(&self, from: u32, to: u32, colors: &[[u8; 3]]) -> Option<u32> {
        if self.height < 400 {
            return None;
        }
        (from..to.min(self.width)).find(|&x| {
            (150..self.height - 150).step_by(20).all(|y| {
                colors.iter().any(|color| {
                    self.pixel(x, y)
                        .into_iter()
                        .zip(color)
                        .all(|(a, &b)| a.abs_diff(b) <= 8)
                })
            })
        })
    }

    pub(super) fn marker(&self, color: [u8; 3]) -> Option<[f32; 2]> {
        let (mut x, mut y, mut count) = (0_u64, 0_u64, 0_u64);
        for (i, pixel) in self.rgba.as_chunks::<4>().0.iter().enumerate() {
            if pixel[..3] == color {
                x += i as u64 % u64::from(self.width);
                y += i as u64 / u64::from(self.width);
                count += 1;
            }
        }
        (count > 500).then(|| [x as f32 / count as f32, y as f32 / count as f32])
    }

    pub(super) fn marker_bounds(&self, color: [u8; 3]) -> Option<[u32; 4]> {
        let mut bounds = [self.width, self.height, 0, 0];
        let mut count = 0;
        for (i, pixel) in self.rgba.as_chunks::<4>().0.iter().enumerate() {
            if pixel[..3] == color {
                let x = i as u32 % self.width;
                let y = i as u32 / self.width;
                bounds[0] = bounds[0].min(x);
                bounds[1] = bounds[1].min(y);
                bounds[2] = bounds[2].max(x);
                bounds[3] = bounds[3].max(y);
                count += 1;
            }
        }
        (count > 500).then_some(bounds)
    }

    pub(super) fn capture(&self, name: &str) {
        let Some(dir) = std::env::var_os("RADIANCE_INPUT_SMOKE_CAPTURE_DIR") else {
            return;
        };
        if self.width == 0 || self.height == 0 {
            return;
        }
        let mut ppm = format!("P6\n{} {}\n255\n", self.width, self.height).into_bytes();
        for pixel in self.rgba.as_chunks::<4>().0 {
            ppm.extend_from_slice(&pixel[..3]);
        }
        fs::write(PathBuf::from(dir).join(format!("{name}.ppm")), ppm).unwrap();
    }
}

#[cfg(test)]
mod tests {
    use super::Frame;

    #[test]
    fn blended_field_requires_closed_edges_and_dark_fill() {
        for (height, scale) in [(24, 1), (48, 2)] {
            let width = 300 * scale;
            let mut frame = Frame {
                width,
                height: 160,
                rgba: [40, 33, 39, 255].repeat((width * 160) as usize),
            };
            let (left, top, right, bottom) = (23, 16, width - 23, 16 + height);
            let row = |f: &mut Frame, x: u32, y: u32, color: [u8; 3]| {
                f.rgba[((y * f.width + x) * 4) as usize..((y * f.width + x) * 4 + 3) as usize]
                    .copy_from_slice(&color);
            };
            for y in top..=bottom {
                for x in left..=right {
                    row(
                        &mut frame,
                        x,
                        y,
                        if y == top || y == bottom {
                            [99, 120, 131]
                        } else if x == left || x == right {
                            [139, 176, 192]
                        } else {
                            [30, 24, 28]
                        },
                    );
                }
            }
            // Independent tile seam in an otherwise continuous border.
            row(&mut frame, width / 2, top, [40, 33, 39]);
            let rect = frame
                .field_bounds(0, width, 0, 130)
                .expect("blended field at both text scales");
            assert!((left..=left + 2).contains(&rect[0]));
            assert_eq!(rect[1], top);
            assert_eq!(rect[3], bottom);
            for y in top..=bottom {
                row(&mut frame, right, y, [40, 33, 39]);
            }
            assert!(
                frame.field_bounds(0, width, 0, 130).is_none(),
                "open side is not a field"
            );
        }
    }
}
