use super::fetch::fetch;
use super::*;
use reqwest::blocking::Client;
use std::{fs, io::Write, path::PathBuf, time::Duration};

// Synthetic source data; never redistribute actual upstream uAssets lists.
fn refresh_fixture(source: &Source, previous: &ListState) -> ListState {
    if !previous.is_missing(source) {
        return previous.clone();
    }
    let mut state = previous.clone();
    state.body = format!("! Title: {}\n! Expires: 1 day\n", source.title);
    for i in 0..110 {
        state.body.push_str(&format!("||ad-{i}.fixture.test^\n"));
    }
    state
}

#[test]
fn regional_refresh_follows_language_and_expiry() {
    let root = tempfile::tempdir().unwrap();
    let mut catalog = FilterCatalog::load(root.path(), FilterLanguage::English);
    let mut titles = Vec::new();
    let update = catalog
        .prepare_with(100, false, |source, previous| {
            titles.push(source.title);
            Ok(refresh_fixture(source, previous))
        })
        .unwrap()
        .unwrap();
    assert_eq!(
        titles,
        [
            "EasyList",
            "EasyPrivacy",
            "uBlock filters",
            "uBlock filters – Badware risks",
            "uBlock filters – Privacy",
            "uBlock filters – Unbreak",
            "uBlock filters – Quick fixes"
        ]
    );
    assert!(update.rules().is_some());
    catalog.commit_verified(update).unwrap();

    let reload = FilterCatalog::load(root.path(), FilterLanguage::Spanish);
    titles.clear();
    let update = reload
        .prepare_with(101, false, |source, previous| {
            titles.push(source.title);
            Ok(refresh_fixture(source, previous))
        })
        .unwrap()
        .unwrap();
    assert_eq!(titles, ["EasyList Spanish"]);
    assert!(update.rules().is_none());
}

#[test]
fn twelve_hour_check_survives_restarts_without_recompiling_unchanged_rules() {
    let root = tempfile::tempdir().unwrap();
    let start = 100;
    let interval = FilterCatalog::REFRESH_INTERVAL.as_secs();
    let mut catalog = FilterCatalog::load(root.path(), FilterLanguage::English);
    let first = catalog
        .prepare_with(start, false, |source, state| {
            Ok(refresh_fixture(source, state))
        })
        .unwrap()
        .unwrap();
    catalog.commit_verified(first).unwrap();
    let mut reload = FilterCatalog::load(root.path(), FilterLanguage::English);
    let delay = |catalog: &FilterCatalog, now| refresh_delay(catalog.language, &catalog.lists, now);
    assert_eq!(delay(&reload, start + 1), Duration::from_secs(interval - 1));
    assert!(
        reload
            .prepare_with(start + interval - 1, false, |_, _| panic!(
                "premature request"
            ))
            .unwrap()
            .is_none()
    );
    let mut checks = 0;
    let update = reload
        .prepare_with(start + interval, false, |_, prev| {
            checks += 1;
            Ok(prev.clone())
        })
        .unwrap()
        .unwrap();
    assert_eq!(checks, 7);
    assert!(update.rules().is_none());
    reload.commit_verified(update).unwrap();
    let reopened = FilterCatalog::load(root.path(), FilterLanguage::English);
    assert_eq!(
        delay(&reopened, start + interval),
        FilterCatalog::REFRESH_INTERVAL
    );
}

