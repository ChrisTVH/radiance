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
