//! Browser uploads use the same explicit, local Radiance explorer as downloads.
#[cfg(all(feature = "browser", target_os = "linux"))]
use super::Picker;
use super::{App, Message, Purpose, Task};
use radiance_desktop::upload::UploadFiles;

impl App {
    #[cfg(all(feature = "browser", target_os = "linux"))]
    pub(crate) fn open_browser_upload(&mut self, id: u64, multiple: bool) -> Task<Message> {
        if self.has_modal() || self.shutdown_requested {
            self.browser_upload_result = Some((id, UploadFiles::default()));
            return Task::none();
        }
        let home =
            radiance_platform::dirs::home_dir().unwrap_or_else(radiance_platform::dirs::root_dir);
        let (picker, task) =
            Picker::open(Purpose::Upload { id, multiple }, home.clone(), vec![home]);
        self.picker = Some(picker);
        task
    }

    #[cfg(all(feature = "browser", target_os = "linux"))]
    pub(crate) fn cancel_browser_upload(&mut self, id: Option<u64>) {
        if self.picker.as_ref().is_some_and(|picker| {
            matches!(picker.purpose, Purpose::Upload { id: active, .. } if id.is_none_or(|id| id == active))
        }) {
            self.picker = None;
        }
        if self
            .browser_upload_result
            .as_ref()
            .is_some_and(|(active, _)| id.is_none_or(|id| id == *active))
        {
            self.browser_upload_result = None;
        }
    }

    #[cfg(all(feature = "browser", target_os = "linux"))]
    pub(crate) fn take_browser_upload_result(&mut self) -> Option<(u64, UploadFiles)> {
        self.browser_upload_result.take()
    }

    pub(super) fn confirm_browser_upload(&mut self, id: u64) -> Task<Message> {
        if let Some(picker) = &mut self.picker {
            match picker.selected_upload() {
                Ok(files) => {
                    self.picker = None;
                    self.browser_upload_result = Some((id, files));
                }
                Err(problem) => picker.problem = Some(problem),
            }
        }
        Task::none()
    }

    pub(super) fn dismiss_browser_upload(&mut self) -> bool {
        let Some(Purpose::Upload { id, .. }) = self.picker.as_ref().map(|p| p.purpose) else {
            return false;
        };
        self.picker = None;
        self.browser_upload_result = Some((id, UploadFiles::default()));
        true
    }
}
