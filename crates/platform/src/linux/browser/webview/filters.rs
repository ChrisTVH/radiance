//! Compile and activate filters independently of rendering and navigation.
use super::{Browser, BrowserError, filter_cache::CacheSlot};
use std::{fs::Permissions, io, os::unix::fs::PermissionsExt, path::Path, rc::Rc};
use tempfile::TempDir;
use webkit6::{UserContentFilterStore, glib, gtk};

/// A fully compiled candidate, still independent of the active WebView.
#[derive(Clone)]
pub struct PreparedFilter {
    pub(super) store: Rc<FilterStore>,
    pub(super) filters: Vec<webkit6::UserContentFilter>,
    pub(super) scriptlet: Option<webkit6::UserScript>,
}

pub(super) enum FilterStore {
    Temporary(TempDir),
    Cached(CacheSlot),
}

impl FilterStore {
    fn path(&self) -> &Path {
        match self {
            Self::Temporary(dir) => dir.path(),
            Self::Cached(slot) => slot.path(),
        }
    }
}

impl PreparedFilter {
    /// Only trusted, locally generated scriptlets may call this API.
    pub fn with_scriptlet_source(mut self, source: Option<&str>) -> Self {
        self.scriptlet = source.map(|source| {
            webkit6::UserScript::new(
                source,
                webkit6::UserContentInjectedFrames::AllFrames,
                webkit6::UserScriptInjectionTime::Start,
                &[],
                &[],
            )
        });
        self
    }
}

impl Browser {
    /// Compile a portable WebKit filter once without opening a browsing session.
    pub async fn prepare_rules(native_rules: &[u8]) -> Result<PreparedFilter, BrowserError> {
        gtk::init().map_err(BrowserError::Initialize)?;
        compile_filters(std::iter::once(native_rules)).await
    }

    /// Compile all partitions atomically before exposing any of them.
    pub async fn prepare_rule_parts(parts: &[Vec<u8>]) -> Result<PreparedFilter, BrowserError> {
        gtk::init().map_err(BrowserError::Initialize)?;
        compile_filters(parts.iter().map(Vec::as_slice)).await
    }

    /// Reuse a verified native group from a private, application-owned cache.
    /// An unavailable or invalid cache is an optimization miss, never a reason
    /// to start an unprotected browser.
    pub async fn prepare_rule_parts_cached(
        parts: &[Vec<u8>],
        directory: &Path,
    ) -> Result<PreparedFilter, BrowserError> {
        gtk::init().map_err(BrowserError::Initialize)?;
        // WebKit objects stay on GTK. The cache can read hundreds of MiB
        // and fsync files; neither operation may block the render/input loop.
        let directory = directory.to_owned();
        if let Some(key) = CacheSlot::input_key(parts)
            && let Ok(Some(slot)) =
                gtk::gio::spawn_blocking(move || CacheSlot::acquire_key(&directory, key)).await
            && let Ok(prepared) = prepare_cached_slot(slot, parts).await
        {
            return Ok(prepared);
        }
        compile_filters(parts.iter().map(Vec::as_slice)).await
    }

    /// Compile a replacement without touching the active filters.
    pub async fn prepare_filters(
        &self,
        native_rules: &[u8],
    ) -> Result<PreparedFilter, BrowserError> {
        compile_filters(std::iter::once(native_rules)).await
    }

    /// Compile all replacement partitions without touching the active filters.
    pub async fn prepare_filter_parts(
        &self,
        parts: &[Vec<u8>],
    ) -> Result<PreparedFilter, BrowserError> {
        compile_filters(parts.iter().map(Vec::as_slice)).await
    }

    pub fn activate_filters(&self, prepared: PreparedFilter) {
        self.session.activate_filters(prepared);
    }
}

