//! Editable examples generated directly from built-in presentation resources.
use crate::{
    i18n::{LanguageId, LocaleResource, MAX_LOCALE_BYTES},
    theme::{Appearance, MAX_THEME_BYTES, ThemeId, ThemeResource},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::OnceLock,
};

pub const ENGLISH: &str = include_str!("../locales/en.toml");
pub const DARK: &str = include_str!("../themes/dark.toml");
pub const LIGHT: &str = include_str!("../themes/light.toml");
pub const README: &str = include_str!("../customization.md");

const INVENTORY: &str = "# radiance-example-schema-v1 ";
const SEEN: &str = "# radiance-example-seen-v1 ";
const INVENTORY_END: &str = " :end";
const OFFERED: &str = " # radiance-schema-offered-v1";
const INTRO: &str =
    "# New Radiance options (commented; copy to the root before [meta] to override).";
const MAX_KEYS: usize = 2048;
// Independent of the number of releases: one contiguous batch of comments
// needs at most one prefix parse. Interleaved user edits have a finite budget.
const MAX_PREFIX_PARSE_BYTES: usize = 4 * MAX_LOCALE_BYTES;
const MAX_KEY_BYTES: usize = 128;

#[derive(Clone, Copy, Debug)]
pub enum Example {
    English,
    Dark,
    Light,
}

impl Example {
    pub fn at(relative: &str) -> Option<Self> {
        match relative {
            "locales/custom-en.toml" => Some(Self::English),
            "themes/custom-dark.toml" => Some(Self::Dark),
            "themes/custom-light.toml" => Some(Self::Light),
            _ => None,
        }
    }

