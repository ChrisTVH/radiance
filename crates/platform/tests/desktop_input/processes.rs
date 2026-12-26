//! Observe only processes created by our private Wayland fixture.
use super::{Session, WAIT};
use std::{
    collections::BTreeMap,
    fs, io,
    path::Path,
    thread,
    time::{Duration, Instant},
};

pub(super) struct Processes<'a> {
    leader: u32,
    executable: &'a Path,
}

impl<'a> Processes<'a> {
    pub(super) fn for_session(session: &'a Session) -> Self {
        let (leader, executable) = session.process_identity();
        Self { leader, executable }
    }

    pub(super) fn main(&self) -> Option<u32> {
        // The private wrapper is not reaped until Session drops, so the
        // root PID cannot be reused. Search descendants, not the desktop.
        let found: Vec<_> = tree(self.leader)
            .into_keys()
            .filter(|pid| {
                fs::read_link(format!("/proc/{pid}/exe")).as_deref().ok() == Some(self.executable)
            })
            .collect();
        assert!(found.len() < 2, "multiple private main processes");
        found.first().copied()
    }

    pub(super) fn helper(&self) -> Vec<u32> {
        let helper = self.executable.with_file_name("radiance-browser-host");
        self.app_tree()
            .into_keys()
            .filter(|pid| {
                fs::read_link(format!("/proc/{pid}/exe")).as_deref().ok() == Some(&helper)
            })
            .collect()
    }

    pub(super) fn webkit(&self) -> Vec<u32> {
        self.app_tree()
            .into_keys()
            .filter(|pid| {
                // Linux may truncate comm after fifteen bytes. It is still
                // readable when sandboxing hides the executable symlink.
                fs::read_to_string(format!("/proc/{pid}/comm"))
                    .is_ok_and(|n| n.starts_with("WebKit"))
                    || fs::read_link(format!("/proc/{pid}/exe")).is_ok_and(|p| {
                        p.file_name()
                            .is_some_and(|n| n.as_encoded_bytes().starts_with(b"WebKit"))
                    })
            })
            .collect()
    }

    pub(super) fn app_tree(&self) -> BTreeMap<u32, u64> {
        tree(self.main().expect("private application running"))
    }

    pub(super) fn wait_for<T>(&self, label: &str, mut read: impl FnMut() -> Option<T>) -> T {
        let deadline = Instant::now() + WAIT;
        loop {
            if let Some(value) = read() {
                return value;
            }
            assert!(Instant::now() < deadline, "waiting for {label}");
            thread::sleep(Duration::from_millis(50));
        }
    }
}

// PIDs plus Linux start times identify the same processes across samplings.
// Follow all threads' actual children; nested WebKit sandbox groups may have
// a different PGID. Do not attribute the private D-Bus or test seat to Radiance.
fn tree(root: u32) -> BTreeMap<u32, u64> {
    let mut pending = vec![(root, None)];
    let mut members = BTreeMap::new();
    while let Some((pid, parent)) = pending.pop() {
        if members.contains_key(&pid) {
            continue;
        }
        let base = std::path::PathBuf::from(format!("/proc/{pid}"));
        let Some(stat) = present(fs::read_to_string(base.join("stat"))) else {
            continue;
        };
        let fields = stat.rsplit_once(')').expect("stat comm terminator").1;
        let mut fields = fields.split_whitespace();
        let ppid = fields.nth(1).expect("stat ppid").parse::<u32>().unwrap();
        let started = fields
            .nth(17)
            .expect("stat starttime")
            .parse::<u64>()
            .unwrap();
        if parent.is_some_and(|expected| expected != ppid) {
            continue;
        }
        members.insert(pid, started);
        let Some(tasks) = present(fs::read_dir(base.join("task"))) else {
            continue;
        };
        for task in tasks {
            let Some(task) = present(task) else {
                continue;
            };
            let Some(children) = present(fs::read_to_string(task.path().join("children"))) else {
                continue;
            };
            pending.extend(
                children
                    .split_whitespace()
                    .map(|s| (s.parse::<u32>().unwrap(), Some(pid))),
            );
        }
    }
    members
}

fn present<T>(result: io::Result<T>) -> Option<T> {
    match result {
        Ok(value) => Some(value),
        Err(e)
            if e.kind() == io::ErrorKind::NotFound
                || e.raw_os_error() == Some(rustix::io::Errno::SRCH.raw_os_error()) =>
        {
            None
        }
        Err(e) => panic!("cannot inspect the private process subtree: {e}"),
    }
}