#[test]
fn invalid_refresh_does_not_replace_cached_lists() {
    let root = tempfile::tempdir().unwrap();
    let mut catalog = FilterCatalog::load(root.path(), FilterLanguage::English);
    let update = catalog
        .prepare_with(1, true, |source, previous| {
            Ok(refresh_fixture(source, previous))
        })
        .unwrap()
        .unwrap();
    catalog.commit_verified(update).unwrap();
    let good = fs::read(&catalog.path).unwrap();
    let error = catalog.prepare_with(2, true, |_, previous| {
        let mut bad = previous.clone();
        bad.body = "<html>Service unavailable</html>".to_owned();
        Ok(bad)
    });
    assert!(matches!(error, Err(UpdateError::InvalidList(_))));
    assert_eq!(fs::read(&catalog.path).unwrap(), good);
}
#[test]
fn independently_loaded_catalogs_cannot_overwrite_each_others_refresh() {
    let root = tempfile::tempdir().unwrap();
    let mut first = FilterCatalog::load(root.path(), FilterLanguage::Spanish);
    let mut stale = FilterCatalog::load(root.path(), FilterLanguage::English);
    let update = |catalog: &FilterCatalog| {
        catalog
            .prepare_with(7, true, |source, previous| {
                Ok(refresh_fixture(source, previous))
            })
            .unwrap()
            .unwrap()
    };
    let older = update(&stale);
    first.commit_verified(update(&first)).unwrap();
    assert!(matches!(
        stale.commit_verified(older),
        Err(UpdateError::Stale)
    ));
    let restored = FilterCatalog::load(root.path(), FilterLanguage::Spanish);
    assert!(
        restored
            .lists
            .iter()
            .all(|state| state.checked_at == Some(7))
    );
}

#[test]
fn unusable_subscription_is_not_masked_by_other_valid_lists() {
    let source = &SOURCES[0];
    let mut body = format!("[Adblock Plus 2.0]\n! Title: {}\n", source.title);
    for i in 0..150 {
        body.push_str(&format!("||{i}.example^$redirect=noop.js\n"));
    }
    assert!(matches!(
        source.validate(&body),
        Err(UpdateError::InvalidList(_))
    ));
}

#[test]
fn conditional_fetch_preserves_body_and_sends_no_browser_credentials() {
    use std::{
        io::{BufRead, BufReader},
        net::TcpListener,
        thread,
    };
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let source = Source {
        url: Box::leak(
            format!("http://{}/public.txt", listener.local_addr().unwrap()).into_boxed_str(),
        ),
        ..SOURCES[0]
    };
    let worker = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut reader = BufReader::new(&stream);
        let mut headers = String::new();
        for _ in 0..64 {
            let mut line = String::new();
            if reader.read_line(&mut line).unwrap() == 0 || line == "\r\n" {
                break;
            }
            headers.push_str(&line);
        }
        let headers = headers.to_ascii_lowercase();
        assert!(headers.contains("if-none-match: \"known\""));
        assert!(headers.contains("if-modified-since: mon, 21 dec 2026 00:00:00 gmt"));
        assert!(!headers.contains("\r\ncookie:"));
        assert!(!headers.contains("\r\nauthorization:"));
        write!(
            stream,
            "HTTP/1.1 304 Not Modified\r\nConnection: close\r\n\r\n"
        )
        .unwrap();
    });
    let mut previous = ListState::bundled(&source);
    previous.etag = Some("\"known\"".to_owned());
    previous.modified = Some("Mon, 21 Dec 2026 00:00:00 GMT".to_owned());
    // Only the test client permits loopback HTTP; production requires HTTPS.
    let client = Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(3))
        .build()
        .unwrap();
    let refreshed = fetch(&client, &source, &previous).unwrap();
    assert_eq!(refreshed.body, previous.body);
    assert_eq!(refreshed.etag, previous.etag);
    worker.join().unwrap();
}
#[test]
fn unprocessed_conditionals_do_not_replace_verified_lists() {
    let source = &SOURCES[0];
    let mut body = source.bundled.unwrap().to_owned();
    body.push_str("\n!#if env_example\n||ads.example^\n!#endif\n");
    assert!(matches!(
        source.validate(&body),
        Err(UpdateError::InvalidList("EasyList"))
    ));
}

