//! A text-input-v3 endpoint for the private seat. The owner's native IME supplies
//! edits; no IME service, surrounding text or per-field contents leave this display.
use super::{Event, server::State};
use smithay::{
    desktop::PopupManager,
    reexports::{
        wayland_protocols::wp::text_input::zv3::server::{
            zwp_text_input_manager_v3::{self, ZwpTextInputManagerV3},
            zwp_text_input_v3::{self, ContentHint, ContentPurpose, ZwpTextInputV3},
        },
        wayland_server::{
            Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource, WEnum,
            backend::ClientId, protocol::wl_surface::WlSurface,
        },
    },
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImeSpec {
    pub generation: u64,
    pub cursor: [i32; 4],
    pub secure: bool,
    /// Independent of IME generation so popup revocations do not reset composition.
    pub clipboard_scope: Option<u64>,
}
impl ImeSpec {
    fn selection_scope(&self) -> Option<u64> {
        self.clipboard_scope
            .filter(|scope| *scope != 0 && !self.secure && self.generation != 0)
    }
}
#[derive(Clone)]
pub enum ImeInput {
    Batch {
        authority: Option<[u64; 3]>,
        preedit: String,
        selection: Option<(usize, usize)>,
        commit: Option<String>,
    },
    Preedit(String, Option<(usize, usize)>),
    Commit(String),
    Closed,
}
impl std::fmt::Debug for ImeInput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Batch { .. } => "Batch(<redacted>)",
            Self::Preedit(..) => "Preedit(<redacted>)",
            Self::Commit(_) => "Commit(<redacted>)",
            Self::Closed => "Closed",
        })
    }
}
impl ImeInput {
    fn accepts_authority(&self, raw_mode: bool, current: Option<[u64; 3]>) -> bool {
        match self {
            Self::Batch {
                authority: Some(id),
                ..
            } => raw_mode && current == Some(*id),
            Self::Batch {
                authority: None, ..
            }
            | Self::Preedit(..)
            | Self::Commit(..) => !raw_mode,
            Self::Closed => true,
        }
    }

    pub(super) fn valid(&self) -> bool {
        match self {
            Self::Batch {
                authority,
                preedit,
                selection,
                commit,
            } => {
                authority.is_none_or(|id| !id.contains(&0))
                    && valid_text(preedit)
                    && selection.is_none_or(|(a, b)| {
                        preedit.is_char_boundary(a) && preedit.is_char_boundary(b)
                    })
                    && commit.as_ref().is_none_or(|s| valid_text(s))
            }
            Self::Preedit(s, _) | Self::Commit(s) => valid_text(s),
            Self::Closed => true,
        }
    }
}
fn valid_text(s: &str) -> bool {
    s.len() <= 4000 && !s.contains('\0')
}

#[derive(Clone)]
struct Field {
    enabled: bool,
    rect: [i32; 4],
    secure: bool,
}
impl Field {
    fn text_allowed(&self, pending: &Self, reset: bool) -> bool {
        self.enabled && !self.secure && !reset && pending.enabled && !pending.secure
    }
}
impl Default for Field {
    fn default() -> Self {
        Self {
            enabled: false,
            rect: [0; 4],
            secure: true,
        }
    }
}
struct Instance {
    object: ZwpTextInputV3,
    serial: u32,
    current: Field,
    pending: Field,
    reset: bool,
    preedit: bool,
}
impl Instance {
    fn clear(&mut self) {
        self.pending = Field::default();
        self.current = Field::default();
        self.reset = false;
        self.preedit = false;
    }
    fn belongs_to(&self, s: &WlSurface) -> bool {
        self.object.id().same_client_as(&s.id())
    }
}
pub(super) struct TextInput {
    instances: Vec<Instance>,
    surface: Option<WlSurface>,
    active: Option<ZwpTextInputV3>,
    reported: Option<ImeSpec>,
    generation: u64,
    clipboard_generation: u64,
    #[cfg(feature = "ime-fixture")]
    remembered: Option<(ZwpTextInputV3, u32)>,
}
impl Default for TextInput {
    fn default() -> Self {
        Self {
            instances: Vec::new(),
            surface: None,
            active: None,
            reported: None,
            // A previously retired helper cannot address a field in its replacement.
            generation: u64::from(std::process::id()) << 32,
            clipboard_generation: u64::from(std::process::id()) << 32,
            #[cfg(feature = "ime-fixture")]
            remembered: None,
        }
    }
}
pub(super) fn init(handle: &DisplayHandle) {
    handle.create_global::<State, ZwpTextInputManagerV3, _>(1, ());
}

