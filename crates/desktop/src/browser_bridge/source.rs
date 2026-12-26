//! Private accessibility source discovery; never serializes native content.
use serde::{Deserialize, Serialize};

/// Generation-bound request. The helper consumes request IDs at most once.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceQuery {
    pub host: u64,
    pub request: u64,
    pub tab: u64,
    pub frame: u64,
    pub revision: u64,
}
impl SourceQuery {
    pub fn valid(self) -> bool {
        [self.host, self.request, self.tab, self.frame, self.revision]
            .into_iter()
            .all(|n| n != 0 && n != u64::MAX)
    }
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceDocument {
    pub document: u64,
    pub token: String,
    /// Actual GTK WebView bounds in its private toplevel logical coordinates.
    pub bounds: [f32; 4],
}
impl SourceDocument {
    pub fn valid(&self) -> bool {
        let [x, y, w, h] = self.bounds;
        self.document != 0
            && self.document != u64::MAX
            && self
                .token
                .strip_prefix("radiance-web-source-")
                .is_some_and(|suffix| {
                    suffix.len() == 32 && suffix.bytes().all(|b| b.is_ascii_hexdigit())
                })
            && self.bounds.into_iter().all(f32::is_finite)
            && x >= 0.
            && y >= 0.
            && w > 0.
            && h > 0.
            && x + w <= 8192.
            && y + h <= 8192.
    }
}
impl std::fmt::Debug for SourceDocument {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SourceDocument([private])")
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceReply {
    pub query: SourceQuery,
    pub revision: u64,
    pub document: Option<SourceDocument>,
}
impl SourceReply {
    pub fn valid(&self) -> bool {
        self.query.valid()
            && self.revision != 0
            && self
                .document
                .as_ref()
                .is_none_or(|d| self.revision == self.query.revision && d.valid())
    }
}
