//! Coalesce layout probes across focus changes and browser generations.
use super::*;

#[derive(Default)]
pub(super) struct Probe {
    active: Option<u64>,
    refresh: bool,
}

impl Desktop {
    pub(super) fn refresh_keymap(&mut self) -> Task<Msg> {
        if self.keymap_probe.active.is_some() {
            self.keymap_probe.refresh = true;
            return Task::none();
        }
        let generation = self.gen_id;
        self.keymap_probe.active = Some(generation);
        Task::perform(
            async {
                tokio::task::spawn_blocking(radiance_platform::offscreen::system_keymap)
                    .await
                    .ok()
                    .flatten()
            },
            move |map| Msg::Keymap(generation, map),
        )
    }

    pub(super) fn complete_keymap(&mut self, generation: u64, map: Option<String>) -> Task<Msg> {
        if self.keymap_probe.active != Some(generation) {
            return Task::none();
        }
        let pending = std::mem::take(&mut self.keymap_probe);
        if !matches!(self.phase, Phase::Booting | Phase::Native) {
            return Task::none();
        }
        if pending.refresh {
            // An intervening focus or host change may have selected a new layout.
            return self.refresh_keymap();
        }
        if generation == self.gen_id
            && let Some(map) = map
            && !self.send(HostCommand::Input(BrowserInput::Keymap(map)))
        {
            return self.transport_failure();
        }
        Task::none()
    }
}
