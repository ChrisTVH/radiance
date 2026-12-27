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
    ZoomIn,
    ZoomOut,
    ZoomReset,
}

impl ShortcutAction {
    pub const ALL: [Self; 21] = [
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
        Self::ZoomIn,
        Self::ZoomOut,
        Self::ZoomReset,
    ];

    /// Persisted identity; never rename or reuse an ID for a different action.
    pub const fn id(self) -> &'static str {
        match self {
            Self::NewTab => "new-tab",
            Self::CloseTab => "close-tab",
            Self::NextTab => "next-tab",
            Self::PreviousTab => "previous-tab",
            Self::Tab1 => "tab-1",
            Self::Tab2 => "tab-2",
            Self::Tab3 => "tab-3",
            Self::Tab4 => "tab-4",
            Self::Tab5 => "tab-5",
            Self::Tab6 => "tab-6",
            Self::Tab7 => "tab-7",
            Self::Tab8 => "tab-8",
            Self::LastTab => "last-tab",
            Self::FocusAddress => "focus-address",
            Self::Reload => "reload",
            Self::Back => "back",
            Self::Forward => "forward",
            Self::Expand => "expand",
            Self::ZoomIn => "zoom-in",
            Self::ZoomOut => "zoom-out",
            Self::ZoomReset => "zoom-reset",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|action| action.id() == id)
    }

    pub const fn index(self) -> usize {
        self as usize
    }

    pub const fn is_page_zoom(self) -> bool {
        matches!(self, Self::ZoomIn | Self::ZoomOut | Self::ZoomReset)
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
