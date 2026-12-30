use super::{memory::idle_eligible, navigation::address};
use radiance_browser::SearchEngine;
use std::time::Duration;
#[test]
fn memory_saver_respects_timeout_and_never_discards_active_or_interacted_tabs() {
    for minutes in [3, 10, 30] {
        let threshold = Duration::from_secs(minutes * 60);
        assert!(!idle_eligible(
            false,
            false,
            threshold - Duration::from_secs(1),
            threshold
        ));
        assert!(idle_eligible(false, false, threshold, threshold));
        assert!(!idle_eligible(true, false, threshold, threshold));
        assert!(!idle_eligible(false, true, threshold, threshold));
    }
}

#[test]
fn web_addresses_do_not_submit_searches_or_external_protocols() {
    for (input, expected) in [
        ("example.org/p?a=b", "https://example.org/p?a=b"),
        ("localhost:8080/", "https://localhost:8080/"),
        ("127.0.0.1:4321/", "https://127.0.0.1:4321/"),
        ("[::1]:4321/", "https://[::1]:4321/"),
        ("bücher.example", "https://bücher.example"),
        (
            "https://example.org/a?sig=A%2F%3D",
            "https://example.org/a?sig=A%2F%3D",
        ),
        ("about:blank", "about:blank"),
        ("HTTP://example.org/", "HTTP://example.org/"),
    ] {
        for engine in SearchEngine::ALL {
            assert_eq!(address(input, engine).as_deref(), Some(expected), "{input}");
        }
    }
    for bad in [
        "",
        "   ",
        "javascript:alert(1)",
        "file:///tmp/local",
        "ftp://example.org/file",
        "custom.example://host",
        "data:text/plain,hi",
        "mailto:test@example.org",
        "https:invalid-address",
        "user:password@example.org/path",
        "./private.txt",
        "/tmp/local",
        "foo\nbar",
    ] {
        for engine in SearchEngine::ALL {
            assert!(address(bad, engine).is_none(), "{bad}");
        }
    }
}

#[test]
fn plain_text_searches_use_startpage_with_one_encoded_query() {
    for (input, encoded) in [
        ("radiance", "radiance"),
        ("  find something  ", "find%20something"),
        ("qué es ámbar", "qu%C3%A9%20es%20%C3%A1mbar"),
        ("C++ & q=1#2%", "C%2B%2B%20%26%20q%3D1%232%25"),
    ] {
        assert_eq!(
            address(input, SearchEngine::default()).unwrap(),
            format!("https://www.startpage.com/sp/search?query={encoded}")
        );
    }
}

#[test]
fn provider_selection_affects_text_searches_only() {
    for engine in SearchEngine::ALL {
        let expected = engine.search_url("C++ & qué?");
        assert_eq!(
            address("  C++ & qué?  ", engine).as_deref(),
            Some(expected.as_str())
        );
    }
}