    fn id(self) -> &'static str {
        match self {
            Self::English => "custom-en",
            Self::Dark => "custom-dark",
            Self::Light => "custom-light",
        }
    }

    fn builtin(self) -> &'static str {
        match self {
            Self::English => ENGLISH,
            Self::Dark => DARK,
            Self::Light => LIGHT,
        }
    }

    pub fn limit(self) -> usize {
        match self {
            Self::English => MAX_LOCALE_BYTES,
            Self::Dark | Self::Light => MAX_THEME_BYTES,
        }
    }

    /// Exact pre-updater shipped bytes, identified by length and SHA-256.
    /// Only this one-time adoption needs a historical seed; managed examples
    /// then evolve by key inventory independently of application versions.
    pub fn prior_seed(self) -> (usize, &'static str) {
        match self {
            Self::English => (
                38656,
                "364e727f90641b2d4fa5a82dee4be38199128985c45339d6faaa370cd09fea1b",
            ),
            Self::Dark => (
                388,
                "ae0604433c22772e480c9f84cae39c576a46dac121fe80e67ad0c3df6641291a",
            ),
            Self::Light => (
                391,
                "a438d93c22c6da7f18274c415609e033ab2ea0420ffc93e7e888bc4f09f707dd",
            ),
        }
    }

    pub fn seed(self) -> String {
        let meta = match self {
            Self::English => {
                "[meta]\nname = \"Custom English\"\ngroup_separator = \",\"\ndecimal_separator = \".\"\nhistory_date_pattern = \"%y-%m-%d %H:%M\"\n"
            }
            Self::Dark => "[meta]\nname = \"Custom Dark\"\nbase = \"dark\"\n",
            Self::Light => "[meta]\nname = \"Custom Light\"\nbase = \"light\"\n",
        };
        format!("{}\n{meta}", self.builtin().trim_end())
    }

    fn valid(self, source: &str) -> bool {
        match self {
            Self::English => LocaleResource::parse_custom(
                LanguageId::parse(self.id()).expect("example language id"),
                source,
            )
            .is_ok(),
            Self::Dark | Self::Light => ThemeResource::parse_custom_with_base(
                ThemeId::parse(self.id()).expect("example theme id"),
                source,
                if matches!(self, Self::Dark) {
                    Appearance::Dark
                } else {
                    Appearance::Light
                },
            )
            .is_ok(),
        }
    }

    fn schema(self) -> &'static BTreeMap<String, String> {
        static EN: OnceLock<BTreeMap<String, String>> = OnceLock::new();
        static DARK: OnceLock<BTreeMap<String, String>> = OnceLock::new();
        static LIGHT: OnceLock<BTreeMap<String, String>> = OnceLock::new();
        let cache = match self {
            Self::English => &EN,
            Self::Dark => &DARK,
            Self::Light => &LIGHT,
        };
        cache.get_or_init(|| {
            let entries = table(self.builtin()).expect("valid built-in example");
            assert!(entries.len() <= MAX_KEYS);
            entries
                .into_iter()
                .map(|(key, value)| {
                    assert!(valid_key(&key));
                    let value = assignment(&key, &value).expect("valid built-in value");
                    (key, value)
                })
                .collect()
        })
    }

    fn marker(self, offered: &BTreeSet<&str>) -> String {
        let keys = offered.iter().copied().collect::<Vec<_>>().join(" ");
        format!("\n{INVENTORY}{} {keys}{INVENTORY_END}\n", self.id())
    }

    pub fn generated(self) -> String {
        let mut source = self.seed();
        let schema = self.schema();
        source.push_str(&self.marker(&schema.keys().map(String::as_str).collect()));
        assert!(self.valid(&source));
        source
    }

    /// Explicit opt-in for an edited legacy example at its fixed path.
    /// All currently missing options are advertised once; existing values
    /// and formatting are preserved. Complete but invalid management records
    /// are not replaced, and interrupted comment-only records can be retried.
    pub fn adopt_existing(self, source: &str) -> Option<String> {
        if !self.valid(source)
            || inventory(self.id(), source).is_some()
            || source.lines().any(|line| {
                (line.starts_with(INVENTORY) || line.starts_with(SEEN))
                    && line.ends_with(INVENTORY_END)
            })
        {
            return None;
        }
        self.additions(source, || Some(source.len()))
    }

    /// Plan a comment-only update. The caller must independently establish
    /// any legacy seed prefix by exact content identity. No filesystem I/O
    /// or runtime override is performed here.
    pub fn additions(
        self,
        source: &str,
        legacy_prefix: impl FnOnce() -> Option<usize>,
    ) -> Option<String> {
        if source.len() > self.limit() {
            return None;
        }
        let previous = inventory(self.id(), source);
        // Unmanaged files need no TOML parsing; managed files need no legacy
        // seed construction or hashing.
        let legacy = if previous.is_none() {
            Some(source.get(..legacy_prefix()?)?)
        } else {
            None
        };
        let schema = self.schema();
        if previous
            .as_ref()
            .is_some_and(|offered| schema.keys().all(|key| offered.contains(key)))
        {
            return None;
        }
        let document = toml::from_str::<toml::Table>(source).ok()?;
        let mut suffix = String::new();
        let mut inventory = if let Some(offered) = previous {
            offered
        } else {
            let prefix = legacy?;
            let legacy = table(prefix)?;
            if legacy.len() > MAX_KEYS || legacy.keys().any(|key| !valid_key(key)) {
                return None;
            }
            let previously_offered = legacy.keys().map(String::as_str).collect::<BTreeSet<_>>();
            // A legacy seed is complete. Resume an interrupted initial marker
            // by accepting only the exact prefix of that marker, not arbitrary edits.
            let marker = self.marker(&previously_offered);
            if !marker.starts_with(source.get(prefix.len()..)?) {
                return None;
            }
            suffix.push_str(&marker[source.len() - prefix.len()..]);
            legacy.into_iter().map(|(key, _)| key).collect()
        };

        let mut offered = inventory.clone();
        // Recover complete entries after an interruption before the batch's
        // inventory stamp. A record without its full suffix never counts.
        let mut offset = 0;
        let mut comments = CommentContext::default();
        for raw in source.split_inclusive('\n') {
            let line = raw.trim_end_matches(['\r', '\n']);
            if let Some(body) = line
                .strip_prefix("# ")
                .and_then(|line| line.strip_suffix(OFFERED))
                && let Some((key, value)) = body.split_once(" = ")
                && schema.contains_key(key)
                && !offered.contains(key)
                && table(&format!("{key} = {value}")).is_some()
                && comments.at(source, offset)?
            {
                offered.insert(key.to_owned());
            }
            offset += raw.len();
        }

        let mut updates = String::new();
        let mut seen = Vec::new();
        for (key, value) in schema {
            if !offered.contains(key) && !document.contains_key(key) {
                updates.push_str(&format!("# {value}{OFFERED}\n"));
            }
            if inventory.insert(key.clone()) {
                seen.push(key.as_str());
            }
        }
        if !updates.is_empty() {
            suffix.push_str(&format!("\n{INTRO}\n{updates}"));
        }
        if inventory.len() > MAX_KEYS {
            return None;
        }
        if !seen.is_empty() {
            suffix.push_str(&format!(
                "\n{SEEN}{} {}{INVENTORY_END}\n",
                self.id(),
                seen.join(" ")
            ));
        }
        if suffix.is_empty() {
            return None;
        }
        // Assert the entire proposal is ASCII (torn writes leave valid UTF-8),
        // keeps all active values, and produces a valid presentation resource.
        assert!(suffix.is_ascii());
        let candidate = format!("{source}{suffix}");
        if candidate.len() > self.limit()
            || toml::from_str::<toml::Table>(&candidate).ok()? != document
            || !self.valid(&candidate)
        {
            return None;
        }
        Some(suffix)
    }
}

