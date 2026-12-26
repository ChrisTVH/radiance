//! Bounded, read-only native structural navigation. Only two explicitly
//! supported rules; never pass arbitrary public selectors through to WebKit.
use super::*;
use tokio::time::{Instant, timeout_at};
pub(super) const COLLECTION: &str = "org.a11y.atspi.Collection";
const MAX_MATCHES: i32 = 16;
type MatchRule = (
    Vec<i32>,
    i32,
    BTreeMap<String, String>,
    i32,
    Vec<i32>,
    i32,
    Vec<String>,
    i32,
    bool,
);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Query {
    Heading,
    FocusableLink,
}
impl Query {
    fn role(self) -> u32 {
        match self {
            Self::Heading => 83,
            Self::FocusableLink => 88,
        }
    }
    fn rule(self) -> MatchRule {
        let mut roles = vec![0; 4];
        roles[self.role() as usize / 32] = 1 << (self.role() % 32);
        (
            vec![
                if self == Self::FocusableLink {
                    1 << STATE_FOCUSABLE
                } else {
                    0
                },
                0,
            ],
            1,
            BTreeMap::new(),
            1,
            roles,
            2, // any of one role
            Vec::new(),
            1,
            false,
        )
    }
    fn parse(mut rule: MatchRule, sort: u32, count: i32, traverse: bool) -> Result<(Self, i32)> {
        if sort != 1 || count < 0 || !traverse {
            return Err(unsupported());
        }
        // libatspi 2.62 serializes five 32-bit role words (for 160 roles).
        // Accept only zero padding in its fifth word; retain the strict
        // rule comparison and regenerate the already tested native selector.
        if rule.4.len() == 5 && rule.4.last() == Some(&0) {
            rule.4.pop();
        }
        let query = [Self::Heading, Self::FocusableLink]
            .into_iter()
            .find(|q| {
                let mut expected = q.rule();
                // ALL and ANY are equivalent for a single role.
                expected.5 = rule.5;
                matches!(rule.5, 1 | 2) && expected == rule
            })
            .ok_or_else(unsupported)?;
        Ok((
            query,
            if count == 0 {
                MAX_MATCHES
            } else {
                count.min(MAX_MATCHES)
            },
        ))
    }
    fn matches(self, role: u32, state: &[u32]) -> bool {
        self.role() == role
            && bit(state, STATE_VISIBLE)
            && bit(state, STATE_SHOWING)
            && !bit(state, STATE_EDITABLE)
            && (self != Self::FocusableLink || bit(state, STATE_FOCUSABLE))
    }
}

pub(super) struct Collection(pub(super) Object);

impl Collection {
    fn same_scope(&self, initial: Stamp) -> Result<(Stamp, Node, Geometry)> {
        let data = self.0.node()?;
        let current = data.0;
        if current.epoch != initial.epoch
            || current.authority != initial.authority
            || current.focus_serial != initial.focus_serial
            || !data.1.collection
        {
            return Err(unavailable());
        }
        Ok(data)
    }

    // Prove the current native chain from a match back to this document, not
    // merely to the same private owner's app. Every ancestor beneath the
    // document is visible and non-protected. Do not mount a hidden candidate.
    async fn lineage(
        &self,
        stamp: Stamp,
        doc: &Node,
        geometry: Geometry,
        path: OwnedObjectPath,
        query: Query,
    ) -> Result<Option<Vec<OwnedObjectPath>>> {
        let core = &self.0.core;
        let mut current = path;
        let mut lineage = Vec::new();
        while current != doc.source {
            if lineage.len() >= 16 || lineage.contains(&current) {
                return Err(unavailable());
            }
            let role: u32 = decode(&core.call(stamp, false, &current, A, "GetRole", &()).await?)?;
            let state = core.read_state(stamp, false, &current).await?;
            if lineage.is_empty() {
                if !query.matches(role, &state)
                    || !geometry
                        .painted(core.rect(stamp, false, &current).await?)
                        .is_some_and(Rect::visible)
                {
                    return Ok(None);
                }
            } else if production_policy::protected_role(role)
                || bit(&state, STATE_EDITABLE)
                || !bit(&state, STATE_VISIBLE)
                || !bit(&state, STATE_SHOWING)
            {
                return Ok(None);
            }
            let parent = core.parent_path(stamp, false, &current).await?;
            if !core
                .native_children(stamp, false, &parent)
                .await?
                .contains(&current)
            {
                return Err(unavailable());
            }
            lineage.push(current);
            current = parent;
        }
        if lineage.is_empty() {
            return Err(unavailable());
        }
        lineage.reverse();
        Ok(Some(lineage))
    }

    async fn mount(
        &self,
        initial: Stamp,
        lineage: &[OwnedObjectPath],
        deadline: Instant,
    ) -> Result<u32> {
        let core = &self.0.core;
        let mut parent = self.0.id;
        for source in lineage {
            let find = || -> Result<Option<u32>> {
                let s = core.state.lock().expect("broker state");
                let live = s.stamp(false).ok_or_else(unavailable)?;
                if !s.ready
                    || live.epoch != initial.epoch
                    || live.authority != initial.authority
                    || live.focus_serial != initial.focus_serial
                    || s.dirty.contains(&parent)
                {
                    return Err(unavailable());
                }
                Ok(s.nodes
                    .iter()
                    .find(|(_, n)| n.parent == Some(parent) && n.source == *source)
                    .map(|(id, _)| *id))
            };
            if let Some(id) = find()? {
                parent = id;
                continue;
            }
            if Instant::now() >= deadline {
                return Err(unavailable());
            }
            core.refresh_children_before(initial.epoch, parent, deadline)
                .await?;
            parent = find()?.ok_or_else(unavailable)?;
        }
        Ok(parent)
    }

