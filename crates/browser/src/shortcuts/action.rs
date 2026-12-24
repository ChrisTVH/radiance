//! Browser actions shared by the desktop and its native helper.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[repr(u8)]
pub enum ShortcutAction {
    NewTab,
    CloseTab,
    NextTab,
    PreviousTab,
    Tab1,
    Tab2,
    Tab3,
    Tab4,
    Tab5,
    Tab6,
    Tab7,
    Tab8,
    LastTab,
    FocusAddress,
    Reload,
    Back,
    Forward,
    Expand,
}

impl ShortcutAction {
    pub const ALL: [Self; 18] = [
        Self::NewTab,
        Self::CloseTab,
        Self::NextTab,
        Self::PreviousTab,
        Self::Tab1,
        Self::Tab2,
        Self::Tab3,
        Self::Tab4,
        Self::Tab5,
        Self::Tab6,
        Self::Tab7,
        Self::Tab8,
        Self::LastTab,
        Self::FocusAddress,
        Self::Reload,
        Self::Back,
        Self::Forward,
        Self::Expand,
    ];

    pub const fn index(self) -> usize {
        self as usize
    }

    /// Position in displayed tab order, not a persisted tab identifier.
    pub const fn tab_position(self) -> Option<usize> {
        match self {
            Self::Tab1 => Some(0),
            Self::Tab2 => Some(1),
            Self::Tab3 => Some(2),
            Self::Tab4 => Some(3),
            Self::Tab5 => Some(4),
            Self::Tab6 => Some(5),
            Self::Tab7 => Some(6),
            Self::Tab8 => Some(7),
            _ => None,
        }
    }
}
