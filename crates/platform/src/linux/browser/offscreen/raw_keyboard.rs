//! Client-replica keyboard. Keys never mutate the XKB state locally.
use super::{Event, RawKey, RawKeyboardState, server::State};
use smithay::{backend::input::KeyState, input::keyboard::FilterResult, utils::SERIAL_COUNTER};

fn valid_masks(
    [depressed, latched, locked, group]: [u32; 4],
    modifiers: u32,
    layouts: u32,
) -> bool {
    let allowed = if modifiers >= 32 {
        u32::MAX
    } else {
        (1u32 << modifiers) - 1
    };
    (depressed | latched | locked) & !allowed == 0 && group < layouts
}

fn valid_repeat([rate, delay]: [i32; 2]) -> bool {
    (0..=1000).contains(&rate) && delay >= 0
}

impl State {
    pub(super) fn release_keyboard(&mut self) {
        if let Some(k) = self.seat.get_keyboard() {
            for key in k.pressed_keys() {
                if self.raw_mode {
                    k.mirror_forward_key(
                        self,
                        key,
                        KeyState::Released,
                        SERIAL_COUNTER.next_serial(),
                        self.time(),
                    );
                } else {
                    k.input::<(), _>(
                        self,
                        key,
                        KeyState::Released,
                        SERIAL_COUNTER.next_serial(),
                        self.time(),
                        |_, _, _| FilterResult::Forward,
                    );
                }
            }
            k.unset_grab(self);
        }
    }

    pub(super) fn revoke_raw_keyboard(&mut self) {
        let token = self.raw_token.take();
        self.focus(false);
        self.raw_mode = true;
        self.raw_keyboard_state = None;
        if let Some(token) = token {
            (self.callback)(Event::KeymapReady {
                token,
                success: false,
            });
        }
    }

    pub(super) fn install_raw_keymap(
        &mut self,
        token: u64,
        map: String,
        state: RawKeyboardState,
    ) -> bool {
        if token == 0
            || state.identity.contains(&0)
            || state.sequence <= self.raw_sequence
            || map.is_empty()
            || map.len() > 512 * 1024
            || map.contains('\0')
            || !valid_repeat(state.repeat)
        {
            self.revoke_raw_keyboard();
            return false;
        }
        let Some(k) = self.seat.get_keyboard() else {
            return false;
        };
        self.cancel_lazy(None, true);
        self.ime_cancel_for_authority_change();
        // A map change cancels any prior physical holds/repeat without replay.
        // Release uses the OLD mode, then all operations on the new state are replicas.
        self.release_keyboard();
        self.raw_mode = true;
        if k.mirror_replace_map(self, map, state.masks).is_err() {
            self.revoke_raw_keyboard();
            return false;
        }
        k.change_repeat_info(state.repeat[0], state.repeat[1]);
        self.keymap = None; // Never deduplicate a later legacy map against a replica.
        self.raw_token = Some(token);
        self.raw_sequence = state.sequence;
        self.raw_keyboard_state = Some(state);
        true
    }

    fn apply_raw_masks(&mut self, identity: [u64; 3], sequence: u64, masks: [u32; 4]) -> bool {
        if !self.raw_mode
            || self
                .raw_keyboard_state
                .is_none_or(|s| s.identity != identity)
            || sequence <= self.raw_sequence
        {
            return false;
        }
        if let Some(s) = &mut self.raw_keyboard_state
            && s.masks == masks
        {
            self.raw_sequence = sequence;
            s.sequence = sequence;
            return true;
        }
        let Some(k) = self.seat.get_keyboard() else {
            return false;
        };
        if !k.with_xkb_state(self, |mut context| {
            let (modifiers, layouts) = context.keymap_dimensions();
            if !valid_masks(masks, modifiers, layouts) {
                return false;
            }
            let [depressed, latched, locked, group] = masks;
            context.set_modifier_mask(depressed, latched, locked, group);
            true
        }) {
            return false;
        }
        self.raw_sequence = sequence;
        if let Some(s) = &mut self.raw_keyboard_state {
            s.sequence = sequence;
            s.masks = masks;
        }
        true
    }

    pub(super) fn raw_keyboard_update(&mut self, state: RawKeyboardState) {
        if !valid_repeat(state.repeat)
            || !self.apply_raw_masks(state.identity, state.sequence, state.masks)
        {
            self.revoke_raw_keyboard();
            return;
        }
        if let Some(previous) = &mut self.raw_keyboard_state
            && previous.repeat != state.repeat
        {
            previous.repeat = state.repeat;
            if let Some(k) = self.seat.get_keyboard() {
                k.change_repeat_info(state.repeat[0], state.repeat[1]);
            }
        }
    }

    pub(super) fn raw_key(&mut self, raw: RawKey) {
        self.raw_key_with_selection(raw, None);
    }
    pub(super) fn raw_key_with_selection(
        &mut self,
        raw: RawKey,
        selection: Option<super::SelectionTicket>,
    ) -> bool {
        if raw.code >= 768 || !self.apply_raw_masks(raw.identity, raw.sequence, raw.masks) {
            self.revoke_raw_keyboard();
            return false;
        }
        let Some(k) = self.seat.get_keyboard() else {
            return false;
        };
        let key = (raw.code + 8).into();
        let armed = if raw.pressed {
            self.cancel_lazy(None, true);
            selection.is_some_and(|ticket| {
                !k.pressed_keys().contains(&key) && self.arm_lazy(ticket, false, None)
            })
        } else {
            false
        };
        k.mirror_forward_key(
            self,
            key,
            if raw.pressed {
                KeyState::Pressed
            } else {
                KeyState::Released
            },
            SERIAL_COUNTER.next_serial(),
            self.time(),
        );
        armed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn validate_masks_and_group_against_exact_map() {
        assert!(valid_masks([1, 2, 4, 1], 3, 2));
        assert!(!valid_masks([8, 0, 0, 1], 3, 2));
        assert!(!valid_masks([0, 0, 0, 2], 3, 2));
        assert!(valid_masks([u32::MAX, 0, 0, 0], 32, 1));
        assert!(!valid_masks([1, 0, 0, 0], 0, 1));
    }
    #[test]
    fn reject_invalid_or_busy_loop_repeat_config() {
        assert!(valid_repeat([0, 0]));
        assert!(valid_repeat([25, 300]));
        assert!(!valid_repeat([-1, 0]));
        assert!(!valid_repeat([25, -1]));
        assert!(!valid_repeat([1001, 1]));
    }
}
