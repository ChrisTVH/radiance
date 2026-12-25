use super::{App, Category, Entry, SortColumn, State, StatusFilter, status_rank};
use std::{sync::Arc, time::SystemTime};

#[derive(Clone, Eq, PartialEq, Ord, PartialOrd)]
enum SortKey {
    Text(String),
    Type(Option<usize>),
    Size(Option<u64>),
    Status(u8),
    LastAttempt(Option<SystemTime>),
}

fn sort_key(column: SortColumn, entry: &Entry) -> SortKey {
    match column {
        SortColumn::Name => SortKey::Text(entry.name.to_lowercase()),
        SortColumn::Type => SortKey::Type(
            Category::ALL
                .iter()
                .position(|&value| value == entry.category),
        ),
        SortColumn::Size => SortKey::Size(entry.transfer.progress().total()),
        SortColumn::Status => SortKey::Status(status_rank(entry.transfer.state())),
        SortColumn::LastAttempt => SortKey::LastAttempt(entry.transfer.last_attempt()),
        SortColumn::Description => SortKey::Text(entry.description.to_lowercase()),
    }
}

#[derive(Default)]
pub(super) struct HistoryProjection {
    settings: Option<Settings>,
    inputs: Vec<Input>,
    order: Arc<[usize]>,
}

#[derive(Eq, PartialEq)]
struct Settings {
    filter: StatusFilter,
    category: Option<Category>,
    query: String,
    sort: SortColumn,
    descending: bool,
}

impl Settings {
    fn matches(&self, app: &App) -> bool {
        self.filter == app.filter
            && self.category == app.category
            && self.query == app.query
            && self.sort == app.sort
            && self.descending == app.descending
    }

    fn watches_name(&self) -> bool {
        !self.query.trim().is_empty() || self.sort == SortColumn::Name
    }

    fn watches_description(&self) -> bool {
        !self.query.trim().is_empty() || self.sort == SortColumn::Description
    }
}

#[derive(Eq, PartialEq)]
struct ScalarInput {
    id: super::DownloadId,
    category: Option<Category>,
    status: Option<u8>,
    size: Option<u64>,
    date: Option<SystemTime>,
}

impl ScalarInput {
    fn new(entry: &Entry, settings: &Settings) -> Self {
        let state = entry.transfer.state();
        let status = if settings.sort == SortColumn::Status {
            Some(status_rank(state))
        } else if settings.filter != StatusFilter::All {
            Some(u8::from(state == State::Completed))
        } else {
            None
        };
        Self {
            id: entry.transfer.id(),
            category: (settings.category.is_some() || settings.sort == SortColumn::Type)
                .then_some(entry.category),
            status,
            size: (settings.sort == SortColumn::Size)
                .then(|| entry.transfer.progress().total())
                .flatten(),
            date: (settings.sort == SortColumn::LastAttempt)
                .then(|| entry.transfer.last_attempt())
                .flatten(),
        }
    }
}

struct Input {
    scalars: ScalarInput,
    name: Option<String>,
    description: Option<String>,
}

impl HistoryProjection {
    pub(super) fn order(&mut self, app: &App) -> Arc<[usize]> {
        // Entries are deliberately still editable by the transfer and history
        // paths. Check precisely the inputs of the active projection instead of
        // relying on each caller to keep a separate revision in sync.
        if let Some(settings) = self
            .settings
            .as_ref()
            .filter(|settings| settings.matches(app))
        {
            let name = settings.watches_name();
            let description = settings.watches_description();
            if self.inputs.len() == app.entries.len()
                && self.inputs.iter().zip(&app.entries).all(|(old, entry)| {
                    old.scalars == ScalarInput::new(entry, settings)
                        && (!name || old.name.as_deref() == Some(entry.name.as_str()))
                        && (!description
                            || old.description.as_deref() == Some(entry.description.as_str()))
                })
            {
                return Arc::clone(&self.order);
            }
        }
        let settings = Settings {
            filter: app.filter,
            category: app.category,
            query: app.query.clone(),
            sort: app.sort,
            descending: app.descending,
        };
        let query = settings.query.trim().to_lowercase();
        let mut order: Vec<_> = app
            .entries
            .iter()
            .enumerate()
            .filter_map(|(index, entry)| app.matches_history(entry, &query).then_some(index))
            .collect();
        order.sort_by_cached_key(|&index| {
            let entry = &app.entries[index];
            (sort_key(settings.sort, entry), entry.transfer.id().0)
        });
        if settings.descending {
            order.reverse();
        }
        let name = settings.watches_name();
        let description = settings.watches_description();
        self.inputs = app
            .entries
            .iter()
            .map(|entry| Input {
                scalars: ScalarInput::new(entry, &settings),
                name: name.then(|| entry.name.clone()),
                description: description.then(|| entry.description.clone()),
            })
            .collect();
        self.settings = Some(settings);
        self.order = Arc::from(order);
        Arc::clone(&self.order)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::worker::Engine;
    use radiance_core::download::{Command, Download, DownloadId, Event};

    fn entry(id: u64, name: &str) -> Entry {
        let mut transfer = Download::restore_history(
            DownloadId(id),
            0,
            None,
            None,
            State::Paused(radiance_core::download::PauseReason::Shutdown),
        )
        .unwrap();
        transfer
            .command(Command::Resume, SystemTime::UNIX_EPOCH)
            .unwrap();
        Entry {
            transfer,
            name: name.into(),
            category: Category::Archive,
            description: String::new(),
            single_attempt: false,
            category_override: None,
            retained: None,
            path: None,
            telemetry: Default::default(),
        }
    }

    #[test]
    fn projection_reuses_unrelated_updates_but_refreshes_relevant_fields() {
        let mut app = App::with_profile(Engine::Real, None);
        app.entries = vec![entry(1, "Zulu"), entry(2, "alpha")];
        app.sort = SortColumn::Name;
        app.descending = false;
        let old = app.history_order();
        assert_eq!(&*old, &[1, 0]);

        app.entries[0].description = "not part of this query or sort".into();
        app.entries[0].category = Category::Music;
        assert!(Arc::ptr_eq(&old, &app.history_order()));

        app.entries[0].name = "Alpha".into();
        let renamed = app.history_order();
        assert_eq!(&*renamed, &[0, 1]);
        assert!(!Arc::ptr_eq(&old, &renamed));

        app.descending = true;
        assert_eq!(&*app.history_order(), &[1, 0]);
        app.query = "not part".into();
        assert_eq!(&*app.history_order(), &[0]);
        app.category = Some(Category::Archive);
        assert!(app.history_order().is_empty());
        app.entries[0].category = Category::Archive;
        assert_eq!(&*app.history_order(), &[0]);
        app.entries[0].description.clear();
        assert!(app.history_order().is_empty());
        app.query.clear();

        app.sort = SortColumn::Size;
        let before = app.history_order();
        let attempt = app.entries[0].transfer.active_attempt().unwrap();
        app.entries[0]
            .transfer
            .event(
                Event::Progress {
                    attempt,
                    received: 1,
                    total: Some(40),
                },
                SystemTime::UNIX_EPOCH,
            )
            .unwrap();
        let after = app.history_order();
        assert!(!Arc::ptr_eq(&before, &after));
        assert_eq!(&*after, &[0, 1]);
        app.entries.remove(0);
        assert_eq!(&*app.history_order(), &[0]);
    }
}
