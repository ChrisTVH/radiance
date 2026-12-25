use super::*;
use std::path::PathBuf;

fn test_entry(transfer: Download, path: Option<PathBuf>) -> Entry {
    Entry {
        transfer,
        name: "example.zip".into(),
        category: Category::Archive,
        description: "preserve the history row".into(),
        path,
        retained: None,
        telemetry: Telemetry::default(),
        single_attempt: false,
        category_override: None,
    }
}

mod adding;
mod browser;
mod history;
mod notifications;
mod recovery;
mod settings;
mod transfers;
