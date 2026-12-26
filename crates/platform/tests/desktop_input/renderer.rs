//! Select the renderers exercised by the isolated desktop fixture.
use std::{ffi::OsStr, fs, io::Write, os::unix::fs::OpenOptionsExt, path::Path, process::Command};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Mode {
    Software,
    Gpu,
    Vulkan,
    Unavailable,
}

impl Mode {
    pub(super) fn selected() -> Self {
        let value = std::env::var_os("RADIANCE_INPUT_SMOKE_MODE");
        let mode = match value.as_deref().and_then(OsStr::to_str) {
            None if value.is_none() => Self::Software,
            Some("software") => Self::Software,
            Some("gpu") => Self::Gpu,
            Some("gpu-vulkan") => Self::Vulkan,
            Some("gpu-unavailable") => Self::Unavailable,
            _ => panic!("invalid RADIANCE_INPUT_SMOKE_MODE"),
        };
        assert!(
            mode == Self::Software || cfg!(feature = "offscreen-gpu"),
            "GPU input smoke requires the offscreen-gpu test feature"
        );
        mode
    }

    pub(super) fn vulkan(self) -> bool {
        self == Self::Vulkan
    }

    pub(super) fn prepare(self, profile: &Path, command: &mut Command) {
        if matches!(self, Self::Software | Self::Vulkan) {
            // This record exercises the same persisted preference as Settings.
            // The desktop preference tests validate the shared record.
            let mut record = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(profile.join("categories"))
                .unwrap();
            let source = include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../tools/data/browser-fixtures/browser-gpu-preferences"
            ));
            let mut fields: Vec<_> = source.lines().collect();
            // GPU mode also tests the fresh default; software must explicitly
            // disable it. Vulkan exercises a saved hardware preference.
            assert_eq!((fields[0], fields[5]), ("22", "1"));
            if self == Self::Software {
                fields[5] = "0";
            }
            writeln!(record, "{}", fields.join("\n")).unwrap();
        }
        if self == Self::Unavailable {
            // GLVND's process-local loader selection intentionally exposes no
            // vendor to the child. Do not alter the real device or system
            // configuration. The fallback itself must render with software.
            command.env(
                "__EGL_VENDOR_LIBRARY_FILENAMES",
                profile.join("nonexistent-egl-vendor.json"),
            );
        }
    }

    pub(super) fn verify(self, diagnostics: &str, profile: &Path, browser_sessions: usize) {
        let init = "Radiance: initializing GPU browser compositor.";
        let hardware = "Radiance: GPU browser compositor initialized.";
        let software = "Radiance: software browser compositor initialized.";
        let fallback = "Radiance: GPU browser failed; falling back to software rendering.";
        let count = |message| diagnostics.matches(message).count();
        let before = |first, next| match (diagnostics.find(first), diagnostics.find(next)) {
            (Some(first), Some(next)) => first < next,
            _ => false,
        };
        match self {
            Self::Software => {
                assert_eq!(count(init), 0, "{diagnostics}");
                assert_eq!(count(hardware), 0, "{diagnostics}");
                assert_eq!(count(fallback), 0, "{diagnostics}");
                assert_eq!(count(software), browser_sessions, "{diagnostics}");
                let record = fs::read_to_string(profile.join("categories")).unwrap();
                let mut fields = record.lines();
                assert_eq!(fields.next(), Some("22"));
                assert_eq!(fields.nth(4), Some("0"));
            }
            Self::Gpu | Self::Vulkan => {
                assert_eq!(count(init), 1, "{diagnostics}");
                assert_eq!(count(hardware), 1, "{diagnostics}");
                assert_eq!(count(software), 0, "{diagnostics}");
                assert_eq!(count(fallback), 0, "{diagnostics}");
                assert!(before(init, hardware), "{diagnostics}");
            }
            Self::Unavailable => {
                assert_eq!(count(init), 1, "{diagnostics}");
                assert_eq!(count(hardware), 0, "{diagnostics}");
                assert_eq!(count(fallback), 1, "{diagnostics}");
                assert_eq!(count(software), browser_sessions, "{diagnostics}");
                assert!(
                    before(init, fallback) && before(fallback, software),
                    "{diagnostics}"
                );
                // Fallback is process-local, not a silent change to the saved
                // choice. A subsequent desktop process can try hardware again.
                match fs::read_to_string(profile.join("categories")) {
                    Ok(record) => {
                        let mut fields = record.lines();
                        let version = fields.next().unwrap().parse::<u8>().unwrap();
                        assert!((1..=22).contains(&version));
                        if version == 22 {
                            assert_eq!(fields.nth(4), Some("1"));
                        }
                    }
                    Err(error) => assert_eq!(error.kind(), std::io::ErrorKind::NotFound),
                }
            }
        }
        println!("PASS browser renderer selection: {self:?}");
    }
}
