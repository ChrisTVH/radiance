//! Complete validated maps of browser actions to logical key combinations.
use super::{
    ShortcutAction,
    chord::{make_chord, normalize_chord},
};

pub(super) const DEFAULTS: [&str; ShortcutAction::ALL.len()] = [
    "Ctrl+T",
    "Ctrl+W",
    "Ctrl+Tab, Ctrl+PageDown",
    "Ctrl+Shift+Tab, Ctrl+PageUp",
    "Ctrl+1",
    "Ctrl+2",
    "Ctrl+3",
    "Ctrl+4",
    "Ctrl+5",
    "Ctrl+6",
    "Ctrl+7",
    "Ctrl+8",
    "Ctrl+9",
    "Ctrl+L, Alt+D",
    "Ctrl+R, F5",
    "Alt+Left",
    "Alt+Right",
    "F11",
    "Ctrl++, Ctrl+=",
    "Ctrl+-",
    "Ctrl+0",
];
pub(super) const FIELD_LIMIT: usize = 96;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShortcutSet {
    pub(super) bindings: [String; ShortcutAction::ALL.len()],
}

impl Default for ShortcutSet {
    fn default() -> Self {
        Self {
            bindings: DEFAULTS.map(str::to_owned),
        }
    }
}

impl ShortcutSet {
    pub fn binding(&self, action: ShortcutAction) -> &str {
        &self.bindings[action.index()]
    }

    pub fn draft(&self) -> Vec<String> {
        self.bindings.to_vec()
    }

    /// All actions are edited atomically. Empty entries disable an action.
    /// Invalid, ambiguous, duplicate and reserved chords are never installed.
    pub fn from_draft<T: AsRef<str>>(draft: impl IntoIterator<Item = T>) -> Option<Self> {
        let mut draft = draft.into_iter();
        let mut seen = std::collections::BTreeSet::new();
        let mut bindings = std::array::from_fn(|_| String::new());
        for binding in &mut bindings {
            let field = draft.next()?;
            *binding = normalize_binding(field.as_ref())?;
            for chord in binding.split(", ").filter(|chord| !chord.is_empty()) {
                if !seen.insert(chord.to_owned()) {
                    return None;
                }
            }
        }
        draft.next().is_none().then_some(Self { bindings })
    }

    /// Preserve older customized maps; new actions acquire only unused default
    /// chords. The complete map is validated exactly as a settings draft.
    pub fn from_stored(raw: &str) -> Option<Self> {
        super::ShortcutOverrides::from_legacy(raw)?.resolve()
    }

    pub fn is_default(&self) -> bool {
        self.bindings == DEFAULTS
    }

    /// Match a logical key with the exact modifier state.
    pub fn action_for(
        &self,
        ctrl: bool,
        alt: bool,
        shift: bool,
        key: &str,
    ) -> Option<ShortcutAction> {
        let chord = make_chord(ctrl, alt, shift, key)?;
        ShortcutAction::ALL.into_iter().find(|action| {
            self.binding(*action)
                .split(", ")
                .any(|alias| alias == chord)
        })
    }
}

pub(super) fn normalize_binding(input: &str) -> Option<String> {
    if input.len() > FIELD_LIMIT || input.chars().any(char::is_control) {
        return None;
    }
    if input.trim().is_empty() {
        return Some(String::new());
    }
    let mut aliases = Vec::new();
    for part in input.split(',') {
        let chord = normalize_chord(part)?;
        if aliases.len() == 2 || aliases.contains(&chord) {
            return None;
        }
        aliases.push(chord);
    }
    Some(aliases.join(", "))
}