// A single slot stays exclusively leased until the native group is prepared.
// Even a hit from an older Radiance may contain surplus partitions; normalize
// that slot without touching other generations or blocking GTK on disk I/O.
pub(super) async fn prepare_cached_slot(
    slot: CacheSlot,
    parts: &[Vec<u8>],
) -> Result<PreparedFilter, BrowserError> {
    let count = parts.len();
    let join_error =
        || BrowserError::FilterStorage(io::Error::other("Native filter cache worker stopped"));
    let (mut slot, was_hit, obsolete) = gtk::gio::spawn_blocking(move || {
        let mut slot = slot;
        let was_hit = slot.hit();
        let obsolete = slot.obsolete_parts(count)?;
        if !was_hit || !obsolete.is_empty() {
            slot.invalidate()?;
        }
        Ok::<_, io::Error>((slot, was_hit, obsolete))
    })
    .await
    .map_err(|_| join_error())?
    .map_err(BrowserError::FilterStorage)?;

    if !obsolete.is_empty() {
        let store = native_store(slot.path())?;
        for index in obsolete {
            store
                .remove_future(&identifier(index))
                .await
                .map_err(BrowserError::FilterCompile)?;
        }
    }

    // Loading every partition is required, even on a cache hit.
    let cached = if was_hit {
        load_cached(&slot, count).await.ok()
    } else {
        None
    };
    let filters = if let Some(filters) = cached {
        filters
    } else {
        if slot.hit() {
            slot = gtk::gio::spawn_blocking(move || {
                let mut slot = slot;
                slot.invalidate().map(|()| slot)
            })
            .await
            .map_err(|_| join_error())?
            .map_err(BrowserError::FilterStorage)?;
        }
        save_parts(slot.path(), parts.iter().map(Vec::as_slice)).await?
    };
    if !slot.hit() {
        slot = gtk::gio::spawn_blocking(move || {
            let mut slot = slot;
            if !slot.obsolete_parts(count)?.is_empty() {
                return Err(io::Error::other("Obsolete native filters remain"));
            }
            // Publication failure remains an optimization miss. The live
            // verified group still holds the slot lease until retirement.
            let _ = slot.publish();
            Ok::<_, io::Error>(slot)
        })
        .await
        .map_err(|_| join_error())?
        .map_err(BrowserError::FilterStorage)?;
    }
    Ok(PreparedFilter {
        store: Rc::new(FilterStore::Cached(slot)),
        filters,
        scriptlet: None,
    })
}

fn native_store(path: &Path) -> Result<UserContentFilterStore, BrowserError> {
    let path = path.to_str().ok_or_else(|| {
        BrowserError::FilterStorage(io::Error::new(
            io::ErrorKind::InvalidData,
            "Native filter path is not valid UTF-8",
        ))
    })?;
    Ok(UserContentFilterStore::new(path))
}

fn identifier(index: usize) -> String {
    format!("radiance-content-blocking-{index}")
}

async fn load_cached(
    slot: &CacheSlot,
    count: usize,
) -> Result<Vec<webkit6::UserContentFilter>, BrowserError> {
    let store = native_store(slot.path())?;
    let mut filters = Vec::with_capacity(count);
    for index in 0..count {
        filters.push(
            store
                .load_future(&identifier(index))
                .await
                .map_err(BrowserError::FilterCompile)?,
        );
    }
    Ok(filters)
}

async fn save_parts<'a>(
    path: &Path,
    parts: impl IntoIterator<Item = &'a [u8]>,
) -> Result<Vec<webkit6::UserContentFilter>, BrowserError> {
    let store = native_store(path)?;
    let mut filters = Vec::new();
    for (index, native_rules) in parts.into_iter().enumerate() {
        filters.push(
            store
                .save_future(&identifier(index), &glib::Bytes::from(native_rules))
                .await
                .map_err(BrowserError::FilterCompile)?,
        );
    }
    if filters.is_empty() {
        return Err(BrowserError::FilterStorage(io::Error::new(
            io::ErrorKind::InvalidInput,
            "No native rule partitions",
        )));
    }
    Ok(filters)
}

async fn compile_filters<'a>(
    parts: impl IntoIterator<Item = &'a [u8]>,
) -> Result<PreparedFilter, BrowserError> {
    let store = FilterStore::Temporary(
        tempfile::Builder::new()
            .prefix("radiance-webkit-filters-")
            .permissions(Permissions::from_mode(0o700))
            .tempdir()
            .map_err(BrowserError::FilterStorage)?,
    );
    let filters = save_parts(store.path(), parts).await?;
    Ok(PreparedFilter {
        store: Rc::new(store),
        filters,
        scriptlet: None,
    })
}