#[test]
fn migrate_legacy_snapshot_without_losing_verified_baseline_or_faking_remote_entries() {
    let root = tempfile::tempdir().unwrap();
    let mut legacy = SOURCES[..sources::BUNDLED_SOURCE_COUNT]
        .iter()
        .map(ListState::bundled)
        .collect::<Vec<_>>();
    legacy[0].etag = Some("verified-easylist".to_owned());
    legacy[0].checked_at = Some(110);
    fs::write(
        root.path().join("subscriptions-v1.json"),
        serde_json::to_vec(&legacy).unwrap(),
    )
    .unwrap();
    let mut catalog = FilterCatalog::load(root.path(), FilterLanguage::English);
    assert_eq!(catalog.lists[0].etag.as_deref(), Some("verified-easylist"));
    assert_eq!(catalog.lists[0].checked_at, Some(110));
    assert!(
        SOURCES
            .iter()
            .zip(&catalog.lists)
            .skip(sources::BUNDLED_SOURCE_COUNT)
            .all(|(source, state)| state.is_missing(source) && state.due(source, 200))
    );
    let baseline = catalog.initial_rules().unwrap();
    assert_eq!(
        baseline.converted_count(),
        BlockingRules::bundled(FilterLanguage::English)
            .unwrap()
            .converted_count()
    );
    let update = catalog
        .prepare_with(200, false, |source, previous| {
            Ok(refresh_fixture(source, previous))
        })
        .unwrap()
        .unwrap();
    assert!(update.rules().is_some());
    catalog.commit_verified(update).unwrap();
    let reload = FilterCatalog::load(root.path(), FilterLanguage::English);
    assert_eq!(reload.lists[0].etag.as_deref(), Some("verified-easylist"));
    assert!(
        SOURCES
            .iter()
            .zip(&reload.lists)
            .skip(sources::BUNDLED_SOURCE_COUNT)
            .all(|(source, state)| !state.is_missing(source) && state.checked_at == Some(200))
    );
}

#[test]
fn optional_remote_failure_preserves_previous_data_and_does_not_block_other_refreshes() {
    let root = tempfile::tempdir().unwrap();
    let mut catalog = FilterCatalog::load(root.path(), FilterLanguage::English);
    let update = catalog
        .prepare_with(100, true, |source, previous| {
            if source.title == "uBlock filters – Quick fixes" {
                return Err(UpdateError::InvalidList(source.title));
            }
            Ok(refresh_fixture(source, previous))
        })
        .unwrap()
        .unwrap();
    catalog.commit_verified(update).unwrap();
    let reload = FilterCatalog::load(root.path(), FilterLanguage::English);
    assert_eq!(reload.lists[0].checked_at, Some(100));
    assert!(reload.lists[7].is_missing(&SOURCES[7]));
    assert!(reload.lists[7].due(&SOURCES[7], 101));
    let mut reload = reload;
    let update = reload
        .prepare_with(101, false, |source, previous| {
            Ok(refresh_fixture(source, previous))
        })
        .unwrap()
        .unwrap();
    reload.commit_verified(update).unwrap();
    let mut reload = FilterCatalog::load(root.path(), FilterLanguage::English);
    let known_good = reload.lists[7].body.clone();
    let update = reload
        .prepare_with(102, true, |source, previous| {
            if source.title == "uBlock filters – Quick fixes" {
                let mut invalid = previous.clone();
                invalid.body = "<html>Invalid source</html>".to_owned();
                return Ok(invalid);
            }
            Ok(refresh_fixture(source, previous))
        })
        .unwrap()
        .unwrap();
    reload.commit_verified(update).unwrap();
    let reload = FilterCatalog::load(root.path(), FilterLanguage::English);
    assert_eq!(reload.lists[7].body, known_good);
    assert_eq!(reload.lists[7].checked_at, Some(101));
    assert_eq!(reload.lists[0].checked_at, Some(102));
}