    async fn matches(&self, query: Query, limit: i32) -> Result<Vec<PublicRef>> {
        let core = &self.0.core;
        let _permit = core.ingress.try_acquire().map_err(|_| unavailable())?;
        let deadline = Instant::now() + PUBLIC_READ;
        let (initial, doc, geometry) = self.0.node()?;
        if !doc.collection {
            return Err(unsupported());
        }
        let raw: Vec<RawRef> = timeout_at(deadline, async {
            core.check_ancestry(initial, self.0.id, false).await?;
            core.visible_ancestors(initial, self.0.id, false).await?;
            let native_state = core.read_state(initial, false, &doc.source).await?;
            if !bit(&native_state, STATE_VISIBLE) || !bit(&native_state, STATE_SHOWING) {
                return Err(unavailable());
            }
            decode(
                &core
                    .call(
                        initial,
                        false,
                        &doc.source,
                        COLLECTION,
                        "GetMatches",
                        &(query.rule(), 1u32, limit, true),
                    )
                    .await?,
            )
        })
        .await
        .map_err(|_| unavailable())??;
        if raw.len() > limit as usize {
            return Err(unavailable());
        }
        let mut candidates = Vec::new();
        for reference in raw {
            let (stamp, doc, geometry) = self.same_scope(initial)?;
            let path = timeout_at(deadline, core.source_ref(stamp, false, reference))
                .await
                .map_err(|_| unavailable())??;
            if candidates.iter().any(|(p, _)| p == &path) {
                continue;
            }
            let lineage = timeout_at(
                deadline,
                self.lineage(stamp, &doc, geometry, path.clone(), query),
            )
            .await
            .map_err(|_| unavailable())??;
            if let Some(lineage) = lineage {
                let id = self.mount(initial, &lineage, deadline).await?;
                candidates.push((path, id));
            }
        }
        // Expanding a branch can change the topology revision. Revalidate all
        // matches at one final current stamp; no stale or hidden refs returned.
        let (stamp, doc, _) = self.same_scope(initial)?;
        timeout_at(deadline, async {
            core.check_ancestry(stamp, self.0.id, false).await?;
            core.visible_ancestors(stamp, self.0.id, false).await?;
            let doc_state = core.read_state(stamp, false, &doc.source).await?;
            if !bit(&doc_state, STATE_VISIBLE) || !bit(&doc_state, STATE_SHOWING) {
                return Err(unavailable());
            }
            let mut result = Vec::new();
            for (path, id) in candidates {
                if core.id_for(stamp, &path, self.0.id)? != id {
                    return Err(unavailable());
                }
                core.check_ancestry(stamp, id, false).await?;
                core.visible_ancestors(stamp, id, false).await?;
                let current = core.read_state(stamp, false, &path).await?;
                let role: u32 = decode(&core.call(stamp, false, &path, A, "GetRole", &()).await?)?;
                if query.matches(role, &current)
                    && geometry
                        .painted(core.rect(stamp, false, &path).await?)
                        .is_some_and(Rect::visible)
                {
                    result.push(self.0.reference(id));
                }
            }
            if !core.current(stamp, false) {
                return Err(unavailable());
            }
            Ok(result)
        })
        .await
        .map_err(|_| unavailable())?
    }
}

#[interface(name = "org.a11y.atspi.Collection")]
impl Collection {
    async fn get_matches(
        &self,
        rule: MatchRule,
        sort: u32,
        count: i32,
        traverse: bool,
    ) -> Result<Vec<PublicRef>> {
        let (query, limit) = Query::parse(rule, sort, count, traverse)?;
        self.matches(query, limit).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_whitelist_and_limit() {
        for query in [Query::Heading, Query::FocusableLink] {
            assert_eq!(
                Query::parse(query.rule(), 1, 0, true).unwrap(),
                (query, MAX_MATCHES)
            );
            assert_eq!(
                Query::parse(query.rule(), 1, i32::MAX, true).unwrap(),
                (query, MAX_MATCHES)
            );
            assert_eq!(Query::parse(query.rule(), 1, 1, true).unwrap(), (query, 1));
            // Real libatspi 2.62 wire format: exactly one zero role pad.
            let mut libatspi = query.rule();
            libatspi.4.push(0);
            assert_eq!(
                Query::parse(libatspi.clone(), 1, 0, true).unwrap(),
                (query, MAX_MATCHES)
            );
            let mut extra_role = libatspi.clone();
            extra_role.4[4] = 1;
            assert!(Query::parse(extra_role, 1, 0, true).is_err());
            libatspi.4.push(0);
            assert!(Query::parse(libatspi, 1, 0, true).is_err());
            for (sort, count, traverse) in [(0, 0, true), (1, -1, true), (1, 0, false)] {
                assert!(Query::parse(query.rule(), sort, count, traverse).is_err());
            }
        }
        let mut rule = Query::Heading.rule();
        rule.2.insert("id".into(), "private".into());
        assert!(Query::parse(rule, 1, 0, true).is_err());
        let mut rule = Query::Heading.rule();
        rule.6.push("Value".into());
        assert!(Query::parse(rule, 1, 0, true).is_err());
        let mut rule = Query::Heading.rule();
        rule.8 = true;
        assert!(Query::parse(rule, 1, 0, true).is_err());
    }
}