fn valid_key(key: &str) -> bool {
    key.len() <= MAX_KEY_BYTES
        && key.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
        && key
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
        && key != "meta"
}

fn table(source: &str) -> Option<toml::Table> {
    let mut values = toml::from_str::<toml::Table>(source).ok()?;
    values.remove("meta");
    Some(values)
}

#[derive(Default)]
struct CommentContext {
    last_valid: Option<usize>,
    parsed_bytes: usize,
}

impl CommentContext {
    /// A valid TOML prefix followed only by blank or comment lines is still
    /// at document level, not inside a multiline string or array.
    fn at(&mut self, source: &str, offset: usize) -> Option<bool> {
        if self.last_valid.is_some_and(|last| {
            source[last..offset].lines().all(|line| {
                let line = line.trim_start_matches([' ', '\t']);
                line.is_empty() || line.starts_with('#')
            })
        }) {
            self.last_valid = Some(offset);
            return Some(true);
        }
        self.parsed_bytes = self.parsed_bytes.checked_add(offset)?;
        if self.parsed_bytes > MAX_PREFIX_PARSE_BYTES {
            return None;
        }
        let valid = table(&source[..offset]).is_some();
        if valid {
            self.last_valid = Some(offset);
        }
        Some(valid)
    }
}

fn inventory(id: &str, source: &str) -> Option<BTreeSet<String>> {
    let mut offset = 0;
    let mut result = None::<BTreeSet<String>>;
    let mut comments = CommentContext::default();
    for raw in source.split_inclusive('\n') {
        let line = raw.trim_end_matches(['\r', '\n']);
        let record = |prefix| {
            line.strip_prefix(prefix)
                .and_then(|line| line.strip_suffix(INVENTORY_END))
                .and_then(|line| line.strip_prefix(id))
                .and_then(|line| line.strip_prefix(' '))
        };
        if let Some((initial, keys)) = record(INVENTORY)
            .map(|keys| (true, keys))
            .or_else(|| record(SEEN).map(|keys| (false, keys)))
        {
            // This must be a TOML comment, never text within a multiline string.
            if !comments.at(source, offset)? {
                offset += raw.len();
                continue;
            }
            if initial == result.is_some() {
                return None;
            }
            let keys: BTreeSet<_> = if keys.is_empty() {
                BTreeSet::new()
            } else {
                keys.split(' ').collect()
            };
            if keys.len() > MAX_KEYS || keys.iter().any(|key| !valid_key(key)) {
                return None;
            }
            let inventory = result.get_or_insert_with(BTreeSet::new);
            inventory.extend(keys.into_iter().map(str::to_owned));
            if inventory.len() > MAX_KEYS {
                return None;
            }
        }
        offset += raw.len();
    }
    result
}

fn assignment(key: &str, value: &toml::Value) -> Option<String> {
    let literal = match value {
        toml::Value::String(value) => quote(value),
        toml::Value::Array(values) => {
            let items = values
                .iter()
                .map(|value| value.as_str().map(quote))
                .collect::<Option<Vec<_>>>()?;
            format!("[{}]", items.join(", "))
        }
        _ => return None,
    };
    Some(format!("{key} = {literal}"))
}

