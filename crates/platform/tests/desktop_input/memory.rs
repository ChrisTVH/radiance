//! Sample only the download manager of a synthetic private desktop session.
use super::{Session, WAIT, history_field, open_browser};
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};

#[derive(Clone, Copy)]
struct Usage {
    rss: u64,
    pss: u64,
}

/// The session launches its own unreaped process-group leader. Only visit its
/// descendants, checking parent and group identity before reading proc metadata.
struct Processes<'a> {
    leader: u32,
    executable: &'a Path,
}

impl Processes<'_> {
    fn group_member(&self, pid: u32, parent: Option<u32>) -> bool {
        let Ok(stat) = fs::read_to_string(format!("/proc/{pid}/stat")) else {
            return false;
        };
        let Some((_, fields)) = stat.rsplit_once(')') else {
            return false;
        };
        let mut fields = fields.split_whitespace();
        let ppid = fields.nth(1).and_then(|field| field.parse::<u32>().ok());
        let group = fields.next().and_then(|field| field.parse::<u32>().ok());
        group == Some(self.leader) && parent.is_none_or(|p| ppid == Some(p))
    }

    fn matching(&self, executable: &Path) -> Vec<u32> {
        let mut pending = vec![(self.leader, None)];
        let mut visited = BTreeSet::new();
        let mut result = Vec::new();
        while let Some((pid, parent)) = pending.pop() {
            if !visited.insert(pid) || !self.group_member(pid, parent) {
                continue;
            }
            let process = PathBuf::from(format!("/proc/{pid}"));
            if fs::read_link(process.join("exe")).as_deref().ok() == Some(executable) {
                result.push(pid);
            }
            // A child can be spawned by any thread of the private application.
            if let Ok(tasks) = fs::read_dir(process.join("task")) {
                for task in tasks.flatten() {
                    if let Ok(children) = fs::read_to_string(task.path().join("children")) {
                        pending.extend(
                            children
                                .split_whitespace()
                                .filter_map(|pid| pid.parse::<u32>().ok())
                                .map(|child| (child, Some(pid))),
                        );
                    }
                }
            }
        }
        result
    }

    fn wait_for<T>(&self, label: &str, mut read: impl FnMut() -> Option<T>) -> T {
        let deadline = Instant::now() + WAIT;
        loop {
            if let Some(value) = read() {
                return value;
            }
            assert!(Instant::now() < deadline, "waiting for {label}");
            thread::sleep(Duration::from_millis(50));
        }
    }

    fn usage(&self, pid: u32) -> Usage {
        assert_eq!(self.matching(self.executable), [pid]);
        let raw = fs::read_to_string(format!("/proc/{pid}/smaps_rollup"))
            .expect("read PSS/RSS of the isolated main process");
        let metric = |name: &str| {
            let field = raw
                .lines()
                .find_map(|line| line.strip_prefix(name))
                .expect("smaps_rollup metric");
            let mut fields = field.split_whitespace();
            let value = fields.next().unwrap().parse::<u64>().unwrap();
            assert_eq!(fields.next(), Some("kB"));
            value
        };
        let usage = Usage {
            rss: metric("Rss:"),
            pss: metric("Pss:"),
        };
        assert_eq!(self.matching(self.executable), [pid]);
        usage
    }

    fn sample(&self, label: &str, pid: u32, browser: bool) {
        // Matched settling windows reduce the influence of initial paint and
        // short-lived allocations. Report variation, not a rigid pass limit.
        const SAMPLES: usize = 7;
        let helper = self.executable.with_file_name("radiance-browser-host");
        thread::sleep(Duration::from_secs(2));
        let mut rss = [0; SAMPLES];
        let mut pss = [0; SAMPLES];
        for i in 0..SAMPLES {
            assert_eq!(self.matching(&helper).len(), usize::from(browser));
            let usage = self.usage(pid);
            rss[i] = usage.rss;
            pss[i] = usage.pss;
            if i + 1 < SAMPLES {
                thread::sleep(Duration::from_millis(250));
            }
        }
        for (name, values) in [("RSS", &mut rss), ("PSS", &mut pss)] {
            values.sort_unstable();
            println!(
                "MAIN {label} {name}: median {} kB, range {}–{} kB ({SAMPLES} samples)",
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
    let closed_only = match mode.as_str() {
        "" => {
            println!("memory benchmark not requested; select full or closed-only");
            return;
        }
        "full" => false,
        "closed-only" => true,
        _ => panic!("invalid RADIANCE_INPUT_SMOKE_MEMORY"),
    };
    let session = if closed_only {
        Session::start_closed_only()
    } else {
        Session::start()
    };
    let (leader, executable) = session.process_identity();
    let processes = Processes { leader, executable };
    let seat = &session.seat;
    let (_, toolbar) = seat.wait("idle original Iced history", history_field);
    let pid = processes.wait_for("isolated download manager", || {
        let matches = processes.matching(executable);
        match matches.as_slice() {
            [pid] => Some(*pid),
            _ => None,
        }
    });
    processes.sample("initial idle", pid, false);
    if closed_only {
        session.quit_closed_only();
        return;
    }
    let home = open_browser(seat, toolbar);
    let helper = executable.with_file_name("radiance-browser-host");
    processes.wait_for("browser helper startup", || {
        (processes.matching(&helper).len() == 1).then_some(())
    });
    processes.sample("browser open", pid, true);
    seat.focus_field(home);
    seat.shortcut(17); // Close the last tab without closing the desktop.
    seat.wait("last tab closes browser", |frame| {
        history_field(frame).filter(|_| frame.field(0, super::SIZE[0], 330, 650).is_none())
    });
    processes.wait_for("browser helper exit", || {
        processes.matching(&helper).is_empty().then_some(())
    });
    processes.sample("browser closed", pid, false);
    session.quit();
}
