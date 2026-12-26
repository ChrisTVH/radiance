//! Sample only the application subtree in a synthetic private desktop session.
use super::{Session, history_field, open_browser, processes::Processes};
use std::{
    fs, thread,
    time::{Duration, Instant},
};
#[derive(Clone, Copy)]
struct Usage {
    rss: u64,
    pss: u64,
    uss: u64,
}

impl Processes<'_> {
    fn usage(pid: u32) -> Option<Usage> {
        let raw = match fs::read_to_string(format!("/proc/{pid}/smaps_rollup")) {
            Ok(raw) => raw,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
            Err(e) => panic!("incomplete private RSS/PSS measurement for {pid}: {e}"),
        };
        let metric = |name: &str| {
            let field = raw.lines().find_map(|line| line.strip_prefix(name))?;
            let mut fields = field.split_whitespace();
            let value = fields.next()?.parse::<u64>().ok()?;
            (fields.next()? == "kB").then_some(value)
        };
        Some(Usage {
            rss: metric("Rss:")?,
            pss: metric("Pss:")?,
            uss: metric("Private_Clean:")? + metric("Private_Dirty:")?,
        })
    }

    fn sample(&self, label: &str, pid: u32, browser: bool) {
        // Matched settling windows reduce the influence of initial paint and
        // short-lived allocations. Report variation, not a rigid pass limit.
        const SAMPLES: usize = 7;
        thread::sleep(Duration::from_secs(2));
        let mut rss = [0; SAMPLES];
        let mut pss = [0; SAMPLES];
        let mut total_pss = [0; SAMPLES];
        let mut total_uss = [0; SAMPLES];
        for i in 0..SAMPLES {
            assert_eq!(self.helper().len(), usize::from(browser));
            let (usage, pss_sum, uss_sum) = self.wait_for("stable private memory sample", || {
                let members = self.app_tree();
                let usage = Self::usage(pid)?;
                let mut pss_sum = usage.pss;
                let mut uss_sum = usage.uss;
                for &other in members.keys().filter(|p| **p != pid) {
                    let mem = Self::usage(other)?;
                    pss_sum += mem.pss;
                    uss_sum += mem.uss;
                }
                (members == self.app_tree()).then_some((usage, pss_sum, uss_sum))
            });
            total_pss[i] = pss_sum;
            total_uss[i] = uss_sum;
            rss[i] = usage.rss;
            pss[i] = usage.pss;
            if i + 1 < SAMPLES {
                thread::sleep(Duration::from_millis(250));
            }
        }
        for (scope, name, values) in [
            ("MAIN", "RSS", &mut rss),
            ("MAIN", "PSS", &mut pss),
            ("TREE", "PSS", &mut total_pss),
            ("TREE", "USS", &mut total_uss),
        ] {
            values.sort_unstable();
            println!(
                "{scope} {label} {name}: median {} kB, range {}–{} kB ({SAMPLES} samples)",
                values[SAMPLES / 2],
                values[0],
                values[SAMPLES - 1]
            );
        }
    }
}

#[test]
#[ignore = "opt-in main-process RSS/PSS benchmark in the private outer Wayland fixture"]
fn actual_main_process_memory() {
    let mode = std::env::var("RADIANCE_INPUT_SMOKE_MEMORY").unwrap_or_else(|_| String::new());
    let (closed_only, baseline) = match mode.as_str() {
        "" => {
            println!("memory benchmark not requested; select full, closed-only or eager-reference");
            return;
        }
        "full" => (false, false),
        // Explicit comparison mode, solely for a previously verified binary
        // from before cold Home. Never relax the candidate lifecycle test.
        "eager-reference" => (false, true),
        "closed-only" => (true, false),
        _ => panic!("invalid RADIANCE_INPUT_SMOKE_MEMORY"),
    };
    let session = if closed_only {
        Session::start_closed_only()
    } else {
        Session::start()
    };
    let processes = Processes::for_session(&session);
    let seat = &session.seat;
    let (_, toolbar) = seat.wait("idle original Iced history", history_field);
    let pid = processes.wait_for("isolated download manager", || processes.main());
    processes.sample("initial idle", pid, false);
    if closed_only {
        session.quit_closed_only();
        return;
    }
    let started = Instant::now();
    let home = open_browser(seat, toolbar);
    println!(
        "TIMING open → Home frame: {} ms",
        started.elapsed().as_millis()
    );
    processes.sample("browser empty", pid, baseline);
    seat.click(home);
    let (url, fixture) = super::page::serve();
    seat.paste(&url);
    seat.copy(&url);
    let started = Instant::now();
    seat.key(28);
    let field = seat.wait("first local document", |frame| frame.marker([255, 0, 255]));
    println!(
        "TIMING submit → first local frame: {} ms",
        started.elapsed().as_millis()
    );
    fixture.join().unwrap();
    processes.sample("browser active", pid, true);
    seat.focus_field(field);
    seat.shortcut(17); // Close the last tab without closing the desktop.
    seat.wait("last tab closes browser", |frame| {
        history_field(frame).filter(|_| frame.field(0, super::SIZE[0], 330, 650).is_none())
    });
    processes.wait_for("browser helper exit", || {
        processes.helper().is_empty().then_some(())
    });
    processes.sample("browser closed", pid, false);
    session.quit();
}
