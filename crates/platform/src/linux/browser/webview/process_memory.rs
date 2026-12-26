//! One-shot Linux memory estimate for the browser helper’s WebKit content processes.
//!
//! WebKitGTK can share processes across views. Without a view-to-process mapping
//! this must never be reported as the memory consumption of an individual tab.
//! Network, compositor, sandbox and profile-storage processes are excluded.

use std::{
    collections::{BTreeSet, HashMap},
    fs::{self, File},
    io::Read,
    path::Path,
    sync::{Arc, Mutex, OnceLock},
    time::{Duration, Instant},
};

const MAX_TASKS: usize = 4096;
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

fn unchanged_chain(proc: &Path, processes: &HashMap<u32, Process>, chain: &[u32]) -> bool {
    chain
        .iter()
        .all(|&pid| process_at(proc, pid).as_ref() == processes.get(&pid))
}

/// The GTK port installs its renderer executable in the API-versioned
/// libexec directory. Match the kernel's executable link, not the process
/// title or command line. The installation prefix is distribution dependent.
fn web_content_executable(executable: &Path) -> Option<bool> {
    let name = executable.file_name()?.as_encoded_bytes();
    if name == b"WebKitWebProcess (deleted)" {
        // A live executable retired during a package update is not verified.
        return None;
    }
    if name != b"WebKitWebProcess" {
        return Some(false);
    }
    executable
        .parent()
        .and_then(Path::file_name)
        .filter(|directory| *directory == "webkitgtk-6.0")
        .map(|_| true)
}

/// Linux exposes children per thread rather than per process. Walk only
/// the helper's own subtree, and fail closed if an identified child cannot
/// be sampled. A second snapshot detects changes while counters were read.
fn snapshot_tree(proc: &Path, root: u32, identity: Process) -> Option<HashMap<u32, Process>> {
    let mut pending = vec![(root, None)];
    let mut processes = HashMap::new();
    let mut task_count = 0;
    while let Some((pid, parent)) = pending.pop() {
        let process = process_at(proc, pid)?;
        if parent.is_some_and(|parent| process.parent != parent)
            || (pid == root && process != identity)
        {
            return None;
        }
        if process.zombie {
            // An exited process has no live address space.
            continue;
        }
        if processes.insert(pid, process).is_some() || processes.len() > MAX_DESCENDANTS {
            return None;
        }
        let mut children = BTreeSet::new();
        for task in fs::read_dir(proc.join(pid.to_string()).join("task")).ok()? {
            let task = task.ok()?;
            let tid = task.file_name().to_str()?.parse::<u32>().ok()?;
            if tid == 0 {
                return None;
            }
            task_count += 1;
            if task_count > MAX_TASKS {
                return None;
            }
            for child in read_bounded(&task.path().join("children"))?.split_ascii_whitespace() {
                let child = child.parse::<u32>().ok()?;
                if child == 0 || child == pid {
                    return None;
                }
                children.insert(child);
                if children.len() + processes.len() + pending.len() > MAX_DESCENDANTS {
                    return None;
                }
            }
        }
        if process_at(proc, pid) != Some(process) {
            return None;
        }
        pending.extend(children.into_iter().map(|child| (child, Some(pid))));
    }
    (processes.get(&root) == Some(&identity)).then_some(processes)
}

