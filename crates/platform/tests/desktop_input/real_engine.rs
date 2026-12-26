//! Opt-in diagnostic: genuine IBus engine signals through outer Wayland v3.
//! This is a fixture adapter, not a stock desktop input-method integration.
use super::{Seat, Session, WAIT, history_field, open_browser, page};
use radiance_platform::offscreen::ImeInput;
use rustix::process::{Pid, Signal, WaitIdOptions, kill_process_group, waitid};
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    os::unix::{fs::DirBuilderExt, process::CommandExt},
    process::{Child, ChildStdin, Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

const MAX_LINE: u64 = 16_384;

struct Engine {
    name: &'static str,
    child: Child,
    input: ChildStdin,
    lines: mpsc::Receiver<Result<String, String>>,
    reader: Option<thread::JoinHandle<()>>,
    root: tempfile::TempDir,
}

#[derive(Debug)]
struct Batch {
    preedit: String,
    cursor: usize,
    commit: Option<String>,
    changed: bool,
    raw: bool,
}

impl Engine {
    fn start(name: &'static str) -> Self {
        let root = tempfile::Builder::new()
            .prefix("radiance-engine-v3-")
            .tempdir_in("/tmp")
            .unwrap();
        for name in ["home", "config", "runtime", "cache", "data", "state"] {
            fs::DirBuilder::new()
                .mode(0o700)
                .create(root.path().join(name))
                .unwrap();
        }
        let bus = root.path().join("private-bus.conf");
        fs::write(
            &bus,
            include_bytes!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../tools/data/browser-fixtures/private-browser-bus.conf"
            )),
        )
        .unwrap();
        let script = root.path().join("engine-adapter.py");
        fs::write(&script, include_bytes!("engine-adapter.py")).unwrap();
        let log = fs::File::create(root.path().join("engine.stderr")).unwrap();
        let mut child = Command::new("dbus-run-session")
            .env_clear()
            .env("RADIANCE_MATRIX_ENGINE", name)
            .env("PATH", "/usr/bin:/bin")
            .env("LANG", "C.UTF-8")
            .env("LC_ALL", "C.UTF-8")
            .env("HOME", root.path().join("home"))
            .env("XDG_CONFIG_HOME", root.path().join("config"))
            .env("XDG_RUNTIME_DIR", root.path().join("runtime"))
            .env("XDG_CACHE_HOME", root.path().join("cache"))
            .env("XDG_DATA_HOME", root.path().join("data"))
            .env("XDG_STATE_HOME", root.path().join("state"))
            .env("GSETTINGS_BACKEND", "keyfile")
            .env("RADIANCE_REAL_ENGINE_ROOT", root.path())
            .env(
                "IBUS_ADDRESS",
                format!("unix:path={}", root.path().join("runtime/ibus").display()),
            )
            .env(
                "DBUS_SYSTEM_BUS_ADDRESS",
                format!("unix:path={}", root.path().join("no-system-bus").display()),
            )
            .arg(format!("--config-file={}", bus.display()))
            .args(["--", "/usr/bin/python3"])
            .arg(script)
            .current_dir(root.path())
            .process_group(0)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(log)
            .spawn()
            .expect("private IBus engine diagnostic");
        let input = child.stdin.take().unwrap();
        let output = child.stdout.take().unwrap();
        let (sender, lines) = mpsc::sync_channel(4);
        let reader = thread::spawn(move || {
            let mut reader = BufReader::new(output);
            loop {
                let mut line = Vec::new();
                match reader
                    .by_ref()
                    .take(MAX_LINE + 1)
                    .read_until(b'\n', &mut line)
                {
                    Ok(0) => break,
                    Ok(_) if line.len() as u64 > MAX_LINE || line.last() != Some(&b'\n') => {
                        let _ = sender.try_send(Err("oversized/unterminated engine reply".into()));
                        break;
                    }
                    Ok(_) => {
                        line.pop();
                        if sender
                            .try_send(
                                String::from_utf8(line).map_err(|_| "non-UTF8 engine reply".into()),
                            )
                            .is_err()
                        {
                            break;
                        }
                    }
                    Err(e) => {
                        let _ = sender.try_send(Err(format!("engine reply: {e}")));
                        break;
                    }
                }
            }
        });
        let engine = Self {
            name,
            child,
            input,
            lines,
            reader: Some(reader),
            root,
        };
        assert_eq!(
            engine.reply(Duration::from_secs(30)),
            format!("READY\tIBus {name}")
        );
        engine
    }

    fn reply(&self, timeout: Duration) -> String {
        self.lines
            .recv_timeout(timeout)
            .expect("actual IBus reply before deadline")
            .expect("bounded UTF8 IBus reply")
    }

    fn send(&mut self, command: &str) {
        writeln!(self.input, "{command}").unwrap();
        self.input.flush().unwrap();
    }

    fn focus(&mut self) {
        self.send("FOCUS");
        assert_eq!(self.reply(WAIT), "OK");
    }

    fn blur(&mut self) {
        self.send("BLUR");
        assert_eq!(self.reply(WAIT), "OK");
    }

    fn key(&mut self, keyval: u32, code: u32) -> Batch {
        self.send(&format!("KEY {keyval} {code}"));
        let response = self.reply(WAIT);
        let fields: Vec<_> = response.split('\t').collect();
        let ["B", handled, raw, changed, preedit, cursor, commit] = fields.as_slice() else {
            panic!("invalid engine batch");
        };
        let boolean = |s: &str| match s {
            "0" => false,
            "1" => true,
            _ => panic!("invalid engine bool"),
        };
        let _handled = boolean(handled);
        let preedit = decode_hex(preedit);
        let cursor = cursor.parse::<usize>().expect("UTF-8 engine cursor");
        assert!(preedit.is_char_boundary(cursor));
        Batch {
            preedit,
            cursor,
            commit: (*commit != "-").then(|| decode_hex(commit)),
            changed: boolean(changed),
            raw: boolean(raw),
        }
    }

    fn finish(mut self) {
        self.send("QUIT");
        // Retain the child leader unreaped until Drop signals its group.
        let deadline = Instant::now() + WAIT;
        loop {
            if let Some(status) = waitid(
                rustix::process::WaitId::Pid(Pid::from_child(&self.child)),
                WaitIdOptions::EXITED | WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT,
            )
            .unwrap()
            {
                assert_eq!(
                    status.exit_status(),
                    Some(0),
                    "actual engine session exits cleanly"
                );
                break;
            }
            assert!(Instant::now() < deadline, "engine session exit deadline");
            thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        let _ = kill_process_group(Pid::from_child(&self.child), Signal::KILL);
        let _ = self.child.wait();
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
        // Only synthetic motor diagnostics; retain on test failure and optionally
        // alongside existing fixture captures. Never read user engine logs.
        let log = self.root.path().join("engine.stderr");
        if thread::panicking() {
            eprintln!("{}", fs::read_to_string(&log).unwrap_or_default());
        }
        if let Some(out) = std::env::var_os("RADIANCE_INPUT_SMOKE_CAPTURE_DIR") {
            let _ = fs::copy(
                log,
                std::path::PathBuf::from(out).join("real-engine.stderr"),
            );
        }
    }
}

