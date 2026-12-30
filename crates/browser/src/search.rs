//! Supported search providers and single-value query encoding.
use serde::{Deserialize, Serialize};
use std::fmt::Write;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SearchEngine {
    #[default]
    Startpage,
    DuckDuckGo,
    Brave,
    Google,
    Bing,
}

impl SearchEngine {
    pub const ALL: [Self; 5] = [
        Self::Startpage,
        Self::DuckDuckGo,
        Self::Brave,
        Self::Google,
        Self::Bing,
    ];

    pub const fn id(self) -> &'static str {
        match self {
            Self::Startpage => "startpage",
            Self::DuckDuckGo => "duckduckgo",
            Self::Brave => "brave",
            Self::Google => "google",
            Self::Bing => "bing",
        }
    }

    pub fn parse(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|engine| engine.id() == id)
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::Startpage => "Startpage",
            Self::DuckDuckGo => "DuckDuckGo",
            Self::Brave => "Brave Search",
            Self::Google => "Google",
            Self::Bing => "Bing",
        }
    }

    /// The caller must classify the input as search text first. A fixed HTTPS
    /// endpoint and encoding exactly one query value prevent parameter injection.
    pub fn search_url(self, query: &str) -> String {
        let prefix = match self {
            Self::Startpage => "https://www.startpage.com/sp/search?query=",
            Self::DuckDuckGo => "https://duckduckgo.com/?q=",
            Self::Brave => "https://search.brave.com/search?q=",
            Self::Google => "https://www.google.com/search?q=",
            Self::Bing => "https://www.bing.com/search?q=",
        };
        let mut url = String::from(prefix);
        for byte in query.bytes() {
            if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
                url.push(char::from(byte));
            } else {
                write!(url, "%{byte:02X}").expect("string formatting cannot fail");
            }
        }
        url
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_engines_encode_one_query_and_have_stable_ids() {
        let encoded = "C%2B%2B%20%26%20q%3D1%232%25%20%C3%A1%20~";
        for (engine, prefix) in SearchEngine::ALL.into_iter().zip([
            "https://www.startpage.com/sp/search?query=",
            "https://duckduckgo.com/?q=",
            "https://search.brave.com/search?q=",
            "https://www.google.com/search?q=",
            "https://www.bing.com/search?q=",
        ]) {
            assert_eq!(
                engine.search_url("C++ & q=1#2% á ~"),
                format!("{prefix}{encoded}")
            );
            assert_eq!(SearchEngine::parse(engine.id()), Some(engine));
            assert_eq!(
                serde_json::to_string(&engine).unwrap(),
                format!("\"{}\"", engine.id())
            );
            assert_eq!(
                serde_json::from_str::<SearchEngine>(&format!("\"{}\"", engine.id())).unwrap(),
                engine
            );
        }
        assert_eq!(SearchEngine::default(), SearchEngine::Startpage);
        assert_eq!(SearchEngine::parse("unknown"), None);
        assert_eq!(SearchEngine::parse("https://untrusted.example"), None);
    }
}