fn sample(proc: &Path, root: u32) -> Option<BrowserMemory> {
    let root_process = process_at(proc, root).filter(|process| !process.zombie)?;
    let owner = parse_uids(&read_bounded(&proc.join(root.to_string()).join("status"))?)?;
    let processes = snapshot_tree(proc, root, root_process)?;
    let mut executables = HashMap::new();
    let mut pss = Some(0_u64);
    let mut rss = 0_u64;
    let mut content_count = 0;
    for pid in processes.keys().copied() {
        if pid == root {
            continue;
        }
        let chain = ancestors(&processes, pid, root)?;
        let path = proc.join(pid.to_string());
        if !unchanged_chain(proc, &processes, &chain) {
            // A process exited, changed parent, or its PID was recycled.
            // An incomplete estimate would misleadingly undercount memory.
            return None;
        }
        let executable = fs::read_link(path.join("exe")).ok()?;
        let content = web_content_executable(&executable)?;
        executables.insert(pid, executable.clone());
        if !unchanged_chain(proc, &processes, &chain) {
            return None;
        }
        if !content {
            continue;
        }
        content_count += 1;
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
        if fs::read_link(path.join("exe")).ok().as_ref() != Some(&executable)
            || !unchanged_chain(proc, &processes, &chain)
        {
            return None;
        }
    }
    if content_count == 0 || snapshot_tree(proc, root, root_process)? != processes {
        return None;
    }
    // Executing a new image preserves PID/start time. Recheck classified
    // images too, including non-content helpers that might have just exec'd.
    for (pid, executable) in executables {
        let chain = ancestors(&processes, pid, root)?;
        if fs::read_link(proc.join(pid.to_string()).join("exe"))
            .ok()
            .as_ref()
            != Some(&executable)
            || !unchanged_chain(proc, &processes, &chain)
        {
            return None;
        }
    }
    pss.map(BrowserMemory::PssKiB)
        .or(Some(BrowserMemory::RssKiB(rss)))
}

type Cache = Option<(Instant, Option<BrowserMemory>)>;

fn owner_at(proc: &Path, pid: u32) -> Option<[u32; 4]> {
    parse_uids(&read_bounded(&proc.join(pid.to_string()).join("status"))?)
}

/// A memory sampling authority scoped to a single direct child of this process.
/// Capture immediately after spawning the browser helper, while the caller
/// owns its Child handle. Never construct this from an IPC-supplied PID.
#[derive(Clone)]
pub struct BrowserMemorySource {
    pid: u32,
    process: Process,
    owner: [u32; 4],
    cache: Arc<Mutex<Cache>>,
}

impl BrowserMemorySource {
    pub fn for_child(pid: u32) -> Option<Self> {
        Self::capture(Path::new("/proc"), std::process::id(), pid)
    }

    fn capture(proc: &Path, parent: u32, pid: u32) -> Option<Self> {
        let process =
            process_at(proc, pid).filter(|p| !p.zombie && p.parent == parent && pid != parent)?;
        let owner = owner_at(proc, pid)?;
        if owner_at(proc, parent)? != owner || process_at(proc, pid)? != process {
            return None;
        }
        Some(Self {
            pid,
            process,
            owner,
            cache: Arc::default(),
        })
    }

    fn current(&self, proc: &Path) -> bool {
        process_at(proc, self.pid) == Some(self.process)
            && owner_at(proc, self.pid) == Some(self.owner)
    }

    /// Run on a worker. Nearby hover requests share one bounded cache;
    /// exited, reparented or replaced helpers always yield unavailable.
    pub fn sample(&self) -> Option<BrowserMemory> {
        self.sample_at(Path::new("/proc"))
    }

    fn sample_at(&self, proc: &Path) -> Option<BrowserMemory> {
        let mut cache = self.cache.lock().ok()?;
        if !self.current(proc) {
            return None;
        }
        if let Some((time, value)) = *cache
            && time.elapsed() < CACHE_TIME
        {
            return value;
        }
        let value = sample(proc, self.pid);
        if !self.current(proc) {
            return None;
        }
        *cache = Some((Instant::now(), value));
        value
    }
}

