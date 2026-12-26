//! Source-device topology delta. Demand-driven, one bounded worker; native
//! notifications are wake hints, not authoritative data.
use super::*;

impl Core {
    fn retire_ids(nodes: &mut BTreeMap<u32, Node>, first: u32, retired: &mut Vec<u32>) {
        let mut pending = vec![first];
        while let Some(id) = pending.pop() {
            if let Some(n) = nodes.remove(&id) {
                pending.extend(n.children);
                retired.push(id);
            }
        }
    }
    pub(super) async fn refresh_children(
        self: &Arc<Self>,
        epoch: u64,
        id: u32,
    ) -> Result<Vec<u32>> {
        let _permit = self.ingress.try_acquire().map_err(|_| unavailable())?;
        self.refresh_children_before(epoch, id, tokio::time::Instant::now() + BUILD)
            .await
    }

    // Caller already holds ingress admission. The deadline includes waiting
    // for the mutation worker. Timeout during mutation invalidates the scope.
    pub(super) async fn refresh_children_before(
        self: &Arc<Self>,
        epoch: u64,
        id: u32,
        deadline: tokio::time::Instant,
    ) -> Result<Vec<u32>> {
        let lock_deadline = deadline.min(tokio::time::Instant::now() + RPC);
        let _worker = tokio::time::timeout_at(lock_deadline, self.refresh_dispatch.lock())
            .await
            .map_err(|_| unavailable())?;
        let results = tokio::time::timeout_at(deadline, self.refresh_inner(epoch, id)).await;
        match results {
            Ok(Ok(ids)) => Ok(ids),
            Ok(Err(e)) => Err(e),
            Err(_) => {
                self.invalidate();
                Err(unavailable())
            }
        }
    }
    async fn refresh_inner(self: &Arc<Self>, epoch: u64, id: u32) -> Result<Vec<u32>> {
        let (stamp, parent, geo) = self.get(epoch, id, false)?;
        self.check_ancestry(stamp, id, false).await?;
        if parent.role == 40 {
            return Ok(Vec::new());
        }
        let desired = self.native_children(stamp, false, &parent.source).await?;
        let (before, mut working, policy, next, revision, initial) = {
            let mut s = self.state.lock().expect("broker state");
            if !s.ready || !s.current(stamp, false) {
                return Err(unavailable());
            }
            let old = s.nodes.get(&id).ok_or_else(unavailable)?.children.clone();
            let old_sources = old
                .iter()
                .map(|id| s.nodes.get(id).map(|n| n.source.clone()))
                .collect::<Option<Vec<_>>>()
                .ok_or_else(unavailable)?;
            let initial = !s.nodes.get(&id).ok_or_else(unavailable)?.expanded;
            if desired == old_sources {
                s.nodes.get_mut(&id).ok_or_else(unavailable)?.expanded = true;
                return Ok(old);
            }
            let next = s.gate.changed().ok_or_else(unavailable)?;
            s.dirty.insert(id);
            let policy = s.policy.clone().ok_or_else(unavailable)?;
            (old, s.nodes.clone(), policy, s.next_id, next, initial)
        };
        // All replies using earlier stamps are stale; descendants dirty while
        // registration is in progress. Preserve unaffected node identities.
        let result = async {
            let existing: HashMap<_, _> = before
                .iter()
                .map(|c| (working[c].source.clone(), *c))
                .collect();
            let mut retired = Vec::new();
            for child in &before {
                if !desired.contains(&working[child].source) {
                    Self::retire_ids(&mut working, *child, &mut retired);
                }
            }
            // Invalidate ancestor text/hypertext grants whose content may
            // depend on this replaced branch; do not leave old text readable.
            if !initial {
                let mut ancestor = Some(id);
                let mut invalid_text = HashSet::new();
                while let Some(a) = ancestor {
                    let n = working.get_mut(&a).ok_or_else(unavailable)?;
                    invalid_text.insert(a);
                    n.text = None;
                    n.hypertext = None;
                    ancestor = n.parent;
                }
                for n in working.values_mut() {
                    if n.link.is_some_and(|l| invalid_text.contains(&l.0)) {
                        n.link = None;
                    }
                }
            }
            let mut requests = Vec::new();
            let mut retained = Vec::new();
            for path in &desired {
                if self.parent_path(revision, false, path).await? != parent.source {
                    return Err(unavailable());
                }
                if let Some(c) = existing.get(path) {
                    let n = working.get(c).ok_or_else(unavailable)?;
                    let role: u32 =
                        decode(&self.call(revision, false, path, A, "GetRole", &()).await?)?;
                    self.read_state(revision, false, path).await?;
                    if role != n.role {
                        return Err(unavailable());
                    }
                    retained.push(*c);
                } else {
                    requests.push((path.clone(), Some(id), 1));
                }
            }
            let existing_ids: HashSet<_> = working.keys().copied().collect();
            working.get_mut(&id).ok_or_else(unavailable)?.children = retained;
            requests.reverse();
            let helper = Broker { core: self.clone() };
            working = helper
                .discover_branches(revision, geo, policy.borrow(), working, requests, next)
                .await?;
            let paths: HashMap<_, _> = working
                .iter()
                .map(|(id, n)| (n.source.clone(), *id))
                .collect();
            let ids = desired
                .iter()
                .map(|p| paths.get(p).copied())
                .collect::<Option<Vec<_>>>()
                .ok_or_else(unavailable)?;
            {
                let n = working.get_mut(&id).ok_or_else(unavailable)?;
                n.children = ids.clone();
                n.expanded = true;
            }
            if self
                .native_children(revision, false, &parent.source)
                .await?
                != desired
            {
                return Err(unavailable());
            }
            let added = working
                .keys()
                .copied()
                .filter(|n| !existing_ids.contains(n))
                .collect::<Vec<_>>();
            let objects = &mut *self.lifecycle.lock().await;
            if objects.len() + added.len() > MAX_NODES * 2 {
                return Err(unavailable());
            }
            for new in &added {
                self.register(epoch, *new, &working[new], objects).await?;
            }
            // Check observed source list again after endpoint registration.
            if self
                .native_children(revision, false, &parent.source)
                .await?
                != desired
            {
                return Err(unavailable());
            }
            {
                let mut s = self.state.lock().expect("broker state");
                if !s.ready || !s.current(revision, false) {
                    return Err(unavailable());
                }
                s.next_id = s.next_id.max(working.keys().copied().max().unwrap_or(0));
                s.nodes = working;
                s.dirty.remove(&id);
                if added.iter().any(|id| {
                    s.nodes
                        .get(id)
                        .is_some_and(|n| bit(&n.state, STATE_FOCUSED))
                }) {
                    self.focus_wakeup.notify_one();
                }
            }
            // All retired references now fail synchronously. Remove only
            // changed direct children in ChildrenChanged, descendants defunct.
            if !initial {
                for old in before.iter().filter(|n| !ids.contains(n)) {
                    self.emit_delta(epoch, id, "remove", *old, -1).await?;
                }
                for (index, new) in ids.iter().enumerate().filter(|(_, n)| !before.contains(n)) {
                    self.emit_delta(epoch, id, "add", *new, index as i32)
                        .await?;
                }
            }
            // Do not wait for an endpoint's currently executing interface
            // lock while the parent interface is executing a D-Bus request.
            if !retired.is_empty() {
                let core = self.clone();
                tokio::spawn(async move {
                    core.cleanup_retired(epoch, &retired).await;
                });
            }
            Ok(ids)
        }
        .await;
        // A torn or ambiguous native topology never remains partially live.
        if result.is_err() {
            self.invalidate();
        }
        result
    }
    async fn emit_delta(
        &self,
        epoch: u64,
        id: u32,
        kind: &str,
        target: u32,
        index: i32,
    ) -> Result<()> {
        let value = Variant::from(local_ref(self, epoch, target));
        let body = (
            kind,
            index,
            0_i32,
            value,
            BTreeMap::<String, Variant<'_>>::new(),
        );
        bounded(self.public.emit_signal(
            None::<&str>,
            public_path(epoch, id).as_str(),
            "org.a11y.atspi.Event.Object",
            "ChildrenChanged",
            &body,
        ))
        .await
    }
    async fn cleanup_retired(&self, epoch: u64, ids: &[u32]) {
        let mut objects = self.lifecycle.lock().await;
        for id in ids {
            let path = public_path(epoch, *id);
            if let Some(i) = objects.iter().position(|o| o.0 == path) {
                let (_, component, action, metadata) = objects[i].clone();
                let body = (
                    "defunct",
                    1_i32,
                    0_i32,
                    Variant::from(0_i32),
                    BTreeMap::<String, Variant<'_>>::new(),
                );
                let _ = bounded(self.public.emit_signal(
                    None::<&str>,
                    path.as_str(),
                    "org.a11y.atspi.Event.Object",
                    "StateChanged",
                    &body,
                ))
                .await;
                let server = self.public.object_server();
                macro_rules! remove {
                    ($ty:ty) => {
                        let _ =
                            tokio::time::timeout(RPC, server.remove::<$ty, _>(path.as_str())).await;
                    };
                }
                if metadata & 1 != 0 {
                    remove!(text::ReadText);
                }
                if metadata & 2 != 0 {
                    remove!(document::ReadDocument);
                }
                if metadata & 4 != 0 {
                    remove!(document::ReadHypertext);
                }
                if metadata & 16 != 0 {
                    remove!(collection::Collection);
                }
                if metadata & 8 != 0 {
                    remove!(document::ReadHyperlink);
                }
                if action {
                    remove!(Actions);
                }
                if component {
                    remove!(Component);
                }
                // If timeout occurs keep object tracked for later retirement.
                if matches!(
                    tokio::time::timeout(RPC, server.remove::<Accessible, _>(path.as_str())).await,
                    Ok(Ok(_))
                ) {
                    objects.remove(i);
                }
            }
        }
    }
}
