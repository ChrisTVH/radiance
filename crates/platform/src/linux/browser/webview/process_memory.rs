//! One-shot Linux memory estimate for the browser helper and its child processes.
//!
//! WebKitGTK can share processes across views. Without a view-to-process mapping
//! this must never be reported as the memory consumption of an individual tab.

use std::{
    collections::HashMap,
    fs::{self, File},
    io::Read,
    path::Path,
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};

const MAX_PROCESSES: usize = 4096;
const MAX_DESCENDANTS: usize = 128;
const MAX_PROC_BYTES: u64 = 16 * 1024;
const CACHE_TIME: Duration = Duration::from_secs(3);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BrowserMemory {
    /// Proportional set size, including a proportional share of shared pages.
    PssKiB(u64),
    /// Sum of resident sets; shared pages may be counted more than once.
    RssKiB(u64),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Process {
    parent: u32,
    started: u64,
    zombie: bool,
}

fn read_bounded(path: &Path) -> Option<String> {
    let mut text = String::new();
    File::open(path)
        .ok()?
        .take(MAX_PROC_BYTES + 1)
        .read_to_string(&mut text)
        .ok()?;
    (text.len() as u64 <= MAX_PROC_BYTES).then_some(text)
}

fn parse_stat(text: &str) -> Option<Process> {
    // The comm field can contain spaces and parentheses. The fields after its
    // final closing parenthesis have fixed positions (proc_pid_stat(5)).
    let (_, fields) = text.rsplit_once(") ")?;
    let mut fields = fields.split_ascii_whitespace();
    let zombie = matches!(fields.next()?, "Z" | "X");
    let parent = fields.next()?.parse().ok()?;
    let started = fields.nth(17)?.parse().ok()?;
    Some(Process {
        parent,
        started,
        zombie,
    })
}

fn process_at(proc: &Path, pid: u32) -> Option<Process> {
    parse_stat(&read_bounded(&proc.join(pid.to_string()).join("stat"))?)
}

fn parse_uids(text: &str) -> Option<[u32; 4]> {
    let value = text.lines().find_map(|line| line.strip_prefix("Uid:"))?;
    let mut fields = value.split_ascii_whitespace();
    let ids = [
        fields.next()?.parse().ok()?,
        fields.next()?.parse().ok()?,
        fields.next()?.parse().ok()?,
        fields.next()?.parse().ok()?,
    ];
    fields.next().is_none().then_some(ids)
}

fn parse_kib(text: &str, name: &str) -> Option<u64> {
    let value = text.lines().find_map(|line| line.strip_prefix(name))?;
    let mut fields = value.split_ascii_whitespace();
    let amount = fields.next()?.parse().ok()?;
    (fields.next()? == "kB" && fields.next().is_none()).then_some(amount)
}

fn ancestors(processes: &HashMap<u32, Process>, pid: u32, root: u32) -> Option<Vec<u32>> {
    let mut chain = Vec::new();
    let mut cursor = pid;
    for _ in 0..MAX_DESCENDANTS {
        let process = processes.get(&cursor)?;
        if process.zombie || chain.contains(&cursor) {
            return None;
        }
        chain.push(cursor);
        if cursor == root {
            return Some(chain);
        }
        cursor = process.parent;
    }
    None
}

fn sample(proc: &Path, root: u32) -> Option<BrowserMemory> {
    let owner = parse_uids(&read_bounded(&proc.join(root.to_string()).join("status"))?)?;
    let mut processes = HashMap::new();
    // Inspect only process ancestry first. Never read a memory counter from an
    // unrelated process. Bound both the scan and the number of memory reads.
    let mut scanned = 0;
    for entry in fs::read_dir(proc).ok()? {
        let entry = entry.ok()?;
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|name| name.parse::<u32>().ok())
        else {
            continue;
        };
        scanned += 1;
        if scanned > MAX_PROCESSES {
            return None;
        }
        if let Some(process) = process_at(proc, pid) {
            processes.insert(pid, process);
        }
    }
    let mut members = Vec::new();
    for pid in processes.keys().copied() {
        if let Some(chain) = ancestors(&processes, pid, root) {
            members.push((pid, chain));
            if members.len() > MAX_DESCENDANTS {
                return None;
            }
        }
    }
    if members.is_empty() {
        return None;
    }

    let unchanged_chain = |chain: &[u32]| {
        chain
            .iter()
            .all(|&pid| process_at(proc, pid).as_ref() == processes.get(&pid))
    };
    let mut pss = Some(0_u64);
    let mut rss = 0_u64;
    for (pid, chain) in members {
        let path = proc.join(pid.to_string());
        if !unchanged_chain(&chain) {
            // A process exited, changed parent, or its PID was recycled.
            // An incomplete estimate would misleadingly undercount memory.
            return None;
        }
        let status = read_bounded(&path.join("status"))?;
        // proc directory metadata may be owned by root for a non-dumpable
        // process. The actual mapped UIDs in status prove same-user ownership.
        if parse_uids(&status)? != owner {
            return None;
        }
        let resident = parse_kib(&status, "VmRSS:")?;
        rss = rss.checked_add(resident)?;
        if let Some(previous) = pss {
            pss = read_bounded(&path.join("smaps_rollup"))
                .and_then(|text| parse_kib(&text, "Pss:"))
                .and_then(|value| previous.checked_add(value));
        }
        if !unchanged_chain(&chain) {
            return None;
        }
    }
    pss.map(BrowserMemory::PssKiB)
        .or(Some(BrowserMemory::RssKiB(rss)))
}