impl State {
    pub(super) fn ime_focus(&mut self, s: Option<&WlSurface>) {
        let next = s
            .filter(|s| self.focused && self.visible && s.is_alive())
            .cloned();
        if self.ime.surface == next {
            return;
        }
        let old = self.ime.surface.take();
        for i in &mut self.ime.instances {
            if let Some(ref old) = old
                && old.is_alive()
                && i.belongs_to(old)
            {
                i.object.leave(old);
            }
            i.clear();
            if let Some(ref s) = next
                && i.belongs_to(s)
            {
                i.object.enter(s);
            }
        }
        self.ime.surface = next;
        self.ime.active = None;
        self.report_ime(false);
    }
    fn cursor_origin(&self, surface: &WlSurface) -> [i32; 2] {
        for win in self.windows.iter().rev() {
            if let Some(top) = win.toplevel() {
                if top.wl_surface() == surface {
                    let p = win.geometry().loc;
                    return [-p.x, -p.y];
                }
                for (popup, loc) in PopupManager::popups_for_surface(top.wl_surface()) {
                    if popup.wl_surface() == surface {
                        let p = loc - popup.geometry().loc;
                        return [p.x, p.y];
                    }
                }
            }
        }
        [0, 0]
    }
    // A popup may reuse the parent's text-input object and report a perfectly
    // valid nonsecure IME state. That does not authorize outside clipboard
    // bytes. Only the actual focused toplevel, with no mapped popup or grab,
    // is eligible. The live check is repeated before every receipt/write.
    fn selection_surface(&self, surface: &WlSurface) -> bool {
        self.windows
            .last()
            .and_then(|w| w.toplevel())
            .is_some_and(|top| top.wl_surface() == surface)
            && self.seat.get_keyboard().is_some_and(|keyboard| {
                !keyboard.is_grabbed() && keyboard.current_focus().as_ref() == Some(surface)
            })
            && !PopupManager::popups_for_surface(surface).any(|(popup, _)| {
                smithay::backend::renderer::utils::with_renderer_surface_state(
                    popup.wl_surface(),
                    |state| state.buffer().is_some(),
                )
                .unwrap_or(false)
            })
    }
    fn selection_field_ready(&self, surface: &WlSurface) -> bool {
        self.selection_surface(surface)
            && self.ime.active.as_ref().is_some_and(|object| {
                self.ime.instances.iter().any(|i| {
                    &i.object == object
                        && i.object.is_alive()
                        && i.belongs_to(surface)
                        && i.current.text_allowed(&i.pending, i.reset)
                })
            })
    }
    pub(super) fn report_ime(&mut self, reset: bool) {
        let mut next = self
            .ime
            .surface
            .as_ref()
            .filter(|s| s.is_alive() && self.visible && self.focused)
            .and_then(|s| {
                let obj = self.ime.active.as_ref()?;
                let i = self.ime.instances.iter().find(|i| {
                    &i.object == obj && i.object.is_alive() && i.current.enabled && i.belongs_to(s)
                })?;
                let [ox, oy] = self.cursor_origin(s);
                let [x, y, w, h] = i.current.rect;
                let (maxw, maxh) = self.dims.logical;
                Some(ImeSpec {
                    generation: self.ime.generation,
                    cursor: [
                        x.saturating_add(ox).clamp(0, maxw),
                        y.saturating_add(oy).clamp(0, maxh),
                        w.clamp(0, maxw),
                        h.clamp(0, maxh),
                    ],
                    secure: i.current.secure,
                    clipboard_scope: None,
                })
            });
        let reset =
            reset || matches!((&next,&self.ime.reported),(Some(n),Some(o)) if n.secure!=o.secure);
        if let Some(n) = next.as_mut()
            && (reset || self.ime.reported.is_none())
        {
            self.ime.generation = self.ime.generation.wrapping_add(1).max(1);
            n.generation = self.ime.generation;
        }
        // Scope changes independently of composition / caret movement. A new
        // grant after popup closure cannot reuse the pre-popup clipboard scope,
        // even when the text-input instance and IME generation are unchanged.
        if let Some(n) = next.as_mut()
            && !n.secure
            && self
                .ime
                .surface
                .as_ref()
                .is_some_and(|surface| self.selection_field_ready(surface))
        {
            n.clipboard_scope = if !reset {
                self.ime
                    .reported
                    .as_ref()
                    .filter(|old| old.generation == n.generation)
                    .and_then(ImeSpec::selection_scope)
            } else {
                None
            };
            if n.clipboard_scope.is_none()
                && let Some(generation) = self.ime.clipboard_generation.checked_add(1)
            {
                self.ime.clipboard_generation = generation;
                n.clipboard_scope = Some(generation);
            }
        }
        let previous_scope = self
            .ime
            .reported
            .as_ref()
            .and_then(ImeSpec::selection_scope);
        let next_scope = next.as_ref().and_then(ImeSpec::selection_scope);
        if reset || previous_scope != next_scope {
            // GTK/WebKit fields can change while the Wayland surface and raw
            // keyboard stay the same. Close the receipt before publishing
            // the new authority; the owner cannot race an old reply past this.
            self.cancel_lazy(None, true);
        }
        if reset && self.ime.reported.take().is_some() {
            (self.callback)(Event::Ime(None));
        }
        if self.ime.reported != next {
            self.ime.reported = next.clone();
            (self.callback)(Event::Ime(next));
        }
    }
    // Prove only observable text-input-v3 authority. No reported nonsecure
    // field (including a pending field/security change) means no selection.
    pub(super) fn selection_field(&self) -> Option<u64> {
        let scope = self.ime.reported.as_ref()?.selection_scope()?;
        let surface = self.ime.surface.as_ref().filter(|s| s.is_alive())?;
        self.selection_field_ready(surface).then_some(scope)
    }
    // Cancel before a raw keyboard map/focus grant is replaced. Republish the
    // current field only after its successful KeymapReady acknowledgement.
    pub(super) fn ime_cancel_for_authority_change(&mut self) {
        if let Some(generation) = self.ime.reported.as_ref().map(|s| s.generation) {
            self.ime_edit(generation, ImeInput::Closed);
        }
    }
    pub(super) fn ime_republish(&self) {
        (self.callback)(Event::Ime(self.ime.reported.clone()));
    }
    pub(super) fn ime_edit(&mut self, generation: u64, edit: ImeInput) {
        let valid_authority = edit.accepts_authority(
            self.raw_mode,
            self.raw_keyboard_state.as_ref().map(|s| s.identity),
        );
        if !valid_authority
            || !self.visible
            || !self.focused
            || !edit.valid()
            || self
                .ime
                .reported
                .as_ref()
                .is_none_or(|s| s.secure || s.generation != generation)
        {
            return;
        }
        let Some(s) = self.ime.surface.as_ref().filter(|s| s.is_alive()) else {
            return;
        };
        let Some(obj) = &self.ime.active else { return };
        let Some(i) = self.ime.instances.iter_mut().find(|i| {
            &i.object == obj && i.object.is_alive() && i.current.enabled && i.belongs_to(s)
        }) else {
            return;
        };
        if !matches!(&edit, ImeInput::Closed) && !i.current.text_allowed(&i.pending, i.reset) {
            return;
        }
        match edit {
            ImeInput::Batch {
                preedit,
                selection,
                commit,
                ..
            } => {
                if let Some(text) = commit {
                    obj.commit_string(Some(text));
                }
                let (a, b) = selection
                    .map(|(a, b)| (a as i32, b as i32))
                    .unwrap_or((-1, -1));
                i.preedit = !preedit.is_empty();
                if preedit.is_empty() {
                    obj.preedit_string(None, -1, -1);
                } else {
                    obj.preedit_string(Some(preedit), a, b);
                }
            }
            ImeInput::Closed => {
                if !i.preedit {
                    return;
                }
                obj.preedit_string(None, -1, -1);
                i.preedit = false;
            }
            ImeInput::Preedit(text, range) => {
                let (a, b) = range
                    .map(|(a, b)| (byte_offset(&text, a), byte_offset(&text, b)))
                    .unwrap_or((-1, -1));
                i.preedit = !text.is_empty();
                obj.preedit_string(Some(text), a, b);
            }
            ImeInput::Commit(text) => {
                if i.preedit {
                    obj.preedit_string(None, -1, -1);
                    i.preedit = false;
                }
                obj.commit_string(Some(text));
            }
        }
        obj.done(i.serial);
    }
    // Deliberately violate the external protocol in a synthetic outer compositor.
    // This cannot be reached from browser IPC and is absent from regular builds.
    #[cfg(feature = "ime-fixture")]
    pub(super) fn fixture_ime(&mut self, mode: super::FixtureIme) {
        use super::FixtureIme;
        let obj = self.ime.active.as_ref().expect("active synthetic editor");
        let i = self
            .ime
            .instances
            .iter()
            .find(|i| &i.object == obj)
            .expect("synthetic editor instance");
        match mode {
            FixtureIme::Remember => self.ime.remembered = Some((obj.clone(), i.serial)),
            FixtureIme::ReplayOldDone => {
                let (old, serial) = self.ime.remembered.take().expect("remembered editor");
                assert_eq!(&old, obj, "fixture must reuse one text-input object");
                assert_ne!(
                    i.serial, serial,
                    "fixture requires a different field commit"
                );
                obj.commit_string(Some("STALE".into()));
                obj.preedit_string(Some("STALE-PREEDIT".into()), -1, -1);
                obj.done(serial);
                println!("SENT old Done on same object");
            }
            FixtureIme::DeleteAndCommit => {
                obj.delete_surrounding_text(1, 0);
                obj.commit_string(Some("DELETE-REPLAY".into()));
                obj.done(i.serial);
                println!("SENT unsupported deletion and commit");
            }
        }
    }
}
fn byte_offset(text: &str, offset: usize) -> i32 {
    text.floor_char_boundary(offset.min(text.len())) as i32
}
impl GlobalDispatch<ZwpTextInputManagerV3, ()> for State {
    fn bind(
        _: &mut Self,
        _: &DisplayHandle,
        _: &Client,
        r: New<ZwpTextInputManagerV3>,
        _: &(),
        init: &mut DataInit<'_, Self>,
    ) {
        init.init(r, ());
    }
}
impl Dispatch<ZwpTextInputManagerV3, ()> for State {
    fn request(
        state: &mut Self,
        _: &Client,
        _: &ZwpTextInputManagerV3,
        req: zwp_text_input_manager_v3::Request,
        _: &(),
        _: &DisplayHandle,
        init: &mut DataInit<'_, Self>,
    ) {
        if let zwp_text_input_manager_v3::Request::GetTextInput { id, seat } = req {
            let obj = init.init(id, ());
            if smithay::input::Seat::<State>::from_resource(&seat).as_ref() != Some(&state.seat)
                || state.ime.instances.len() >= 64
            {
                return;
            }
            let i = Instance {
                object: obj,
                serial: 0,
                pending: Field::default(),
                current: Field::default(),
                reset: false,
                preedit: false,
            };
            if let Some(s) = state.ime.surface.as_ref()
                && s.is_alive()
                && i.belongs_to(s)
            {
                i.object.enter(s);
            }
            state.ime.instances.push(i);
        }
    }
}
impl Dispatch<ZwpTextInputV3, ()> for State {
    fn request(
        state: &mut Self,
        _: &Client,
        obj: &ZwpTextInputV3,
        req: zwp_text_input_v3::Request,
        _: &(),
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        use zwp_text_input_v3::Request::*;
        let Some(i) = state.ime.instances.iter_mut().find(|i| &i.object == obj) else {
            return;
        };
        let commit = matches!(req, Commit);
        if commit {
            i.serial = i.serial.wrapping_add(1);
        }
        if !state
            .ime
            .surface
            .as_ref()
            .is_some_and(|s| s.is_alive() && i.belongs_to(s))
            || !state.focused
            || !state.visible
        {
            return;
        }
        let mut reset = false;
        match req {
            Enable => {
                i.pending = Field {
                    enabled: true,
                    ..Field::default()
                };
                i.reset = true;
            }
            Disable => {
                i.pending = Field::default();
                i.reset = true;
            }
            SetCursorRectangle {
                x,
                y,
                width,
                height,
            } => i.pending.rect = [x, y, width, height],
            SetContentType { hint, purpose } => {
                i.pending.secure = match (purpose, hint) {
                    (WEnum::Value(p), WEnum::Value(h)) => {
                        matches!(p, ContentPurpose::Password | ContentPurpose::Pin)
                            || h.intersects(ContentHint::SensitiveData | ContentHint::HiddenText)
                    }
                    _ => true,
                }
            }
            Commit => {
                if i.pending.enabled && state.ime.active.as_ref().is_some_and(|a| a != obj) {
                    i.clear();
                    return;
                }
                reset = i.reset && state.ime.active.as_ref() == Some(obj);
                if i.reset {
                    i.preedit = false;
                }
                i.reset = false;
                i.current = i.pending.clone();
                if i.current.enabled {
                    state.ime.active = Some(obj.clone());
                } else if state.ime.active.as_ref() == Some(obj) {
                    state.ime.active = None;
                }
            }
            _ => {} // Surrounding text is intentionally never retained or forwarded.
        }
        // Revoke as soon as an active field begins an enable/disable or
        // security transition, not only after its later commit.
        if state.ime.active.as_ref() == Some(obj)
            && (i.reset || i.pending.secure != i.current.secure)
        {
            state.cancel_lazy(None, true);
        }
        if commit {
            state.report_ime(reset);
        }
    }
    fn destroyed(state: &mut Self, _: ClientId, r: &ZwpTextInputV3, _: &()) {
        state.ime.instances.retain(|i| &i.object != r);
        if state.ime.active.as_ref() == Some(r) {
            state.ime.active = None;
            state.report_ime(false);
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn selection_scope_rejects_unknown_secure_and_replaced_fields() {
        let field = |generation, secure| ImeSpec {
            generation,
            secure,
            cursor: [0; 4],
            clipboard_scope: Some(generation),
        };
        assert_eq!(field(0, false).selection_scope(), None);
        assert_eq!(field(7, true).selection_scope(), None);
        assert_eq!(field(7, false).selection_scope(), Some(7));
        assert_ne!(
            field(7, false).selection_scope(),
            field(8, false).selection_scope()
        );
        let mut moved = field(7, false);
        moved.cursor = [10, 20, 30, 40];
        assert_eq!(moved.selection_scope(), Some(7));
        moved.clipboard_scope = None; // Popup, while IME generation stays valid.
        assert_eq!(moved.generation, 7);
        assert_eq!(moved.selection_scope(), None);
        moved.clipboard_scope = Some(9); // Restored underlying field; fresh grant.
        assert_eq!(moved.selection_scope(), Some(9));
    }
    #[test]
    fn ime_and_selection_deny_pending_authority_transitions_before_commit() {
        let current = Field {
            enabled: true,
            secure: false,
            rect: [0; 4],
        };
        assert!(current.text_allowed(&current, false));
        let secure = Field {
            secure: true,
            ..current.clone()
        };
        assert!(!current.text_allowed(&secure, false));
        assert!(!secure.text_allowed(&current, false));
        assert!(!current.text_allowed(&Field::default(), false));
        assert!(!current.text_allowed(&current, true));
        let moved = Field {
            rect: [3, 4, 5, 6],
            ..current.clone()
        };
        assert!(current.text_allowed(&moved, false));
    }
    #[test]
    fn raw_browser_rejects_unscoped_or_retired_authority() {
        let batch = |authority| ImeInput::Batch {
            authority,
            preedit: String::new(),
            selection: None,
            commit: Some("語".into()),
        };
        let grant = Some([1, 2, 3]);
        assert!(batch(grant).accepts_authority(true, grant));
        assert!(!batch(grant).accepts_authority(true, Some([1, 2, 4])));
        assert!(!batch(grant).accepts_authority(true, None));
        assert!(!batch(None).accepts_authority(true, grant));
        assert!(!ImeInput::Commit("語".into()).accepts_authority(true, grant));
        assert!(!batch(grant).accepts_authority(false, None));
        assert!(batch(None).accepts_authority(false, None));
    }
    #[test]
    fn validates_wire_string_and_clamps_byte_indices() {
        assert!(Field::default().secure);
        assert!(
            !ImeInput::Batch {
                authority: None,
                preedit: "é".into(),
                selection: Some((1, 2)),
                commit: Some("ok".into())
            }
            .valid()
        );
        assert!(
            ImeInput::Batch {
                authority: None,
                preedit: "é".into(),
                selection: Some((2, 0)),
                commit: Some("한글".into())
            }
            .valid()
        );
        assert!(
            !ImeInput::Batch {
                authority: None,
                preedit: "".into(),
                selection: None,
                commit: Some("a\0b".into())
            }
            .valid()
        );
        assert!(!ImeInput::Commit("a\0b".into()).valid());
        assert!(!ImeInput::Preedit("a".repeat(4001), None).valid());
        assert_eq!(byte_offset("a字", 2), 1);
        assert_eq!(byte_offset("a字", usize::MAX), 4);
    }
}