fn decode_hex(s: &str) -> String {
    assert!(s.len() <= 8000 && s.len().is_multiple_of(2) && s.is_ascii());
    let bytes = (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).expect("engine hex"))
        .collect::<Vec<_>>();
    let text = String::from_utf8(bytes).expect("actual engine UTF-8 text");
    assert!(!text.contains('\0'));
    text
}

impl Batch {
    fn deliver(self, seat: &Seat, generation: u64, raw_code: u32) {
        // The only source of text is the real motor's callback transcript.
        if self.changed {
            seat.compose(
                generation,
                ImeInput::Batch {
                    authority: None, // test OUTER compositor, not browser grant
                    selection: (!self.preedit.is_empty()).then_some((self.cursor, self.cursor)),
                    preedit: self.preedit,
                    commit: self.commit,
                },
            );
        } else {
            assert!(self.commit.is_none());
        }
        // A normal key not consumed by IBus can follow its batch exactly once.
        if self.raw {
            seat.key(raw_code);
        }
    }
}

fn real_composition(engine: &mut Engine, seat: &Seat, generation: u64) {
    engine.focus();
    let matrix = engine.name;
    if matrix != "hangul" {
        let (keys, expected): (&[(u32, u32)], &str) = match matrix {
            "anthy" => (&[(107, 37), (97, 30), (0xff0d, 28)], "か"),
            "libpinyin" => (
                &[
                    (110, 49),
                    (105, 23),
                    (104, 35),
                    (97, 30),
                    (111, 24),
                    (32, 57),
                ],
                "你好",
            ),
            _ => panic!("unapproved engine"),
        };
        let mut saw_preedit = false;
        let mut committed = String::new();
        for &(keysym, code) in keys {
            let batch = engine.key(keysym, code);
            assert!(!batch.raw);
            saw_preedit |= !batch.preedit.is_empty();
            if let Some(part) = &batch.commit {
                committed.push_str(part);
            }
            batch.deliver(seat, generation, code);
        }
        assert!(saw_preedit);
        assert_eq!(committed, expected);
        seat.copy(expected);
        engine.blur();
        return;
    }
    let first = engine.key(u32::from('g'), 34);
    assert_eq!(first.preedit, "ㅎ");
    assert!(first.changed && !first.raw && first.commit.is_none());
    first.deliver(seat, generation, 34);
    let cancel = engine.key(0xff08, 14);
    assert!(cancel.changed && cancel.preedit.is_empty() && cancel.commit.is_none() && !cancel.raw);
    cancel.deliver(seat, generation, 14);
    let mut last = String::new();
    for (letter, code) in [
        ('g', 34),
        ('k', 37),
        ('s', 31),
        ('r', 19),
        ('m', 50),
        ('f', 33),
    ] {
        let batch = engine.key(u32::from(letter), code);
        assert!(batch.changed && batch.commit.is_none() && !batch.raw);
        last.clone_from(&batch.preedit);
        batch.deliver(seat, generation, code);
    }
    assert_eq!(last, "한글");
    let done = engine.key(u32::from(' '), 57);
    assert_eq!(done.commit.as_deref(), Some("한글"));
    assert!(done.changed && done.preedit.is_empty());
    let raw = done.raw;
    done.deliver(seat, generation, 57);
    // The native clipboard readback is the same evidence used by existing
    // external-seat tests. If the clipboard prototype disables export,
    // this test must not claim success by replacing the missing assertion.
    seat.copy(if raw { "한글 " } else { "한글" });
    engine.blur();
}

