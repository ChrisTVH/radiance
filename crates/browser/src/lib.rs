//! Browser policy, filtering and session coordination, independent of the desktop UI.
#![forbid(unsafe_code)]

#[cfg(feature = "blocking")]
mod filters;
mod profiles;
#[cfg(feature = "blocking")]
mod subscriptions;

#[cfg(feature = "blocking")]
pub use filters::{BlockingError, BlockingRules};
pub use profiles::{
    Profile, ProfileCatalog, ProfileColor, ProfileDraft, ProfileMode, ProfileStore, SessionProfile,
};
#[cfg(feature = "blocking")]
pub use subscriptions::{FilterCatalog, FilterLanguage, PreparedUpdate, UpdateError};

#[cfg(all(feature = "webkit", target_os = "linux"))]
pub use radiance_platform::browser::{Browser, BrowserError, Download, gtk, webkit};

/// Initialize a private browser session with previously compiled protection.
/// Compile the lists outside the UI thread before calling this on GTK's main thread.
#[cfg(all(feature = "webkit", target_os = "linux"))]
pub async fn open_ephemeral(
    rules: &BlockingRules,
    on_download: impl Fn(&Download, &str) + 'static,
) -> Result<Browser, BrowserError> {
    open_profile(rules, SessionProfile::Ephemeral, on_download).await
}

/// Open an isolated WebKit session for a selected profile.
#[cfg(all(feature = "webkit", target_os = "linux"))]
pub async fn open_profile(
    rules: &BlockingRules,
    profile: SessionProfile,
    on_download: impl Fn(&Download, &str) + 'static,
) -> Result<Browser, BrowserError> {
    match profile {
        SessionProfile::Ephemeral => Browser::new_ephemeral(rules.json(), on_download).await,
        SessionProfile::Persistent(lease) => {
            Browser::new_persistent(rules.json(), lease, on_download).await
        }
    }
}

/// Activate a prepared update only after WebKit accepts its native rules. The
/// caller prepares the network update on a worker thread, not GTK's main thread.
#[cfg(all(feature = "webkit", target_os = "linux"))]
pub async fn apply_update(
    browser: &mut Browser,
    catalog: &mut FilterCatalog,
    update: PreparedUpdate,
) -> Result<(), UpdateError> {
    catalog.check_update(&update)?;
    let prepared = if let Some(rules) = update.rules() {
        Some(
            browser
                .prepare_filters(rules.json())
                .await
                .map_err(UpdateError::Native)?,
        )
    } else {
        None
    };
    catalog.commit_verified(update)?;
    if let Some(filter) = prepared {
        browser.activate_filters(filter);
    }
    Ok(())
}
