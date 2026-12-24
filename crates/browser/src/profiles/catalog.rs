//! Profile identities, editing, and catalog invariants.
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProfileMode {
    #[default]
    Ephemeral,
    Persistent,
}

impl ProfileMode {
    pub const ALL: [Self; 2] = [Self::Ephemeral, Self::Persistent];
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProfileColor {
    #[default]
    #[serde(alias = "gray")]
    Blue,
    Purple,
    Turquoise,
    Green,
    Yellow,
    Orange,
    Pink,
    Red,
}

impl ProfileColor {
    pub const ALL: [Self; 8] = [
        Self::Blue,
        Self::Purple,
        Self::Turquoise,
        Self::Green,
        Self::Yellow,
        Self::Orange,
        Self::Pink,
        Self::Red,
    ];
    pub const fn rgb(self) -> [u8; 3] {
        match self {
            Self::Blue => [0x4f, 0xa0, 0xc4],
            Self::Purple => [0x8f, 0x84, 0xc4],
            Self::Turquoise => [0x7f, 0xc0, 0xa9],
            Self::Green => [0x9f, 0xbe, 0x80],
            Self::Yellow => [0xd6, 0xc1, 0x8a],
            Self::Orange => [0xc9, 0x7f, 0x45],
            Self::Pink => [0xc9, 0x9b, 0xbf],
            Self::Red => [0xc9, 0x7f, 0x78],
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Profile {
    id: u64,
    name: String,
    mode: ProfileMode,
    color: ProfileColor,
}

impl Profile {
    pub fn id(&self) -> u64 {
        self.id
    }
    pub fn name(&self) -> &str {
        &self.name
    }
    pub fn mode(&self) -> ProfileMode {
        self.mode
    }
    pub fn color(&self) -> ProfileColor {
        self.color
    }
    pub fn draft(&self) -> ProfileDraft {
        ProfileDraft {
            name: self.name.clone(),
            mode: self.mode,
            color: self.color,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProfileDraft {
    pub name: String,
    pub mode: ProfileMode,
    pub color: ProfileColor,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfileCatalog {
    version: u8,
    pub(super) next_id: u64,
    default: Option<u64>,
    profiles: Vec<Profile>,
}

impl Default for ProfileCatalog {
    fn default() -> Self {
        Self {
            version: 1,
            next_id: 1,
            default: None,
            profiles: Vec::new(),
        }
    }
}

impl ProfileCatalog {
    pub fn profiles(&self) -> &[Profile] {
        &self.profiles
    }
    pub fn default_id(&self) -> Option<u64> {
        self.default
    }
    pub fn get(&self, id: u64) -> Option<&Profile> {
        self.profiles.iter().find(|entry| entry.id == id)
    }

    pub fn set_default(&mut self, id: Option<u64>) -> bool {
        if id.is_some_and(|id| self.get(id).is_none()) {
            return false;
        }
        self.default = id;
        true
    }

    pub fn valid_draft(&self, id: Option<u64>, draft: &ProfileDraft) -> bool {
        let name = draft.name.trim();
        let folded = name.to_lowercase();
        valid_name(name)
            && self
                .profiles
                .iter()
                .all(|profile| Some(profile.id) == id || profile.name.to_lowercase() != folded)
    }

    pub fn upsert(&mut self, id: Option<u64>, draft: ProfileDraft) -> Option<u64> {
        if !self.valid_draft(id, &draft) {
            return None;
        }
        let name = draft.name.trim().to_owned();
        match id {
            Some(id) => {
                let profile = self.profiles.iter_mut().find(|profile| profile.id == id)?;
                profile.name = name;
                profile.mode = draft.mode;
                profile.color = draft.color;
                Some(id)
            }
            None => {
                let id = self.next_id;
                self.next_id = self.next_id.checked_add(1)?;
                self.profiles.push(Profile {
                    id,
                    name,
                    mode: draft.mode,
                    color: draft.color,
                });
                Some(id)
            }
        }
    }

    pub fn remove(&mut self, id: u64) -> bool {
        let Some(index) = self.profiles.iter().position(|profile| profile.id == id) else {
            return false;
        };
        self.profiles.remove(index);
        if self.default == Some(id) {
            self.default = None;
        }
        true
    }

    pub(super) fn valid(&self) -> bool {
        let mut ids = HashSet::new();
        let mut names = HashSet::new();
        self.version == 1
            && self.next_id > 0
            && self.profiles.iter().all(|profile| {
                profile.id > 0
                    && profile.id < self.next_id
                    && ids.insert(profile.id)
                    && valid_name(&profile.name)
                    && profile.name == profile.name.trim()
                    && names.insert(profile.name.to_lowercase())
            })
            && self.default.is_none_or(|id| ids.contains(&id))
    }
}

fn valid_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= 96 && !name.chars().any(char::is_control)
}