#[test]
fn failed_baseline_source_retains_previous_data_while_remote_sources_refresh() {
    let root = tempfile::tempdir().unwrap();
    let mut catalog = FilterCatalog::load(root.path(), FilterLanguage::English);
    let initial_easylist = catalog.lists[0].body.clone();
    let update = catalog
        .prepare_with(100, true, |source, previous| {
            if source.title == "EasyList" {
                return Err(UpdateError::InvalidList(source.title));
            }
            Ok(refresh_fixture(source, previous))
        })
        .unwrap()
        .unwrap();
    assert!(update.rules().is_some());
    catalog.commit_verified(update).unwrap();
    let catalog = FilterCatalog::load(root.path(), FilterLanguage::English);
    assert_eq!(catalog.lists[0].body, initial_easylist);
    assert!(catalog.lists[0].checked_at.is_none());
    assert_eq!(catalog.lists[1].checked_at, Some(100));
    assert!(
        SOURCES
            .iter()
            .zip(&catalog.lists)
            .skip(sources::BUNDLED_SOURCE_COUNT)
            .all(|(source, state)| !state.is_missing(source) && state.checked_at == Some(100))
    );
    let snapshot = fs::read(&catalog.path).unwrap();
    let failed = catalog.prepare_with(200, true, |source, _| {
        Err(UpdateError::InvalidList(source.title))
    });
    assert!(matches!(failed, Err(UpdateError::InvalidList("EasyList"))));
    assert_eq!(fs::read(&catalog.path).unwrap(), snapshot);
}

#[test]
fn compiler_resolves_remote_directives_and_does_not_execute_scriptlets() {
    let source = &SOURCES[3];
    let mut state = refresh_fixture(source, &ListState::bundled(source));
    state.body.push_str("!#if cap_html_filtering\n||wrong.fixture.test^\n!#else\n||right.fixture.test^\n!#endif\n!#if new_unknown_capability\n||unknown-true.fixture.test^\n!#else\n||unknown-false.fixture.test^\n!#endif\nfixture.test##+js(set, example, false)\n");
    source.validate(&state.body).unwrap();
    let processed = source.body_for_compile(&state.body).unwrap();
    let compiled = BlockingRules::compile([processed.as_ref()]).unwrap();
    let json = String::from_utf8_lossy(&compiled.native_parts()[0]);
    assert!(json.contains("right"));
    assert!(!json.contains("wrong") && !json.contains("unknown") && !json.contains("+js"));
    state.body.push_str("!#include arbitrary.txt\n");
    assert!(source.validate(&state.body).is_err());
}

/// Optional, offline check of caller-supplied official public snapshots. No
/// upstream lists are embedded in this repository, and no network is touched.
#[test]
#[ignore = "requires RADIANCE_UBO_SNAPSHOT_DIR with official downloaded list snapshots"]
fn current_official_ubo_snapshot_converts() {
    let dir =
        PathBuf::from(std::env::var_os("RADIANCE_UBO_SNAPSHOT_DIR").expect("snapshot directory"));
    let root = tempfile::tempdir().unwrap();
    let catalog = FilterCatalog::load(root.path(), FilterLanguage::Spanish);
    let update = catalog
        .prepare_with(100, true, |source, previous| {
            let Some(filename) = source
                .url
                .rsplit('/')
                .next()
                .and_then(|name| name.strip_suffix(".min.txt"))
            else {
                return Ok(previous.clone());
            };
            let mut next = previous.clone();
            next.body = fs::read_to_string(dir.join(format!("{filename}.txt"))).unwrap();
            source.validate(&next.body).unwrap();
            Ok(next)
        })
        .unwrap()
        .unwrap();
    assert!(
        SOURCES
            .iter()
            .zip(&update.lists)
            .skip(sources::BUNDLED_SOURCE_COUNT)
            .all(|(source, state)| !state.is_missing(source))
    );
    let compiled = update.rules().expect("candidate containing uBlock lists");
    println!(
        "aggregate native rules: {}, converted source rules: {}, native partitions: {}",
        compiled.native_rule_count(),
        compiled.converted_count(),
        compiled.native_parts().len()
    );
    // Optional handoff to the native private-display smoke test. The caller
    // supplies a fresh path in a temporary directory; never overwrite a file.
    if let Some(path) = std::env::var_os("RADIANCE_UBO_NATIVE_DIR") {
        let path = PathBuf::from(path);
        fs::create_dir(&path).unwrap();
        for (index, part) in compiled.native_parts().iter().enumerate() {
            fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(path.join(format!("{index:02}.json")))
                .unwrap()
                .write_all(part)
                .unwrap();
        }
    }
}