/// Produce a single ASCII TOML assignment even for multiline or Unicode
/// defaults; every byte of an interrupted append will remain in a comment.
fn quote(value: &str) -> String {
    use std::fmt::Write as _;
    let mut out = String::from("\"");
    for character in value.chars() {
        match character {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            ' '..='~' => out.push(character),
            character => {
                let code = character as u32;
                if code <= 0xffff {
                    write!(&mut out, "\\u{code:04X}").expect("string write");
                } else {
                    write!(&mut out, "\\U{code:08X}").expect("string write");
                }
            }
        }
    }
    out.push('"');
    out
}

/// A relative path and a renderer for an editable example.
pub type Template = (&'static str, fn() -> String);

/// The exporter can check each destination before constructing its contents.
pub const TEMPLATES: [Template; 4] = [
    ("locales/custom-en.toml", || Example::English.generated()),
    ("themes/custom-dark.toml", || Example::Dark.generated()),
    ("themes/custom-light.toml", || Example::Light.generated()),
    ("README.md", || README.to_owned()),
];

pub fn files() -> [(&'static str, String); 4] {
    TEMPLATES.map(|(path, render)| (path, render()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn updates_only_new_fields_and_never_reactivate_removed_overrides() {
        let example = Example::Dark;
        // Previous schema had all roles except selected_hover, warning,
        // and error. The user intentionally removed panel, a known role.
        let keys = example.schema();
        let old = keys
            .keys()
            .map(String::as_str)
            .filter(|key| !matches!(*key, "selected_hover" | "warning" | "error"))
            .collect();
        let source = format!(
            "background = \"#202020\" # author comment\nwarning = \"#123456\"\n[meta]\nname = \"Mine\"\nbase = \"dark\"\n{}",
            example.marker(&old)
        );
        let suffix = example.additions(&source, || None).unwrap();
        assert!(suffix.contains("# selected_hover = "));
        assert!(suffix.contains("# error = "));
        assert!(!suffix.contains("# panel = "));
        assert!(!suffix.contains("# warning = "));
        assert!(suffix.contains("error selected_hover warning :end"));
        let updated = format!("{source}{suffix}");
        assert_eq!(
            toml::from_str::<toml::Table>(&source).unwrap(),
            toml::from_str::<toml::Table>(&updated).unwrap()
        );
        assert!(example.additions(&updated, || None).is_none());

        // Removing a new hint or a newly supplied key is also intentional.
        let removed = updated
            .lines()
            .filter(|line| {
                !line.starts_with("# error = ")
                    && !line.starts_with("# selected_hover = ")
                    && !line.starts_with("warning = ")
            })
            .collect::<Vec<_>>()
            .join("\n");
        assert!(example.additions(&removed, || None).is_none());
    }

    #[test]
    fn interrupted_comment_batch_recovers_without_duplicate_complete_entries() {
        let example = Example::Dark;
        let schema = example.schema();
        let previous = schema
            .keys()
            .map(String::as_str)
            .filter(|key| !matches!(*key, "selected_hover" | "warning" | "error"))
            .collect();
        let source = format!(
            "[meta]\nname = \"Mine\"\nbase = \"dark\"\n{}",
            example.marker(&previous)
        );
        let suffix = example.additions(&source, || None).unwrap();
        // Every byte of the generated batch, including partial Unicode
        // escape sequences in comments, keeps the original document parseable.
        let original = toml::from_str::<toml::Table>(&source).unwrap();
        for end in 0..suffix.len() {
            let interrupted = format!("{source}{}", &suffix[..end]);
            assert_eq!(
                toml::from_str::<toml::Table>(&interrupted).unwrap(),
                original
            );
            let recovered = match example.additions(&interrupted, || None) {
                Some(tail) => format!("{interrupted}{tail}"),
                None => interrupted,
            };
            assert!(example.additions(&recovered, || None).is_none(), "{end}");
            for key in ["selected_hover", "warning", "error"] {
                assert_eq!(
                    recovered
                        .lines()
                        .filter(|line| {
                            line.starts_with(&format!("# {key} = ")) && line.ends_with(OFFERED)
                        })
                        .count(),
                    1,
                    "partial write at byte {end}, key {key}"
                );
            }
        }
    }

    #[test]
    fn syntax_is_ascii_and_values_round_trip() {
        let value = toml::Value::Array(vec![
            toml::Value::String("quotes: \" backslash: \\ line\n🎶\r\t".into()),
            toml::Value::String("é # ;".into()),
        ]);
        let line = assignment("choices", &value).unwrap();
        assert!(line.is_ascii());
        assert_eq!(table(&line).unwrap().get("choices"), Some(&value));
    }

    #[test]
    fn edited_example_requires_explicit_adoption_and_keeps_inheritance() {
        let example = Example::Dark;
        let source = "# My theme\n[meta]\nname = \"A sparse theme\"\nbase = \"dark\"\n";
        assert!(example.additions(source, || None).is_none());
        let update = example.adopt_existing(source).unwrap();
        assert!(update.contains("# background = "));
        let complete = format!("{source}{update}");
        assert_eq!(
            toml::from_str::<toml::Table>(source).unwrap(),
            toml::from_str::<toml::Table>(&complete).unwrap()
        );
        assert!(example.additions(&complete, || None).is_none());
        assert!(example.adopt_existing(&complete).is_none());
    }

    #[test]
    fn long_managed_history_remains_updatable_without_probing_legacy_seeds() {
        let example = Example::Dark;
        let mut source = example.marker(&BTreeSet::new());
        for index in 0..260 {
            source.push_str(&format!("{SEEN}custom-dark old_{index}{INVENTORY_END}\n"));
        }
        let suffix = example.additions(&source, || panic!("managed")).unwrap();
        assert!(suffix.contains("# background = "));
        source.push_str(&suffix);
        assert!(example.additions(&source, || panic!("managed")).is_none());
    }

    #[test]
    fn managed_crlf_comments_preserve_inventory_and_interrupted_offers() {
        let example = Example::Dark;
        let source = format!(
            "[meta]\nname = \"Mine\"\n{}# background = \"#001122\"{OFFERED}\n",
            example.marker(&BTreeSet::from(["panel"]))
        )
        .replace('\n', "\r\n");
        let tail = example.additions(&source, || panic!("managed")).unwrap();
        assert!(!tail.contains("# panel = "));
        assert!(!tail.contains("# background = "));
        assert!(tail.contains("# error = "));
        assert!(
            example
                .additions(&format!("{source}{tail}"), || panic!("managed"))
                .is_none()
        );
    }

    #[test]
    fn cached_comment_context_is_revoked_after_active_multiline_content() {
        let example = Example::English;
        let suffix = format!("{SEEN}custom-en warning{INVENTORY_END}\n");
        let source = format!(
            "{}queue = \"\"\"\n{suffix}\"\"\"\n",
            example.marker(&BTreeSet::new())
        );
        assert!(inventory(example.id(), &source).unwrap().is_empty());
    }

    #[test]
    fn marker_text_in_a_multiline_translation_is_not_provenance() {
        let example = Example::English;
        let source = format!("queue = \"\"\"\n{INVENTORY}custom-en queue{INVENTORY_END}\n\"\"\"\n");
        assert!(example.additions(&source, || None).is_none());
    }

    #[test]
    fn legacy_adoption_resumes_a_torn_marker_and_rejects_unknown_edits() {
        let example = Example::Light;
        let seed = example.seed();
        assert!(example.additions(&seed, || None).is_none());
        let marker = example.additions(&seed, || Some(seed.len())).unwrap();
        assert_eq!(format!("{seed}{marker}"), example.generated());
        for end in 0..marker.len() {
            let partial = format!("{seed}{}", &marker[..end]);
            let recovered = match example.additions(&partial, || Some(seed.len())) {
                Some(tail) => format!("{partial}{tail}"),
                None => partial,
            };
            assert!(example.additions(&recovered, || None).is_none());
            assert!(inventory(example.id(), &recovered).is_some());
            assert_eq!(table(&recovered), table(&seed));
        }
        let edited = format!("{seed}# user comment\n");
        assert!(example.additions(&edited, || Some(seed.len())).is_none());
        let invalid = format!("{seed}\ninvalid line");
        assert!(example.additions(&invalid, || Some(seed.len())).is_none());
    }
}
