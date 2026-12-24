//! Complete validated maps of browser actions to logical key combinations.
use super::{
    ShortcutAction,
    chord::{make_chord, normalize_chord},
};

const DEFAULTS: [&str; ShortcutAction::ALL.len()] = [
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
];
const FIELD_LIMIT: usize = 96;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShortcutSet {
    bindings: [String; ShortcutAction::ALL.len()],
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
            let input = field.as_ref();
            if input.len() > FIELD_LIMIT || input.chars().any(char::is_control) {
                return None;
            }
            if input.trim().is_empty() {
                continue;
            }
            let mut aliases = Vec::new();
            for part in input.split(',') {
                let chord = normalize_chord(part)?;
                if aliases.len() == 2 || !seen.insert(chord.clone()) {
                    return None;
                }
                aliases.push(chord);
            }
            *binding = aliases.join(", ");
        }
        draft.next().is_none().then_some(Self { bindings })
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