/// Sample WebKit content processes descended from the calling browser helper.
/// Does not include the host's GTK/compositor memory, network process,
/// unrelated descendants or the persistent download manager. All tabs share
/// the same aggregate because WebKitGTK does not expose an exact mapping
/// from views or profiles to renderer processes.
///
/// Call on a worker, not the GTK thread. The small cache coalesces nearby hover
/// requests; no timer or background sampling runs when there are no requests.
pub fn browser_memory() -> Option<BrowserMemory> {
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

/// Attest the live, direct WebKit network process before authorizing native
/// file output. The trusted helper must have inherited the manager's filtered
/// bus and forced local VFS before startup. Recheck for every grant, including
/// after a network process restart. This makes no claim about compromised
/// native code with arbitrary access to the desktop.
pub fn native_network_metadata_isolated() -> bool {
    let Some(bus) = std::env::var_os("DBUS_SESSION_BUS_ADDRESS") else {
        return false;
    };
    use std::os::unix::ffi::OsStrExt;
    let bus = bus.as_bytes();
    if !bus.starts_with(b"unix:path=")
        || !bus.ends_with(b"/metadata-bus")
        || std::env::var("GIO_USE_VFS").as_deref() != Ok("local")
    {
        return false;
    }
    verify_network_children(Path::new("/proc"), std::process::id(), bus)
}

fn verify_network_children(proc: &Path, parent: u32, bus: &[u8]) -> bool {
    let own = match owner_at(proc, parent) {
        Some(value) => value,
        None => return false,
    };
    let tasks = match fs::read_dir(proc.join(parent.to_string()).join("task")) {
        Ok(tasks) => tasks,
        Err(_) => return false,
    };
    let mut children = BTreeSet::new();
    for (index, task) in tasks.enumerate() {
        if index >= MAX_TASKS {
            return false;
        }
        let Ok(task) = task else {
            return false;
        };
        let Some(text) = read_bounded(&task.path().join("children")) else {
            return false;
        };
        for child in text.split_ascii_whitespace() {
            let Ok(pid) = child.parse::<u32>() else {
                return false;
            };
            children.insert(pid);
            if children.len() > MAX_DESCENDANTS {
                return false;
            }
        }
    }
    let mut networks = 0;
    for pid in children {
        let path = proc.join(pid.to_string());
        let Some(process) = process_at(proc, pid) else {
            continue;
        };
        if process.zombie || process.parent != parent {
            continue;
        }
        let Ok(exe) = fs::read_link(path.join("exe")) else {
            continue;
        };
        if exe.file_name().and_then(|v| v.to_str()) != Some("WebKitNetworkProcess") {
            continue;
        }
        if owner_at(proc, pid) != Some(own) {
            return false;
        }
        let mut data = Vec::new();
        let Ok(file) = File::open(path.join("environ")) else {
            return false;
        };
        if file.take(65_537).read_to_end(&mut data).is_err() || data.len() > 65_536 {
            return false;
        }
        let mut local = false;
        let mut filtered = false;
        for entry in data.split(|byte| *byte == 0) {
            if let Some(value) = entry.strip_prefix(b"GIO_USE_VFS=") {
                if local || value != b"local" {
                    return false;
                }
                local = true;
            }
            if let Some(value) = entry.strip_prefix(b"DBUS_SESSION_BUS_ADDRESS=") {
                if filtered || value != bus {
                    return false;
                }
                filtered = true;
            }
            if entry.starts_with(b"GIO_EXTRA_MODULES=") || entry.starts_with(b"GIO_MODULE_DIR=") {
                return false;
            }
        }
        if !local || !filtered || process_at(proc, pid) != Some(process) {
            return false;
        }
        networks += 1;
    }
    networks > 0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fake_stat(path: &Path, pid: u32, parent: u32, started: u64) {
        let middle = ["0"; 17].join(" ");
        fs::write(
            path.join("stat"),
            format!("{pid} (a process) ) S {parent} {middle} {started} 0 0"),
        )
        .unwrap();
    }

    fn fake_process(proc: &Path, pid: u32, parent: u32, rss: u64, pss: Option<u64>) {
        let path = proc.join(pid.to_string());
        fs::create_dir(&path).unwrap();
        fake_stat(&path, pid, parent, 1234);
        let tasks = path.join("task").join(pid.to_string());
        fs::create_dir_all(&tasks).unwrap();
        fs::write(tasks.join("children"), "").unwrap();
        let parent_children = proc
            .join(parent.to_string())
            .join("task")
            .join(parent.to_string())
            .join("children");
        if let Ok(previous) = fs::read_to_string(&parent_children) {
            fs::write(parent_children, format!("{previous} {pid}")).unwrap();
        }
        std::os::unix::fs::symlink("/usr/bin/unrelated", path.join("exe")).unwrap();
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

    fn executable(proc: &Path, pid: u32, target: &str) {
        let executable = proc.join(pid.to_string()).join("exe");
        fs::remove_file(&executable).unwrap();
        std::os::unix::fs::symlink(target, executable).unwrap();
    }

    fn web_process(proc: &Path, pid: u32) {
        executable(proc, pid, "/usr/libexec/webkitgtk-6.0/WebKitWebProcess");
    }

    #[test]
    fn child_memory_source_excludes_siblings_and_rejects_stale_cached_identities() {
        let dir = tempfile::tempdir().unwrap();
        let proc = dir.path();
        fake_process(proc, 5, 1, 100, None);
        fake_process(proc, 10, 5, 20, None);
        fake_process(proc, 11, 10, 40, Some(30));
        fake_process(proc, 12, 5, 50, Some(45));
        web_process(proc, 11);
        web_process(proc, 12);

        assert!(BrowserMemorySource::capture(proc, 5, 11).is_none());
        let source = BrowserMemorySource::capture(proc, 5, 10).unwrap();
        assert_eq!(source.sample_at(proc), Some(BrowserMemory::PssKiB(30)));
        fake_stat(&proc.join("10"), 10, 5, 9876);
        assert_eq!(source.clone().sample_at(proc), None);
        fake_stat(&proc.join("10"), 10, 1, 1234);
        assert_eq!(source.sample_at(proc), None);
        fake_stat(&proc.join("10"), 10, 5, 1234);
        fs::write(proc.join("10/status"), "Uid: 1001 1001 1001 1001\n").unwrap();
        assert_eq!(source.sample_at(proc), None);
        assert!(BrowserMemorySource::capture(proc, 5, 10).is_none());
    }

    #[test]
    fn aggregates_only_browser_content_processes() {
        let dir = tempfile::tempdir().unwrap();
        // The helper (10) has two renderer descendants, one behind a sandbox
        // wrapper. It also has a shared network process and a storage helper.
        // The Iced parent, sibling and unrelated renderer must not contribute.
        let proc = dir.path();
        fake_process(proc, 1, 0, 700_000, Some(600_000));
        fake_process(proc, 10, 1, 4000, Some(1000));
        fake_process(proc, 11, 10, 8000, Some(2000));
        fake_process(proc, 12, 11, 9000, Some(3000));
        fake_process(proc, 13, 10, 500, None);
        fake_process(proc, 14, 13, 12_000, Some(4000));
        fake_process(proc, 15, 10, 33_000, Some(22_000));
        fake_process(proc, 16, 10, 17_000, Some(10_000));
        fake_process(proc, 99, 1, 80_000, None);
        fake_process(proc, 100, 99, 90_000, Some(60_000));
        fake_process(proc, 101, 0, 99_000, Some(70_000));
        executable(proc, 11, "/usr/libexec/webkitgtk-6.0/WebKitNetworkProcess");
        executable(proc, 13, "/usr/bin/bwrap");
        executable(proc, 15, "/usr/libexec/webkitgtk-6.0/WebKitGPUProcess");
        executable(proc, 16, "/usr/bin/gocryptfs");
        web_process(proc, 12);
        executable(
            proc,
            14,
            "/usr/lib/x86_64-linux-gnu/webkitgtk-6.0/WebKitWebProcess",
        );
        web_process(proc, 100);
        web_process(proc, 101);
        // Only PIDs 12 and 14 are counted. Unavailable PSS on non-content
        // descendants does not force an RSS fallback.
        assert_eq!(sample(proc, 10), Some(BrowserMemory::PssKiB(7000)));
        fs::remove_file(proc.join("12/smaps_rollup")).unwrap();
        assert_eq!(sample(proc, 10), Some(BrowserMemory::RssKiB(21_000)));
        fs::remove_file(proc.join("14/status")).unwrap();
        assert_eq!(sample(proc, 10), None);
    }

    #[test]
    fn renderer_identity_must_be_verified() {
        let dir = tempfile::tempdir().unwrap();
        let proc = dir.path();
        fake_process(proc, 10, 1, 4000, Some(1000));
        fake_process(proc, 11, 10, 8000, Some(2000));
        assert_eq!(sample(proc, 10), None);
        executable(proc, 11, "/tmp/WebKitWebProcess");
        assert_eq!(sample(proc, 10), None);
        executable(
            proc,
            11,
            "/usr/libexec/webkitgtk-6.0/WebKitWebProcess (deleted)",
        );
        assert_eq!(sample(proc, 10), None);
        web_process(proc, 11);
        assert_eq!(sample(proc, 10), Some(BrowserMemory::PssKiB(2000)));
        fs::remove_file(proc.join("11/exe")).unwrap();
        assert_eq!(sample(proc, 10), None);
    }

    #[test]
    fn snapshot_validation_rejects_reparenting_and_pid_reuse() {
        let dir = tempfile::tempdir().unwrap();
        let proc = dir.path();
        fake_process(proc, 1, 0, 9000, Some(9000));
        fake_process(proc, 10, 1, 4000, Some(1000));
        fake_process(proc, 11, 10, 8000, Some(2000));
        fake_process(proc, 12, 11, 9000, Some(3000));
        web_process(proc, 12);
        let snapshot: HashMap<_, _> = [1, 10, 11, 12]
            .into_iter()
            .map(|pid| (pid, process_at(proc, pid).unwrap()))
            .collect();
        let ancestry = ancestors(&snapshot, 12, 10).unwrap();
        assert_eq!(ancestry, [12, 11, 10]);
        assert!(unchanged_chain(proc, &snapshot, &ancestry));

        // The same numeric PID no longer identifies the original web process.
        fake_stat(&proc.join("12"), 12, 11, 1235);
        assert!(!unchanged_chain(proc, &snapshot, &ancestry));

        // An intermediary reparented outside the helper also removes its
        // descendants from the trusted tree even if their PIDs are unchanged.
        fake_stat(&proc.join("12"), 12, 11, 1234);
        fake_stat(&proc.join("11"), 11, 1, 1234);
        fs::write(proc.join("10/task/10/children"), "").unwrap();
        fs::write(proc.join("1/task/1/children"), "10 11").unwrap();
        assert!(!unchanged_chain(proc, &snapshot, &ancestry));
        assert_eq!(sample(proc, 10), None);
    }

    #[test]
    fn descendants_with_unverified_user_make_the_estimate_unavailable() {
        let dir = tempfile::tempdir().unwrap();
        let proc = dir.path();
        fake_process(proc, 10, 1, 4000, Some(1000));
        fake_process(proc, 11, 10, 8000, Some(2000));
        web_process(proc, 11);
        fs::write(
            proc.join("11/status"),
            "Uid: 2000 2000 2000 2000\nVmRSS: 8000 kB\n",
        )
        .unwrap();
        assert_eq!(sample(proc, 10), None);
    }

    #[test]
    fn all_threads_are_examined_and_missing_children_fail_closed() {
        let dir = tempfile::tempdir().unwrap();
        let proc = dir.path();
        fake_process(proc, 10, 1, 4000, Some(1000));
        fake_process(proc, 11, 10, 8000, Some(2000));
        web_process(proc, 11);
        // A browser worker thread, rather than its group leader, launched the
        // renderer. A missing process stat must not become a reported zero.
        fs::write(proc.join("10/task/10/children"), "").unwrap();
        fs::create_dir(proc.join("10/task/20")).unwrap();
        fs::write(proc.join("10/task/20/children"), "11").unwrap();
        assert_eq!(sample(proc, 10), Some(BrowserMemory::PssKiB(2000)));
        fs::write(proc.join("10/task/20/children"), "11 12").unwrap();
        assert_eq!(sample(proc, 10), None);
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
