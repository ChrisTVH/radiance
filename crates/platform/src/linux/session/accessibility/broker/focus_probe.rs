//! Nonpolling fallback when native WebKit updates Focused without emitting a
//! source notification. Only the trusted input/controller or focus authority
//! transition supplies a bounded pulse, never an external D-Bus argument.
use super::*;

const COLLECTION: &str = "org.a11y.atspi.Collection";
enum NativeFocus {
    Descendant(OwnedObjectPath),
    DocumentOnly(OwnedObjectPath),
    None,
    Ambiguous,
}
pub(super) struct FocusObservation {
    pub(super) paths: HashSet<OwnedObjectPath>,
    pub(super) preferred: Option<OwnedObjectPath>,
    pub(super) descendant: bool,
}
impl FocusObservation {
    fn empty() -> Self {
        Self {
            paths: HashSet::new(),
            preferred: None,
            descendant: false,
        }
    }
    fn selected(path: OwnedObjectPath, descendant: bool) -> Self {
        Self {
            paths: HashSet::from([path.clone()]),
            preferred: Some(path),
            descendant,
        }
    }
}
impl Core {
    async fn native_focused_match(&self, stamp: Stamp) -> Result<NativeFocus> {
        // Find the genuine current web document through the authenticated
        // native structural wrappers. Never search arbitrary private apps.
        let mounted_document = {
            let s = self.state.lock().expect("broker state");
            if !s.current(stamp, true) || !s.ready {
                return Err(unavailable());
            }
            let docs = s
                .nodes
                .values()
                .filter_map(|node| {
                    if !matches!(node.role, 82 | 95) {
                        return None;
                    }
                    let mut current = node.parent;
                    let mut depth = 0;
                    while let Some(id) = current {
                        if depth >= 6 {
                            return None;
                        }
                        let parent = s.nodes.get(&id)?;
                        if !matches!(parent.role, 20 | 49) {
                            return None;
                        }
                        if parent.parent.is_none() && parent.source != self.anchor.root {
                            return None;
                        }
                        current = parent.parent;
                        depth += 1;
                    }
                    (depth > 0).then_some(node.source.clone())
                })
                .collect::<Vec<_>>();
            if docs.len() == 1 {
                docs.first().cloned()
            } else {
                None
            }
        };
        let doc = if let Some(doc) = mounted_document {
            let role: u32 = decode(&self.call(stamp, false, &doc, A, "GetRole", &()).await?)?;
            let state = self.read_state(stamp, false, &doc).await?;
            if !matches!(role, 82 | 95)
                || !bit(&state, STATE_VISIBLE)
                || !bit(&state, STATE_SHOWING)
            {
                return Err(unavailable());
            }
            doc
        } else {
            let mut pending = vec![(self.anchor.root.clone(), 0usize)];
            let mut visited = HashSet::new();
            let mut documents = Vec::new();
            while let Some((path, depth)) = pending.pop() {
                if depth > 5 || visited.len() >= 12 || !visited.insert(path.clone()) {
                    return Err(unavailable());
                }
                let role: u32 = decode(&self.call(stamp, false, &path, A, "GetRole", &()).await?)?;
                if matches!(role, 82 | 95) {
                    let state = self.read_state(stamp, false, &path).await?;
                    if bit(&state, STATE_VISIBLE) && bit(&state, STATE_SHOWING) {
                        documents.push(path);
                    }
                    continue;
                }
                if !matches!(role, 20 | 49) {
                    return Err(unavailable());
                }
                for child in self.native_children(stamp, false, &path).await? {
                    if self.parent_path(stamp, false, &child).await? != path {
                        return Err(unavailable());
                    }
                    pending.push((child, depth + 1));
                }
            }
            if documents.len() != 1 {
                return Err(unavailable());
            }
            documents.pop().expect("one document")
        };
        // Exact AT-SPI XML signature (aiia{ss}iaiiasib). Native Collection
        // implementation accepts state bitmasks; request only Focused, no
        // text, names, values or arbitrary caller-provided selectors.
        let rule = (
            vec![1i32 << STATE_FOCUSED, 0],
            1i32, // all state criteria
            BTreeMap::<String, String>::new(),
            1i32,
            vec![0i32; 4],
            1i32,
            Vec::<String>::new(),
            1i32,
            false,
        );
        let refs: Vec<RawRef> = decode(
            &self
                .call(
                    stamp,
                    false,
                    &doc,
                    COLLECTION,
                    "GetMatches",
                    &(rule, 1u32, 4i32, true),
                )
                .await?,
        )?;
        // The count limit is a hard budget. A full response may be truncated:
        // never choose a candidate from only part of the focused set.
        if refs.len() >= 4 {
            return Ok(NativeFocus::Ambiguous);
        }
        if refs.is_empty() {
            let state = self.read_state(stamp, false, &doc).await?;
            if bit(&state, STATE_FOCUSED)
                && bit(&state, STATE_VISIBLE)
                && bit(&state, STATE_SHOWING)
            {
                return Ok(NativeFocus::DocumentOnly(doc));
            }
            return Ok(NativeFocus::None);
        }
        if refs.len() == 1 {
            let focus = self
                .source_ref(stamp, false, refs.into_iter().next().expect("one match"))
                .await?;
            let state = self.read_state(stamp, false, &focus).await?;
            if !bit(&state, STATE_FOCUSED)
                || !bit(&state, STATE_VISIBLE)
                || !bit(&state, STATE_SHOWING)
            {
                return Ok(NativeFocus::Ambiguous);
            }
            let role: u32 = decode(&self.call(stamp, false, &focus, A, "GetRole", &()).await?)?;
            return Ok(if !structural_focus_wrapper(role) {
                NativeFocus::Descendant(focus)
            } else if matches!(role, 82 | 95) {
                NativeFocus::DocumentOnly(focus)
            } else {
                NativeFocus::None
            });
        }
        let mut verified = Vec::new();
        for reference in refs {
            let focus = self.source_ref(stamp, false, reference).await?;
            if verified.iter().any(|(path, _, _)| path == &focus) {
                continue;
            }
            let native_state = self.read_state(stamp, false, &focus).await?;
            if !bit(&native_state, STATE_FOCUSED)
                || !bit(&native_state, STATE_VISIBLE)
                || !bit(&native_state, STATE_SHOWING)
            {
                return Ok(NativeFocus::Ambiguous);
            }
            let role: u32 = decode(&self.call(stamp, false, &focus, A, "GetRole", &()).await?)?;
            let mut lineage = vec![focus.clone()];
            let mut current = focus.clone();
            while current != doc {
                if lineage.len() >= 16 {
                    return Ok(NativeFocus::Ambiguous);
                }
                let parent = self.parent_path(stamp, false, &current).await?;
                if lineage.contains(&parent)
                    || !self
                        .native_children(stamp, false, &parent)
                        .await?
                        .contains(&current)
                {
                    return Ok(NativeFocus::Ambiguous);
                }
                lineage.push(parent.clone());
                current = parent;
            }
            verified.push((focus, role, lineage));
        }
        // Multiple Focused flags are valid for ancestors of one focused
        // descendant. Select deepest only with actual same native lineage,
        // never by order of Collection response or among unrelated controls.
        let Some((deepest, role, lineage)) = verified.iter().max_by_key(|(_, _, l)| l.len()) else {
            return Ok(NativeFocus::None);
        };
        if !verified.iter().all(|(path, _, _)| lineage.contains(path)) {
            return Ok(NativeFocus::Ambiguous);
        }
        if !structural_focus_wrapper(*role) {
            Ok(NativeFocus::Descendant(deepest.clone()))
        } else if matches!(*role, 82 | 95) {
            Ok(NativeFocus::DocumentOnly(deepest.clone()))
        } else {
            Ok(NativeFocus::None)
        }
    }
    async fn mount_focused_path(
        self: &Arc<Self>,
        stamp: Stamp,
        path: &OwnedObjectPath,
    ) -> Result<()> {
        // Most reader-discovered nodes are already mounted. If not, prove
        // actual ancestor path then expand at most the necessary branches.
        {
            let s = self.state.lock().expect("broker state");
            if !s.current(stamp, true) || !s.ready {
                return Err(unavailable());
            }
            if s.nodes.values().any(|n| &n.source == path) {
                return Ok(());
            }
        }
        let mut lineage = vec![path.clone()];
        let mut current = path.clone();
        while current != self.anchor.root {
            if lineage.len() >= 16 {
                return Err(unavailable());
            }
            let parent = self.parent_path(stamp, false, &current).await?;
            if lineage.contains(&parent)
                || !self
                    .native_children(stamp, false, &parent)
                    .await?
                    .contains(&current)
            {
                return Err(unavailable());
            }
            lineage.push(parent.clone());
            current = parent;
        }
        let mut parent_id = 1u32;
        for edge in lineage.iter().rev().skip(1) {
            let current_id = {
                let s = self.state.lock().expect("broker state");
                let live = s.stamp(true).ok_or_else(unavailable)?;
                if live.epoch != stamp.epoch
                    || live.authority != stamp.authority
                    || live.focus_serial != stamp.focus_serial
                {
                    return Err(unavailable());
                }
                s.nodes
                    .iter()
                    .find(|(_, n)| &n.source == edge && n.parent == Some(parent_id))
                    .map(|(id, _)| *id)
            };
            if let Some(id) = current_id {
                parent_id = id;
                continue;
            }
            // Core marks the observed changed parent dirty before asynchronous
            // registration. If this outer pulse times out mid-expansion,
            // caller invalidates the publication rather than leaving a torn
            // registered branch. No indefinite task or stale ref.
            self.refresh_children(stamp.epoch, parent_id).await?;
            let s = self.state.lock().expect("broker state");
            let live = s.stamp(true).ok_or_else(unavailable)?;
            if live.epoch != stamp.epoch
                || live.authority != stamp.authority
                || live.focus_serial != stamp.focus_serial
            {
                return Err(unavailable());
            }
            parent_id = s
                .nodes
                .iter()
                .find(|(_, n)| &n.source == edge && n.parent == Some(parent_id))
                .map(|(id, _)| *id)
                .ok_or_else(unavailable)?;
        }
        Ok(())
    }
    pub(super) async fn observe_native_focus(
        self: &Arc<Self>,
        probe_deadline: tokio::time::Instant,
        mount_deadline: tokio::time::Instant,
        allow_document: bool,
    ) -> Result<FocusObservation> {
        let stamp = {
            let s = self.state.lock().expect("broker state");
            if !s.ready {
                return Err(unavailable());
            }
            s.stamp(true).ok_or_else(unavailable)?
        };
        let result =
            tokio::time::timeout_at(probe_deadline, self.native_focused_match(stamp)).await;
        let selected = match result {
            Ok(Ok(NativeFocus::Descendant(path))) => Some((path, true)),
            Ok(Ok(NativeFocus::DocumentOnly(path))) if allow_document => Some((path, false)),
            Ok(Ok(NativeFocus::Ambiguous)) => return Err(unavailable()),
            Ok(Ok(NativeFocus::None | NativeFocus::DocumentOnly(_))) => {
                return Ok(FocusObservation::empty());
            }
            _ => {
                // A transport failure/unsupported Collection can use only
                // the complete small known mounted nonstructural candidate
                // set; actual ambiguity above never falls back to guessing.
                let s = self.state.lock().expect("broker state");
                if !s.current(stamp, true) {
                    return Err(unavailable());
                }
                let paths = s
                    .nodes
                    .values()
                    .filter(|n| {
                        !structural_focus_wrapper(n.role)
                            && (bit(&n.state, STATE_FOCUSABLE) || bit(&n.state, STATE_FOCUSED))
                    })
                    .map(|n| n.source.clone())
                    .collect::<HashSet<_>>();
                if paths.len() > 16 {
                    return Err(unavailable());
                }
                return Ok(FocusObservation {
                    paths,
                    preferred: None,
                    descendant: false,
                });
            }
        };
        let (path, descendant) = selected.ok_or_else(unavailable)?;
        // Mount only the actual verified focused native lineage if needed.
        // Timeout while mounting invalidates the dirty publication rather
        // than leaving a partially registered branch.
        match tokio::time::timeout_at(mount_deadline, self.mount_focused_path(stamp, &path)).await {
            Ok(result) => result?,
            Err(_) => {
                self.invalidate();
                return Err(unavailable());
            }
        }
        let s = self.state.lock().expect("broker state");
        let live = s.stamp(true).ok_or_else(unavailable)?;
        if live.epoch != stamp.epoch
            || live.authority != stamp.authority
            || live.focus_serial != stamp.focus_serial
            || !s.nodes.values().any(|n| n.source == path)
        {
            return Err(unavailable());
        }
        Ok(FocusObservation::selected(path, descendant))
    }
}
