//! Handle the credential dialog and keyring responses.

use super::super::{App, Task};
use super::Message;

impl App {
    pub(super) fn update_credentials(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::OpenSiteCredentials(id) => return self.open_site_credentials(id),
            Message::SiteUsernameChanged(username) => {
                if username.len() <= 512 {
                    self.edit_site_credentials(|prompt| prompt.username = username);
                }
            }
            Message::SitePasswordChanged(password) => {
                if password.len() <= 4096 {
                    self.edit_site_credentials(|prompt| prompt.password = password);
                }
            }
            Message::SiteRememberChanged(remember) => {
                self.edit_site_credentials(|prompt| prompt.remember = remember);
            }
            Message::SiteRememberSessionChanged(remember) => {
                self.edit_site_credentials(|prompt| prompt.remember_session = remember);
            }
            Message::ToggleSitePassword => self.toggle_site_password(),
            Message::SiteFocusPassword => {
                return iced::widget::operation::focus(
                    crate::ui::dialogs::credentials::PASSWORD_FIELD,
                );
            }
            Message::SiteFieldPressed { password } => {
                if self.site_prompt.is_some() {
                    return iced::advanced::widget::operate(
                        crate::ui::dialogs::credentials::clear_other_field(password),
                    )
                    .discard();
                }
            }
            Message::SubmitSiteCredentials => return self.submit_site_credentials(),
            Message::CloseSiteCredentials => {
                self.close_site_credentials();
            }
            Message::ForgetSiteCredentials(id) => return self.forget_site_credentials(id),
            Message::UseSavedSiteCredentials => return self.use_saved_site_credentials(),
            Message::SitePasswordLoaded(token, password) => {
                return self.site_password_loaded(token, password);
            }
            Message::SitePasswordStored(rule, saved) => {
                return self.site_password_stored(rule, saved);
            }
            Message::SitePasswordErased(erased) => self.site_auth.settings_error |= !erased,
            Message::SiteForgetFinished(id, erased) => self.site_forget_finished(id, erased),
            _ => unreachable!("router only passes credentials messages"),
        }
        Task::none()
    }
}
