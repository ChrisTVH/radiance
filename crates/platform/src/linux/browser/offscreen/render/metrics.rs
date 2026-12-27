//! Opt-in aggregate timings for the compositor; never inspect frame contents.
use std::{
    io::{self, Write},
    time::{Duration, Instant},
};

const REPORT_AFTER_DRAWS: u64 = 120;

#[derive(Default)]
pub(super) struct Phase {
    pub(super) samples: u64,
    total: Duration,
    max: Duration,
}

impl Phase {
    pub(super) fn record(&mut self, elapsed: Duration) {
        self.samples += 1;
        self.total += elapsed;
        self.max = self.max.max(elapsed);
    }

    fn average_ms(&self) -> f64 {
        self.total.as_secs_f64() * 1000. / self.samples.max(1) as f64
    }

    fn max_ms(&self) -> f64 {
        self.max.as_secs_f64() * 1000.
    }
}

#[derive(Default)]
pub(super) struct Metrics {
    pub(super) draws: u64,
    pub(super) damaged: u64,
    pub(super) damaged_pixels_upper: u64,
    pub(super) total_pixels: u64,
    pub(super) bytes_read: u64,
    pub(super) blocked: u64,
    pub(super) render: Phase,
    pub(super) readback: Phase,
    pub(super) map: Phase,
    pub(super) copy: Phase,
    pub(super) direct: Phase,
    pub(super) cleanup: Phase,
}

impl Metrics {
    pub(super) fn enabled() -> Option<Self> {
        (std::env::var("RADIANCE_BROWSER_RENDER_METRICS").as_deref() == Ok("1")).then(Self::default)
    }

    pub(super) fn maybe_report(&mut self) {
        if self.draws >= REPORT_AFTER_DRAWS {
            self.report();
            *self = Self::default();
        }
    }

    pub(super) fn report(&self) {
        if self.draws == 0 {
            return;
        }
        let coverage = self.damaged_pixels_upper as f64 / self.total_pixels.max(1) as f64;
        let _ = writeln!(
            io::stderr().lock(),
            "Radiance render metrics: draws={} damaged={} published={} direct={} credit_blocked={} \
             damage_upper_pct={:.2} readback_bytes={} \
             render_ms={:.3}/{:.3} readback_ms={:.3}/{:.3} map_ms={:.3}/{:.3} \
             copy_ms={:.3}/{:.3} direct_ms={:.3}/{:.3} cleanup_ms={:.3}/{:.3} (mean/max)",
            self.draws,
            self.damaged,
            self.copy.samples + self.direct.samples,
            self.direct.samples,
            self.blocked,
            coverage * 100.,
            self.bytes_read,
            self.render.average_ms(),
            self.render.max_ms(),
            self.readback.average_ms(),
            self.readback.max_ms(),
            self.map.average_ms(),
            self.map.max_ms(),
            self.copy.average_ms(),
            self.copy.max_ms(),
            self.direct.average_ms(),
            self.direct.max_ms(),
            self.cleanup.average_ms(),
            self.cleanup.max_ms(),
        );
    }
}

pub(super) fn start(metrics: &Option<Metrics>) -> Option<Instant> {
    metrics.as_ref().map(|_| Instant::now())
}
