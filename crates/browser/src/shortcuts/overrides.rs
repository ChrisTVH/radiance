//! Sparse, identity-based shortcut overrides, independent of action order.
use super::{
    ShortcutAction, ShortcutSet,
    bindings::{DEFAULTS, FIELD_LIMIT, normalize_binding},
    chord::normalize_chord,
};
use std::collections::{BTreeMap, BTreeSet};

const HEADER: &str = "radiance-browser-shortcuts:1";
const MAX_ENTRIES: usize = 128;
const MAX_ID_BYTES: usize = 64;

// The only positional formats ever published. Keep these identities and the
// defaults of their original layouts fixed as the current action list evolves.
const LEGACY: [(&str, &str); 21] = [
    ("new-tab", "Ctrl+T"),
    ("close-tab", "Ctrl+W"),
    ("next-tab", "Ctrl+Tab, Ctrl+PageDown"),
    ("previous-tab", "Ctrl+Shift+Tab, Ctrl+PageUp"),
    ("tab-1", "Ctrl+1"),
    ("tab-2", "Ctrl+2"),
    ("tab-3", "Ctrl+3"),
    ("tab-4", "Ctrl+4"),
    ("tab-5", "Ctrl+5"),
    ("tab-6", "Ctrl+6"),
    ("tab-7", "Ctrl+7"),
    ("tab-8", "Ctrl+8"),
    ("last-tab", "Ctrl+9"),
    ("focus-address", "Ctrl+L, Alt+D"),
    ("reload", "Ctrl+R, F5"),
    ("back", "Alt+Left"),
    ("forward", "Alt+Right"),
    ("expand", "F11"),
    ("zoom-in", "Ctrl++, Ctrl+="),
    ("zoom-out", "Ctrl+-"),
    ("zoom-reset", "Ctrl+0"),
];

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ShortcutOverrides(BTreeMap<String, String>);

impl ShortcutOverrides {
    /// Default placeholder for older preference layouts that require a
    /// positional field even when no customization was ever saved.
    pub fn legacy_defaults_record() -> String {
        LEGACY[..18]
            .iter()
            .map(|(_, value)| *value)
            .collect::<Vec<_>>()
            .join("|")
    }

    /// Decode a historical positional record without assigning old slots
    /// according to the current enum, or inventing explicit values for additions.
    pub fn from_legacy(raw: &str) -> Option<Self> {
        if raw.len() >= LEGACY.len() * (FIELD_LIMIT + 1) {
            return None;
        }
        let fields = raw.split('|');
        if !matches!(fields.clone().count(), 18 | 21) {
            return None;
        }
        let mut overrides = BTreeMap::new();
        let mut used = BTreeSet::new();
        for (field, (id, default)) in fields.zip(LEGACY) {
            let value = normalize_binding(field)?;
            for chord in aliases(&value) {
                if !used.insert(chord.to_owned()) {
                    return None;
                }
            }
            if value != default {
                overrides.insert(id.to_owned(), value);
            }
        }
        Some(Self(overrides))
    }

    /// Keep unknown, bounded IDs and values verbatim. Old binaries must not
    /// erase actions introduced by a newer version when editing known bindings.
    pub fn parse(raw: &str) -> Option<Self> {
        const MAX_BYTES: usize = HEADER.len() + 1 + MAX_ENTRIES * (MAX_ID_BYTES + FIELD_LIMIT + 2);
        if raw.len() > MAX_BYTES || !raw.ends_with('\n') || raw.contains('\r') {
            return None;
        }
        let mut lines = raw.lines();
        if lines.next()? != HEADER {
            return None;
        }
        let mut overrides = BTreeMap::new();
        for line in lines {
            let (id, field) = line.split_once('=')?;
            if !valid_id(id)
                || field.len() > FIELD_LIMIT
                || field.chars().any(char::is_control)
                || overrides.len() >= MAX_ENTRIES
            {
                return None;
            }
            let value = if ShortcutAction::from_id(id).is_some() {
                normalize_binding(field)?
            } else {
                field.to_owned()
            };
            if overrides.insert(id.to_owned(), value).is_some() {
                return None;
            }
        }
        let overrides = Self(overrides);
        overrides.resolve()?;
        Some(overrides)
    }

    /// Report explicit stored choices independently of the current defaults.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn render(&self) -> String {
        use std::fmt::Write;
        let mut result = format!("{HEADER}\n");
        for (id, value) in &self.0 {
            writeln!(result, "{id}={value}").expect("writing to String is infallible");
        }
        result
    }

    /// Explicit bindings (including empty values) take precedence. Current
    /// defaults consume only still-free aliases; a suppressed default is not
    /// persisted as a deliberate choice to disable that action.
    pub fn resolve(&self) -> Option<ShortcutSet> {
        let mut used = BTreeSet::new();
        let mut bindings = std::array::from_fn(|_| String::new());
        for action in ShortcutAction::ALL {
            if let Some(value) = self.0.get(action.id()) {
                for chord in aliases(value) {
                    if !used.insert(chord.to_owned()) {
                        return None;
                    }
                }
                bindings[action.index()].clone_from(value);
            }
        }
        for action in ShortcutAction::ALL {
            if !self.0.contains_key(action.id()) {
                bindings[action.index()] = aliases(DEFAULTS[action.index()])
                    .filter(|chord| used.insert((*chord).to_owned()))
                    .collect::<Vec<_>>()
                    .join(", ");
            }
        }
        Some(ShortcutSet { bindings })
    }

    /// Apply only changes made in the editor. An explicit reset relinquishes
    /// ownership of all known defaults, but never discards future action IDs.
    pub fn edited(
        &self,
        draft: &ShortcutSet,
        reset: bool,
        explicitly_disabled: &[ShortcutAction],
    ) -> Option<Self> {
        let mut updated = self.clone();
        let baseline = if reset {
            updated
                .0
                .retain(|id, _| ShortcutAction::from_id(id).is_none());
            ShortcutSet::default()
        } else {
            self.resolve()?
        };
        // A newer action may already own a chord in the current grammar.
        // Keep its opaque value intact rather than introducing a conflict
        // that would invalidate the record when the newer binary loads it.
        let reserved: BTreeSet<_> = updated
            .0
            .iter()
            .filter(|(id, _)| ShortcutAction::from_id(id).is_none())
            .flat_map(|(_, value)| value.split(','))
            .filter_map(normalize_chord)
            .collect();
        for action in ShortcutAction::ALL {
            let next = draft.binding(action);
            if next.is_empty() && explicitly_disabled.contains(&action) {
                updated.0.insert(action.id().to_owned(), String::new());
            } else if next == baseline.binding(action) {
                continue;
            } else if next == DEFAULTS[action.index()] {
                updated.0.remove(action.id());
            } else {
                if aliases(next).any(|chord| reserved.contains(chord)) {
                    return None;
                }
                updated.0.insert(action.id().to_owned(), next.to_owned());
            }
        }
        if updated.0.len() > MAX_ENTRIES {
            return None;
        }
        updated.resolve()?;
        Some(updated)
    }
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_ID_BYTES
        && id.as_bytes()[0].is_ascii_lowercase()
        && id
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

fn aliases(value: &str) -> impl Iterator<Item = &str> {
    value.split(", ").filter(|chord| !chord.is_empty())
}
