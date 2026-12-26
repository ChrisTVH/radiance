use accesskit::{Node as NativeNode, Rect, Toggled};
use std::{collections::BTreeMap, fmt};

/// Window-relative bounds in platform-native pixels, incorporating the
/// application's clipping and scale. Wayland does not expose global position.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Bounds {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl Bounds {
    pub(super) fn valid(self) -> bool {
        let limit = f64::from(i32::MAX);
        [
            self.x,
            self.y,
            self.width,
            self.height,
            self.x + self.width,
            self.y + self.height,
        ]
        .into_iter()
        .all(|n| n.is_finite() && n.abs() <= limit)
            && self.width >= 0.0
            && self.height >= 0.0
    }

    pub(super) fn rect(self) -> Rect {
        Rect::new(self.x, self.y, self.x + self.width, self.y + self.height)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Role {
    Button,
    TextInput,
    MultilineTextInput,
    PasswordInput,
    SearchInput,
    Label,
    Link,
    Dialog,
    Group,
    List,
    ListItem,
    ListBox,
    ListBoxOption,
    TabList,
    Tab,
    TabPanel,
    Pane,
    WebView,
    Menu,
    MenuItem,
    CheckBox,
    RadioButton,
    Switch,
    ComboBox,
    Table,
    Grid,
    Row,
    Cell,
    ColumnHeader,
    Slider,
    ScrollView,
    Splitter,
    ProgressIndicator,
    Status,
    Heading,
    Toolbar,
    Image,
    GenericContainer,
}

impl Role {
    fn native(self) -> accesskit::Role {
        use accesskit::Role as N;
        match self {
            Self::Button => N::Button,
            Self::TextInput => N::TextInput,
            Self::MultilineTextInput => N::MultilineTextInput,
            Self::PasswordInput => N::PasswordInput,
            Self::SearchInput => N::SearchInput,
            Self::Label => N::Label,
            Self::Link => N::Link,
            Self::Dialog => N::Dialog,
            Self::Group => N::Group,
            Self::List => N::List,
            Self::ListItem => N::ListItem,
            Self::ListBox => N::ListBox,
            Self::ListBoxOption => N::ListBoxOption,
            Self::TabList => N::TabList,
            Self::Tab => N::Tab,
            Self::TabPanel => N::TabPanel,
            Self::Pane => N::Pane,
            Self::WebView => N::WebView,
            Self::Menu => N::Menu,
            Self::MenuItem => N::MenuItem,
            Self::CheckBox => N::CheckBox,
            Self::RadioButton => N::RadioButton,
            Self::Switch => N::Switch,
            Self::ComboBox => N::ComboBox,
            Self::Table => N::Table,
            Self::Grid => N::Grid,
            Self::Row => N::Row,
            Self::Cell => N::Cell,
            Self::ColumnHeader => N::ColumnHeader,
            Self::Slider => N::Slider,
            Self::ScrollView => N::ScrollView,
            Self::Splitter => N::Splitter,
            Self::ProgressIndicator => N::ProgressIndicator,
            Self::Status => N::Status,
            Self::Heading => N::Heading,
            Self::Toolbar => N::Toolbar,
            Self::Image => N::Image,
            Self::GenericContainer => N::GenericContainer,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Action {
    Focus,
    Activate,
    Increment,
    Decrement,
    Expand,
    Collapse,
    ScrollIntoView,
    ShowContextMenu,
}

impl Action {
    pub(super) fn native(self) -> accesskit::Action {
        use accesskit::Action as N;
        match self {
            Self::Focus => N::Focus,
            Self::Activate => N::Click,
            Self::Increment => N::Increment,
            Self::Decrement => N::Decrement,
            Self::Expand => N::Expand,
            Self::Collapse => N::Collapse,
            Self::ScrollIntoView => N::ScrollIntoView,
            Self::ShowContextMenu => N::ShowContextMenu,
        }
    }

    pub(super) fn from_request(request: &accesskit::ActionRequest) -> Option<Self> {
        use accesskit::Action as N;
        // A scroll hint is optional metadata only; the application decides the
        // actual scroll position. No arbitrary text or numeric input is accepted.
        if request.data.is_some()
            && !(request.action == N::ScrollIntoView
                && matches!(request.data, Some(accesskit::ActionData::ScrollHint(_))))
        {
            return None;
        }
        Some(match request.action {
            N::Focus => Self::Focus,
            N::Click => Self::Activate,
            N::Increment => Self::Increment,
            N::Decrement => Self::Decrement,
            N::Expand => Self::Expand,
            N::Collapse => Self::Collapse,
            N::ScrollIntoView => Self::ScrollIntoView,
            N::ShowContextMenu => Self::ShowContextMenu,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NumericValue {
    pub value: f64,
    pub min: f64,
    pub max: f64,
    pub step: Option<f64>,
}

impl NumericValue {
    fn valid(self) -> bool {
        self.value.is_finite()
            && self.min.is_finite()
            && self.max.is_finite()
            && self.min <= self.value
            && self.value <= self.max
            && self.step.is_none_or(|n| n.is_finite() && n > 0.)
    }
}

/// A visible object from the actual application's layout. ID zero identifies
/// the window and is reserved. Do not put credentials, tokens or private
/// values in labels, descriptions or values.
#[derive(Clone, PartialEq)]
pub struct Node {
    pub id: u64,
    pub parent: u64,
    pub role: Role,
    pub label: String,
    pub description: Option<String>,
    pub value: Option<String>,
    pub numeric: Option<NumericValue>,
    pub bounds: Bounds,
    pub disabled: bool,
    pub selected: Option<bool>,
    pub toggled: Option<bool>,
    pub expanded: Option<bool>,
    pub modal: bool,
    pub read_only: bool,
    pub controls: Option<u64>,
    pub active_descendant: Option<u64>,
    pub actions: Vec<Action>,
}

impl fmt::Debug for Node {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Node")
            .field("id", &self.id)
            .field("parent", &self.parent)
            .field("role", &self.role)
            .finish_non_exhaustive()
    }
}

impl Node {
    pub fn new(id: u64, parent: u64, role: Role, label: impl Into<String>, bounds: Bounds) -> Self {
        Self {
            id,
            parent,
            role,
            label: label.into(),
            bounds,
            description: None,
            value: None,
            numeric: None,
            disabled: false,
            selected: None,
            toggled: None,
            expanded: None,
            modal: false,
            read_only: false,
            controls: None,
            active_descendant: None,
            actions: Vec::new(),
        }
    }

    pub(super) fn native(&self) -> NativeNode {
        let mut node = NativeNode::new(self.role.native());
        if !self.label.is_empty() {
            node.set_label(self.label.clone());
        }
        if let Some(value) = &self.description {
            node.set_description(value.clone());
        }
        if let Some(value) = &self.value {
            node.set_value(value.clone());
        }
        if let Some(n) = self.numeric {
            node.set_numeric_value(n.value);
            node.set_min_numeric_value(n.min);
            node.set_max_numeric_value(n.max);
            if let Some(step) = n.step {
                node.set_numeric_value_step(step);
            }
        }
        node.set_bounds(self.bounds.rect());
        if let Some(selected) = self.selected {
            node.set_selected(selected);
        }
        if let Some(toggled) = self.toggled {
            node.set_toggled(if toggled {
                Toggled::True
            } else {
                Toggled::False
            });
        }
        if let Some(expanded) = self.expanded {
            node.set_expanded(expanded);
        }
        if self.modal {
            node.set_modal();
        }
        if self.read_only {
            node.set_read_only();
        }
        if self.role == Role::ScrollView {
            node.set_clips_children();
        }
        if self.disabled {
            node.set_disabled();
        } else {
            for action in &self.actions {
                node.add_action(action.native());
            }
        }
        node
    }
}

/// A coherent publication from one current application scope. Its generation
/// comes from activation; its epoch from the application's revocation scope.
#[derive(Clone, Debug, PartialEq)]
pub struct Snapshot {
    pub generation: u64,
    pub epoch: u64,
    pub bounds: Bounds,
    pub nodes: Vec<Node>,
    pub focus: Option<u64>,
}

const MAX_NODES: usize = 16_384;
const MAX_DEPTH: usize = 64;
const MAX_STRING: usize = 16_384;
const MAX_TOTAL_STRING: usize = 4 * 1024 * 1024;

impl Snapshot {
    pub(super) fn valid(&self) -> bool {
        if !self.bounds.valid()
            || self.bounds.x != 0.
            || self.bounds.y != 0.
            || self.nodes.len() > MAX_NODES
        {
            return false;
        }
        let by_id: BTreeMap<_, _> = self.nodes.iter().map(|n| (n.id, n)).collect();
        if by_id.len() != self.nodes.len() || by_id.contains_key(&0) {
            return false;
        }
        let mut bytes = 0_usize;
        for n in &self.nodes {
            let len = n.label.len()
                + n.description.as_ref().map_or(0, String::len)
                + n.value.as_ref().map_or(0, String::len);
            bytes = bytes.saturating_add(len);
            if !n.bounds.valid()
                || !n.numeric.is_none_or(NumericValue::valid)
                || n.label.len() > MAX_STRING
                || n.description.as_ref().is_some_and(|s| s.len() > MAX_STRING)
                || n.value.as_ref().is_some_and(|s| s.len() > MAX_STRING)
                || bytes > MAX_TOTAL_STRING
                || n.actions.len() > 8
                || n.controls
                    .is_some_and(|id| !by_id.contains_key(&id) || id == n.id)
                || n.active_descendant.is_some_and(|id| {
                    // Only a direct, enabled, currently exposed member is
                    // eligible. Neither absent nor self references are valid.
                    by_id
                        .get(&id)
                        .is_none_or(|child| child.parent != n.id || child.disabled)
                })
                || (n.role == Role::PasswordInput && (n.value.is_some() || n.numeric.is_some()))
            {
                return false;
            }
            let mut parent = n.parent;
            let mut depth = 0;
            while parent != 0 {
                let Some(p) = by_id.get(&parent) else {
                    return false;
                };
                // A password field must not have semantic descendants exposing
                // its content. The application remains responsible for labels.
                if p.role == Role::PasswordInput || depth == MAX_DEPTH {
                    return false;
                }
                parent = p.parent;
                depth += 1;
            }
        }
        self.focus.is_none_or(|id| {
            by_id
                .get(&id)
                .is_some_and(|n| !n.disabled && n.actions.contains(&Action::Focus))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bounds() -> Bounds {
        Bounds {
            x: 0.,
            y: 0.,
            width: 24.,
            height: 18.,
        }
    }

    fn snapshot() -> Snapshot {
        let mut node = Node::new(1, 0, Role::Button, "Test", bounds());
        node.actions = vec![Action::Focus, Action::Activate];
        Snapshot {
            generation: 1,
            epoch: 1,
            bounds: bounds(),
            nodes: vec![node],
            focus: Some(1),
        }
    }

    #[test]
    fn rejects_duplicate_cycle_missing_parent_and_disabled_focus() {
        assert!(snapshot().valid());
        let mut s = snapshot();
        s.nodes.push(s.nodes[0].clone());
        assert!(!s.valid());
        s.nodes.pop();
        s.nodes[0].parent = 1;
        assert!(!s.valid());
        s.nodes[0].parent = 2;
        assert!(!s.valid());
        s.nodes[0].parent = 0;
        s.nodes[0].disabled = true;
        assert!(!s.valid());
    }

    #[test]
    fn rejects_secret_value_and_semantic_descendants_of_password() {
        let mut s = snapshot();
        s.nodes[0].role = Role::PasswordInput;
        s.nodes[0].value = Some("do-not-publish".into());
        assert!(!s.valid());
        assert!(!format!("{s:?}").contains("do-not-publish"));
        s.nodes[0].value = None;
        assert!(s.valid());
        s.nodes
            .push(Node::new(2, 1, Role::Label, "do-not-publish", bounds()));
        assert!(!s.valid());
    }

    #[test]
    fn rejects_invalid_geometry_and_numeric_range() {
        let mut s = snapshot();
        s.nodes[0].bounds.x = f64::NAN;
        assert!(!s.valid());
        s.nodes[0].bounds = bounds();
        s.nodes[0].numeric = Some(NumericValue {
            value: 9.,
            min: 0.,
            max: 6.,
            step: Some(1.),
        });
        assert!(!s.valid());
    }
}