#[test]
#[ignore = "actual IBus engine signals via a test-only outer v3 adapter; private engine daemon required"]
fn real_ibus_engine_signals_reach_iced_gtk_and_webkit() {
    verify_engine("hangul");
}
#[test]
#[ignore = "requires installed IBus Anthy; private test-only outer v3 adapter"]
fn anthy_signals_reach_iced_gtk_and_webkit() {
    verify_engine("anthy");
}
#[test]
#[ignore = "requires installed IBus libpinyin; private test-only outer v3 adapter"]
fn libpinyin_signals_reach_iced_gtk_and_webkit() {
    verify_engine("libpinyin");
}
fn verify_engine(name: &'static str) {
    let mut engine = Engine::start(name);
    let session = Session::start();
    let seat = &session.seat;
    let (history, toolbar_y) = seat.wait("Iced history", history_field);
    let history_generation = seat.focus_field(history);
    real_composition(&mut engine, seat, history_generation);
    seat.key(14);
    println!("PASS actual motor -> outer v3 -> Iced (fixture adapter)");

    let home = open_browser(seat, toolbar_y);
    let home_generation = super::focus_home(seat, home);
    assert_ne!(history_generation, home_generation);
    real_composition(&mut engine, seat, home_generation);
    println!("PASS actual motor -> outer v3 -> GTK (fixture adapter)");

    let (url, server) = page::serve();
    seat.paste(&url);
    seat.copy(&url); // Never submit an unverified URL.
    seat.key(28);
    let field = seat.wait("WebKit local fixture", |frame| frame.marker([255, 0, 255]));
    server.join().unwrap();
    let web_generation = seat.focus_field(field);
    assert_ne!(home_generation, web_generation);
    real_composition(&mut engine, seat, web_generation);
    println!("PASS actual motor -> outer v3 -> WebKit (fixture adapter)");
    session.quit();
    engine.finish();
}