/// Sample the calling browser helper's complete process tree.
///
/// Call on a worker, not the GTK thread. The small cache coalesces nearby hover
/// requests; no timer or background sampling runs when there are no requests.
pub fn browser_memory() -> Option<BrowserMemory> {
    type Cache = Option<(Instant, Option<BrowserMemory>)>;
    static CACHE: OnceLock<Mutex<Cache>> = OnceLock::new();
    let mut cache = CACHE.get_or_init(|| Mutex::new(None)).lock().ok()?;
    if let Some((time, memory)) = *cache
        && time.elapsed() < CACHE_TIME
    {
        return memory;
    }
    let memory = sample(Path::new("/proc"), std::process::id());
    *cache = Some((Instant::now(), memory));
    memory
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fake_process(proc: &Path, pid: u32, parent: u32, rss: u64, pss: Option<u64>) {
        let path = proc.join(pid.to_string());
        fs::create_dir(&path).unwrap();
        let middle = ["0"; 17].join(" ");
        fs::write(
            path.join("stat"),
            format!("{pid} (a process) ) S {parent} {middle} 1234 0 0"),
        )
        .unwrap();
        fs::write(
            path.join("status"),
            format!("Uid: 1000 1000 1000 1000\nVmRSS:\t{rss} kB\n"),
        )
        .unwrap();
        if let Some(pss) = pss {
            fs::write(
                path.join("smaps_rollup"),
                format!("Pss:\t{pss} kB\nPss_Dirty: 999 kB\n"),
            )
            .unwrap();
        }
    }

    #[test]
    fn aggregates_only_helper_and_descendants() {
        let dir = tempfile::tempdir().unwrap();
        fake_process(dir.path(), 10, 1, 4000, Some(1000));
        fake_process(dir.path(), 11, 10, 8000, Some(2000));
        fake_process(dir.path(), 12, 11, 9000, Some(3000));
        fake_process(dir.path(), 99, 1, 80_000, None);
        assert_eq!(sample(dir.path(), 10), Some(BrowserMemory::PssKiB(6000)));
        fs::remove_file(dir.path().join("11/smaps_rollup")).unwrap();
        assert_eq!(sample(dir.path(), 10), Some(BrowserMemory::RssKiB(21_000)));
        fs::remove_file(dir.path().join("12/status")).unwrap();
        assert_eq!(sample(dir.path(), 10), None);
    }

    #[test]
    fn parsers_handle_process_names_and_reject_invalid_units() {
        assert_eq!(
            parse_stat(&format!(
                "55 (odd ) name) S 42 {} 1234 0",
                ["0"; 17].join(" ")
            )),
            Some(Process {
                parent: 42,
                started: 1234,
                zombie: false
            }),
        );
        assert_eq!(parse_kib("Pss_Dirty: 7 kB\nPss: 12 kB", "Pss:"), Some(12));
        assert_eq!(parse_kib("VmRSS: 12 bytes", "VmRSS:"), None);
        assert_eq!(parse_kib("VmRSS: 12 kB extra", "VmRSS:"), None);
    }
}