#[test]
fn installed_content_key_ignores_metadata_but_detects_other_catalog_publication() {
    let root = tempfile::tempdir().unwrap();
    let first = FilterCatalog::load(root.path(), FilterLanguage::English);
    assert!(!first.has_snapshot());
    let installed = first.content_key();
    assert_eq!(
        installed,
        FilterCatalog::bundled_content_key(FilterLanguage::English)
    );
    let mut other = FilterCatalog::load(root.path(), FilterLanguage::English);
    let update = other
        .prepare_with(100, true, |source, previous| {
            Ok(refresh_fixture(source, previous))
        })
        .unwrap()
        .unwrap();
    let changed = update.content_key();
    assert_ne!(changed, installed);
    assert!(update.rules().is_some());
    other.commit_verified(update).unwrap();
    let mut reloaded = FilterCatalog::load(root.path(), FilterLanguage::English);
    assert!(reloaded.has_snapshot());
    assert_eq!(reloaded.content_key(), changed);
    assert_ne!(reloaded.content_key(), first.content_key());
    let metadata_only = reloaded
        .prepare_with(101, true, |_, previous| {
            let mut state = previous.clone();
            state.etag = Some("metadata-only".into());
            Ok(state)
        })
        .unwrap()
        .unwrap();
    assert_eq!(metadata_only.content_key(), changed);
    assert!(metadata_only.rules().is_none());
    reloaded.commit_verified(metadata_only).unwrap();
    assert_eq!(
        FilterCatalog::load(root.path(), FilterLanguage::English).content_key(),
        changed
    );
    assert_ne!(
        FilterCatalog::load(root.path(), FilterLanguage::Spanish).content_key(),
        changed
    );
}

#[test]
fn cancellation_stops_before_the_next_source_and_does_not_publish() {
    let root = tempfile::tempdir().unwrap();
    let catalog = FilterCatalog::load(root.path(), FilterLanguage::Spanish);
    let cancelled = std::cell::Cell::new(false);
    let requests = std::cell::Cell::new(0);
    let result = catalog.prepare_with_cancel(
        100,
        true,
        || cancelled.get(),
        |source, previous| {
            requests.set(requests.get() + 1);
            cancelled.set(true);
            Ok(refresh_fixture(source, previous))
        },
    );
    assert!(matches!(result, Err(UpdateError::Cancelled)));
    assert_eq!(requests.get(), 1);
    assert!(!root.path().join("subscriptions-v1.json").exists());
}

#[test]
fn source_validation_rejects_a_single_oversized_line_before_conversion() {
    let source = &SOURCES[3];
    let baseline = ListState::bundled(source);
    let mut state = refresh_fixture(source, &baseline);
    state.body.push_str("||");
    state
        .body
        .push_str(&"a".repeat(crate::blocking::rules::MAX_LINE_BYTES));
    state.body.push('^');
    assert!(matches!(
        source.validate(&state.body),
        Err(UpdateError::InvalidList(_))
    ));
}

#[test]
fn incomplete_cache_recovery_cannot_cover_a_more_complete_live_filter() {
    let root = tempfile::tempdir().unwrap();
    let catalog = FilterCatalog::load(root.path(), FilterLanguage::Spanish);
    let baseline = catalog.coverage();
    let all = catalog
        .prepare_with(100, true, |source, previous| {
            Ok(refresh_fixture(source, previous))
        })
        .unwrap()
        .unwrap();
    assert!(all.coverage().covers(baseline));
    assert!(!baseline.covers(all.coverage()));
    let partial = catalog
        .prepare_with(100, true, |source, previous| {
            if source.title == "uBlock filters" {
                Ok(refresh_fixture(source, previous))
            } else if previous.is_missing(source) {
                Err(UpdateError::InvalidList(source.title))
            } else {
                Ok(previous.clone())
            }
        })
        .unwrap()
        .unwrap();
    assert!(partial.coverage().covers(baseline));
    assert!(!partial.coverage().covers(all.coverage()));
}
