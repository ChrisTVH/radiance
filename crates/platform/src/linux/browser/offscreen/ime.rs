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
}
#[derive(Clone)]
pub enum ImeInput {
    Preedit(String, Option<(usize, usize)>),
    Commit(String),
    Closed,
}
impl std::fmt::Debug for ImeInput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Preedit(..) => "Preedit(<redacted>)",
            Self::Commit(_) => "Commit(<redacted>)",
            Self::Closed => "Closed",
        })
    }
}
impl ImeInput {
    pub(super) fn valid(&self) -> bool {
        match self {
            Self::Preedit(s, _) | Self::Commit(s) => s.len() <= 4000 && !s.contains('\0'),
            Self::Closed => true,
        }
    }
}
#[derive(Clone, Default)]
struct Field {
    enabled: bool,
    rect: [i32; 4],
    secure: bool,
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
        if reset && self.ime.reported.take().is_some() {
            (self.callback)(Event::Ime(None));
        }
        if self.ime.reported != next {
            self.ime.reported = next.clone();
            (self.callback)(Event::Ime(next));
        }
    }
    pub(super) fn ime_edit(&mut self, generation: u64, edit: ImeInput) {
        if !self.visible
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
        match edit {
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
    fn validates_wire_string_and_clamps_byte_indices() {
        assert!(!ImeInput::Commit("a\0b".into()).valid());
        assert!(!ImeInput::Preedit("a".repeat(4001), None).valid());
        assert_eq!(byte_offset("a字", 2), 1);
        assert_eq!(byte_offset("a字", usize::MAX), 4);
    }
}
