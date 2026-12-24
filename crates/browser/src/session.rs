//! Open native browser sessions and activate verified content filters.
use crate::{
    BlockingRules, Browser, BrowserError, Download, FilterCatalog, PreparedFilter, PreparedUpdate,
    SessionProfile, UpdateError,
};

/// Initialize a private browser session with previously compiled protection.
/// Compile the lists outside the UI thread before calling this on GTK's main thread.
pub async fn open_ephemeral(
    rules: &BlockingRules,
    on_download: impl Fn(&Download, &str) + 'static,
) -> Result<Browser, BrowserError> {
    open_profile(rules, SessionProfile::Ephemeral, on_download).await
}

/// Open an isolated WebKit session for a selected profile.
pub async fn open_profile(
    rules: &BlockingRules,
    profile: SessionProfile,
    on_download: impl Fn(&Download, &str) + 'static,
) -> Result<Browser, BrowserError> {
    let filter = prepare_protection(rules).await?;
    open_prepared_profile(filter, profile, on_download)
}

/// Prepare native filters and their locally generated scriptlets together.
pub async fn prepare_protection(rules: &BlockingRules) -> Result<PreparedFilter, BrowserError> {
    Ok(Browser::prepare_rule_parts(rules.native_parts())
        .await?
        .with_scriptlet_source(rules.scriptlet_source()))
}

/// Prepare from a private native cache when available; scriptlets are always
/// regenerated from the current verified filter rules.
pub async fn prepare_protection_cached(
    rules: &BlockingRules,
    directory: Option<&std::path::Path>,
) -> Result<PreparedFilter, BrowserError> {
    if let Some(directory) = directory {
        Ok(
            Browser::prepare_rule_parts_cached(rules.native_parts(), directory)
                .await?
                .with_scriptlet_source(rules.scriptlet_source()),
        )
    } else {
        prepare_protection(rules).await
    }
}

/// Open a fresh profile without recompiling a filter already verified by WebKit.
pub fn open_prepared_profile(
    filter: PreparedFilter,
    profile: SessionProfile,
    on_download: impl Fn(&Download, &str) + 'static,
) -> Result<Browser, BrowserError> {
    let lease = match profile {
        SessionProfile::Ephemeral => None,
        SessionProfile::Persistent(lease) => Some(lease),
    };
    Browser::from_filter(filter, lease, on_download)
}

/// Activate a prepared update only after WebKit accepts its native rules. The
/// caller prepares the network update on a worker thread, not GTK's main thread.
pub async fn apply_update(
    browser: &Browser,
    catalog: &mut FilterCatalog,
    update: PreparedUpdate,
) -> Result<(), UpdateError> {
    catalog.check_update(&update)?;
    let prepared = if let Some(rules) = update.rules() {
        Some(
            browser
                .prepare_filter_parts(rules.native_parts())
                .await
                .map_err(UpdateError::Native)?
                .with_scriptlet_source(rules.scriptlet_source()),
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
