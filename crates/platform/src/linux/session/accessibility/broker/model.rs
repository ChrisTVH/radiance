//! No D-Bus, renderer, raw source strings, or authority inference in this model.
const LIMIT: f64 = 10_000_000.;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Authority {
    pub host: u64,
    pub tab: u64,
    pub document: u64,
    pub geometry: u64,
}
impl Authority {
    pub fn valid(self) -> bool {
        self.host > 0 && self.tab > 0 && self.document > 0 && self.geometry > 0
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}
impl Rect {
    pub fn valid(self) -> bool {
        [
            self.x,
            self.y,
            self.w,
            self.h,
            self.x + self.w,
            self.y + self.h,
        ]
        .iter()
        .all(|n| n.is_finite() && n.abs() <= LIMIT)
            && self.w >= 0.
            && self.h >= 0.
    }
    pub fn visible(self) -> bool {
        self.valid() && self.w > 0. && self.h > 0.
    }
    pub fn clip(self, other: Self) -> Self {
        let x = self.x.max(other.x);
        let y = self.y.max(other.y);
        Self {
            x,
            y,
            w: ((self.x + self.w).min(other.x + other.w) - x).max(0.),
            h: ((self.y + self.h).min(other.y + other.h) - y).max(0.),
        }
    }
    pub fn contains(self, x: f64, y: f64) -> bool {
        self.visible() && x >= self.x && y >= self.y && x < self.x + self.w && y < self.y + self.h
    }
    pub fn tuple(self) -> (i32, i32, i32, i32) {
        (
            self.x.round() as i32,
            self.y.round() as i32,
            self.w.round() as i32,
            self.h.round() as i32,
        )
    }
    pub fn from_tuple((x, y, w, h): (i32, i32, i32, i32)) -> Self {
        Self {
            x: x.into(),
            y: y.into(),
            w: w.into(),
            h: h.into(),
        }
    }
}
#[derive(Clone, Copy, Debug)]
pub struct Geometry {
    pub source_anchor: Rect,
    pub dest_panel: Rect,
    pub clip: Rect,
}
impl Geometry {
    pub fn valid(self) -> bool {
        self.source_anchor.visible()
            && self.dest_panel.visible()
            && self.clip.valid()
            && (0.25..=8.).contains(&(self.dest_panel.w / self.source_anchor.w))
            && (0.25..=8.).contains(&(self.dest_panel.h / self.source_anchor.h))
            && (self.dest_panel.w - self.source_anchor.w * self.dest_panel.h / self.source_anchor.h)
                .abs()
                <= 2.
    }
    pub fn window(self, r: Rect) -> Option<Rect> {
        if !self.valid() || !r.valid() {
            return None;
        }
        let sx = self.dest_panel.w / self.source_anchor.w;
        let sy = self.dest_panel.h / self.source_anchor.h;
        let out = Rect {
            x: self.dest_panel.x + (r.x - self.source_anchor.x) * sx,
            y: self.dest_panel.y + (r.y - self.source_anchor.y) * sy,
            w: r.w * sx,
            h: r.h * sy,
        };
        out.valid().then_some(out)
    }
    pub fn painted(self, r: Rect) -> Option<Rect> {
        self.window(r)
            .map(|r| r.clip(self.dest_panel).clip(self.clip))
    }
    pub fn source_point(self, x: f64, y: f64) -> Option<(i32, i32)> {
        if !self.valid() || !self.dest_panel.clip(self.clip).contains(x, y) {
            return None;
        }
        let sx = self.source_anchor.x
            + (x - self.dest_panel.x) * self.source_anchor.w / self.dest_panel.w;
        let sy = self.source_anchor.y
            + (y - self.dest_panel.y) * self.source_anchor.h / self.dest_panel.h;
        Some((sx.floor() as i32, sy.floor() as i32))
    }
    pub fn parent(self, r: Rect, p: Rect) -> Option<Rect> {
        let r = self.window(r)?;
        let p = self.window(p)?;
        Some(Rect {
            x: r.x - p.x,
            y: r.y - p.y,
            ..r
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stamp {
    pub epoch: u64,
    pub authority: Authority,
    pub focus_serial: u64,
    pub topology_revision: u64,
}
#[derive(Default)]
pub struct Gate {
    epoch: u64,
    current: Option<Stamp>,
    focused: bool,
}
impl Gate {
    pub fn start(&mut self, epoch: u64, authority: Authority) -> Option<Stamp> {
        self.revoke();
        if !authority.valid() || epoch <= self.epoch {
            return None;
        }
        self.epoch = epoch;
        let s = Stamp {
            epoch: self.epoch,
            authority,
            focus_serial: 0,
            topology_revision: 0,
        };
        self.current = Some(s);
        Some(s)
    }
    pub fn revoke(&mut self) {
        self.current = None;
        self.focused = false;
    }
    pub fn focus(&mut self, focused: bool) {
        if self.focused == focused {
            return;
        }
        if let Some(s) = self.current.as_mut() {
            let Some(next) = s.focus_serial.checked_add(1) else {
                self.revoke();
                return;
            };
            s.focus_serial = next;
            self.focused = focused;
        }
    }
    pub fn changed(&mut self) -> Option<Stamp> {
        let current = self.current.as_mut()?;
        current.topology_revision = current.topology_revision.checked_add(1)?;
        Some(*current)
    }
    pub fn stamp(&self, action: bool) -> Option<Stamp> {
        if action && !self.focused {
            return None;
        }
        self.current
    }
    pub fn current(&self, s: Stamp, action: bool) -> bool {
        self.current.is_some_and(|c| {
            c.epoch == s.epoch
                && c.authority == s.authority
                && c.topology_revision == s.topology_revision
                && (!action || (self.focused && c.focus_serial == s.focus_serial))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn auth() -> Authority {
        Authority {
            host: 1,
            tab: 2,
            document: 3,
            geometry: 4,
        }
    }
    #[test]
    fn scope_and_focus_revoke_delayed_requests() {
        let mut g = Gate::default();
        g.start(10, auth()).unwrap();
        assert!(g.stamp(true).is_none());
        g.focus(true);
        let action = g.stamp(true).unwrap();
        let read = g.stamp(false).unwrap();
        g.focus(false);
        g.focus(true);
        assert!(!g.current(action, true));
        assert!(g.current(read, false));
        g.revoke();
        assert!(!g.current(read, false));
        g.start(11, auth()).unwrap();
        assert!(!g.current(read, false));
    }
    #[test]
    fn document_geometry_owner_and_cover_generation_invalidate_reads_and_actions() {
        let mut gate = Gate::default();
        gate.start(51, auth()).unwrap();
        gate.focus(true);
        let original = gate.stamp(true).unwrap();
        gate.revoke(); // cover/hide
        assert!(!gate.current(original, false));
        assert!(gate.start(51, auth()).is_none(), "never reuse public paths");
        for (epoch, authority) in [
            (
                52,
                Authority {
                    document: 9,
                    ..auth()
                },
            ),
            (
                53,
                Authority {
                    geometry: 11,
                    ..auth()
                },
            ),
            (54, Authority { host: 7, ..auth() }),
        ] {
            gate.start(epoch, authority).unwrap();
            gate.focus(true);
            let current = gate.stamp(true).unwrap();
            assert!(gate.current(current, true));
            assert!(!gate.current(original, true));
            gate.revoke();
            assert!(!gate.current(current, true));
            assert!(!gate.current(current, false));
        }
    }
    #[test]
    fn geometry_calibration_clips_hits() {
        let anchor = Rect {
            x: 10.,
            y: 20.,
            w: 200.,
            h: 100.,
        };
        let dest = Rect {
            x: 410.,
            y: 95.,
            w: 250.,
            h: 125.,
        };
        let geom = Geometry {
            source_anchor: anchor,
            dest_panel: dest,
            clip: Rect { w: 125., ..dest },
        };
        let source = Rect {
            x: 100.,
            y: 40.,
            w: 100.,
            h: 30.,
        };
        let window = geom.window(source).unwrap();
        assert_eq!(
            window,
            Rect {
                x: 522.5,
                y: 120.,
                w: 125.,
                h: 37.5
            }
        );
        assert!(geom.painted(source).unwrap().contains(530., 130.));
        assert!(!geom.painted(source).unwrap().contains(540., 130.));
        assert_eq!(geom.source_point(530., 130.), Some((106, 48)));
        assert_eq!(geom.source_point(540., 130.), None);
        assert!(
            !Geometry {
                dest_panel: Rect { w: 40., ..dest },
                ..geom
            }
            .valid()
        );
    }
}
