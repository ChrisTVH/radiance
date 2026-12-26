//! Restricted native Text interface for explicitly approved visible document
//! text. Read-only content; bounded caret and selection navigation only under
//! current outer input authority. No editable controls, passwords, arbitrary
//! text attributes, clipboard actions, or text mutation.
use super::*;
pub(super) const TEXT: &str = "org.a11y.atspi.Text";
const MAX_CHARS: usize = 2048;
const MAX_BYTES: usize = 8192;

#[derive(Clone)]
pub(super) struct TextGrant {
    pub(super) approved: Arc<str>,
    count: i32,
}
impl TextGrant {
    pub(super) fn new(text: &str) -> Option<Self> {
        let count = text.chars().count();
        if count > MAX_CHARS
            || text.len() > MAX_BYTES
            || text
                .chars()
                .any(|c| c.is_control() && !matches!(c, '\n' | '\t' | '\r'))
        {
            return None;
        }
        Some(Self {
            approved: Arc::from(text),
            count: count as i32,
        })
    }
    pub(super) fn count(&self) -> i32 {
        self.count
    }
    fn range(&self, start: i32, end: i32) -> Result<(i32, i32)> {
        let end = if end == -1 { self.count } else { end };
        if start < 0 || end < start || end > self.count {
            return Err(invalid());
        }
        Ok((start, end))
    }
    fn char_index(&self, offset: i32) -> Result<()> {
        if offset < 0 || offset >= self.count {
            return Err(invalid());
        }
        Ok(())
    }
    fn validate(&self, start: i32, end: i32, text: &str) -> Result<()> {
        let (start, end) = self.range(start, end)?;
        if text.len() > MAX_BYTES
            || !self
                .approved
                .chars()
                .skip(start as usize)
                .take((end - start) as usize)
                .eq(text.chars())
        {
            return Err(unavailable());
        }
        Ok(())
    }
}

pub(super) fn textual_role(role: u32) -> bool {
    matches!(role, 29 | 61 | 73 | 83 | 88 | 116)
}

pub(super) fn fully_painted(geom: Geometry, rect: Rect) -> bool {
    let Some(raw) = geom.window(rect) else {
        return false;
    };
    let Some(clip) = geom.painted(rect) else {
        return false;
    };
    raw.visible()
        && clip.visible()
        && [
            raw.x - clip.x,
            raw.y - clip.y,
            raw.w - clip.w,
            raw.h - clip.h,
        ]
        .iter()
        .all(|d| d.abs() < 0.00001)
}

pub(super) fn safe_scope(role: u32, state: &[u32], rect: Option<Rect>, geom: Geometry) -> bool {
    textual_role(role)
        && !bit(state, STATE_EDITABLE)
        && bit(state, STATE_SHOWING)
        && bit(state, STATE_VISIBLE)
        && rect.is_some_and(|r| fully_painted(geom, r))
}

pub(super) async fn validate_grant(
    core: &Core,
    stamp: Stamp,
    path: &OwnedObjectPath,
    grant: &TextGrant,
    geom: Geometry,
) -> Result<()> {
    // No request for arbitrary text. Native length and the exact known-safe
    // visible ranges are checked; only the matching native result may be used.
    let count: i32 = core
        .property(stamp, false, path, TEXT, "CharacterCount")
        .await?
        .try_into()
        .map_err(|_| unavailable())?;
    if count != grant.count {
        return Err(unavailable());
    }
    if count > 0 {
        let content: String = decode(
            &core
                .call(stamp, false, path, TEXT, "GetText", &(0_i32, count))
                .await?,
        )?;
        grant.validate(0, count, &content)?;
        let bounds: (i32, i32, i32, i32) = decode(
            &core
                .call(
                    stamp,
                    false,
                    path,
                    TEXT,
                    "GetRangeExtents",
                    &(0_i32, count, 1_u32),
                )
                .await?,
        )?;
        if !fully_painted(geom, Rect::from_tuple(bounds)) {
            return Err(unavailable());
        }
    }
    Ok(())
}

pub(super) struct ReadText(pub(super) Object);
struct Query<'a> {
    object: &'a Object,
    stamp: Stamp,
    node: Node,
    geom: Geometry,
    grant: TextGrant,
    deadline: tokio::time::Instant,
    _permit: tokio::sync::SemaphorePermit<'a>,
}
impl Object {
    async fn text_query(&self) -> Result<Query<'_>> {
        let permit = self.core.ingress.try_acquire().map_err(|_| unavailable())?;
        let deadline = tokio::time::Instant::now() + PUBLIC_READ;
        let (stamp, node, geom) = self.node()?;
        let grant = node.text.clone().ok_or_else(unsupported)?;
        let result = tokio::time::timeout(RPC, async {
            self.core.check_ancestry(stamp, self.id, false).await?;
            self.core.visible_ancestors(stamp, self.id, false).await?;
            self.core
                .check_text_descendants(stamp, self.id, geom)
                .await?;
            let role: u32 = decode(
                &self
                    .core
                    .call(stamp, false, &node.source, A, "GetRole", &())
                    .await?,
            )?;
            let state = self.core.read_state(stamp, false, &node.source).await?;
            let rect = self.core.rect(stamp, false, &node.source).await?;
            if role != node.role || !safe_scope(role, &state, Some(rect), geom) {
                return Err(unavailable());
            }
            let count: i32 = self
                .core
                .property(stamp, false, &node.source, TEXT, "CharacterCount")
                .await?
                .try_into()
                .map_err(|_| unavailable())?;
            if count != grant.count {
                return Err(unavailable());
            }
            Ok(())
        })
        .await
        .map_err(|_| unavailable())?;
        result?;
        Ok(Query {
            object: self,
            stamp,
            node,
            geom,
            grant,
            deadline,
            _permit: permit,
        })
    }
}
impl Query<'_> {
    async fn revalidate_scope(&self) -> Result<()> {
        let core = &self.object.core;
        core.check_ancestry(self.stamp, self.object.id, false)
            .await?;
        core.visible_ancestors(self.stamp, self.object.id, false)
            .await?;
        core.check_text_descendants(self.stamp, self.object.id, self.geom)
            .await?;
        core.current(self.stamp, false)
            .then_some(())
            .ok_or_else(unavailable)
    }
    async fn rpc<
        B: serde::Serialize + DynamicType,
        T: for<'de> serde::Deserialize<'de> + zbus::zvariant::Type,
    >(
        &self,
        method: &str,
        body: &B,
    ) -> Result<T> {
        tokio::time::timeout_at(self.deadline, async {
            let message = self
                .object
                .core
                .call(self.stamp, false, &self.node.source, TEXT, method, body)
                .await?;
            let value = decode(&message)?;
            // Reprove current visibility after the native read. A visible
            // grant can become hidden with unchanged topology/content.
            self.revalidate_scope().await?;
            Ok(value)
        })
        .await
        .map_err(|_| unavailable())?
    }
    async fn property(&self, name: &str) -> Result<i32> {
        tokio::time::timeout_at(self.deadline, async {
            let value = self
                .object
                .core
                .property(self.stamp, false, &self.node.source, TEXT, name)
                .await?
                .try_into()
                .map_err(|_| unavailable())?;
            self.revalidate_scope().await?;
            Ok(value)
        })
        .await
        .map_err(|_| unavailable())?
    }
    async fn visible_range(&self, start: i32, end: i32) -> Result<()> {
        if start == end {
            return Ok(());
        }
        let r: (i32, i32, i32, i32) = self.rpc("GetRangeExtents", &(start, end, 1_u32)).await?;
        if !fully_painted(self.geom, Rect::from_tuple(r)) {
            return Err(unavailable());
        }
        Ok(())
    }
    async fn delimiter(
        &self,
        method: &str,
        offset: i32,
        kind: u32,
        max: u32,
    ) -> Result<(String, i32, i32)> {
        self.grant.char_index(offset)?;
        if kind > max {
            return Err(invalid());
        }
        let (value, start, end): (String, i32, i32) = self.rpc(method, &(offset, kind)).await?;
        if start < 0 || end < start || end > self.grant.count {
            return Err(unavailable());
        }
        self.grant.validate(start, end, &value)?;
        self.visible_range(start, end).await?;
        Ok((value, start, end))
    }
    fn transformed(&self, r: Rect, coord: u32) -> Result<(i32, i32, i32, i32)> {
        if !fully_painted(self.geom, r) {
            return Err(unavailable());
        }
        let window = self.geom.window(r).ok_or_else(unavailable)?;
        match coord {
            1 => Ok(window.tuple()),
            2 => {
                let node = self.node.rect.ok_or_else(unsupported)?;
                let origin = self.geom.window(node).ok_or_else(unavailable)?;
                Ok(Rect {
                    x: window.x - origin.x,
                    y: window.y - origin.y,
                    ..window
                }
                .tuple())
            }
            _ => Err(unsupported()),
        }
    }
}
/// WebKitGTK has one native selection per document. Only explicit offsets
/// within the same visible approved text grant can be mutated. Do not accept
/// native clamping, sentinel offsets, cross-node refs, or a second selection.
#[derive(Clone, Copy)]
enum Mutation {
    Caret(i32),
    Add(i32, i32),
    Set(i32, i32, i32),
    Remove(i32),
}

impl Mutation {
    fn valid(self, grant: &TextGrant) -> bool {
        let valid_range = |start: i32, end: i32| start >= 0 && end > start && end <= grant.count;
        grant.count > 0
            && match self {
                Self::Caret(offset) => (0..=grant.count).contains(&offset),
                Self::Add(start, end) => valid_range(start, end),
                Self::Set(index, start, end) => index == 0 && valid_range(start, end),
                Self::Remove(index) => index == 0,
            }
    }

    fn can_apply(self, grant: &TextGrant, selected: Option<(i32, i32)>, caret: i32) -> bool {
        if !self.valid(grant) {
            return false;
        }
        // The native offsets are an intersection with this object, not the
        // whole frame selection. An endpoint at either boundary might have
        // been clipped from a range crossing another object. WebKit returns
        // -1 for a caret outside this object's selection domain.
        let interior = |offset| offset > 0 && offset < grant.count;
        match self {
            Self::Caret(_) => true, // explicitly move/collapse the frame caret
            Self::Add(_, _) => selected.is_none() && interior(caret),
            Self::Set(..) | Self::Remove(_) => selected.is_some_and(|(start, end)| {
                interior(start) && interior(end) && end > start && caret == end
            }),
        }
    }
}

impl Object {
    async fn check_mutation_text(
        &self,
        stamp: Stamp,
        node: &Node,
        geom: Geometry,
        grant: &TextGrant,
    ) -> Result<()> {
        let core = &self.core;
        self.verify_calibration(stamp, true, geom).await?;
        core.check_ancestry(stamp, self.id, true).await?;
        core.visible_ancestors(stamp, self.id, true).await?;
        // Same actual bounded visible text subtree as read authorization.
        // These helpers use the read lane; mutation authority is checked
        // again before dispatch and on each privileged native call.
        core.check_text_descendants(stamp, self.id, geom).await?;
        let state = core.read_state(stamp, true, &node.source).await?;
        let role: u32 = decode(
            &core
                .call(stamp, true, &node.source, A, "GetRole", &())
                .await?,
        )?;
        let rect = core.rect(stamp, true, &node.source).await?;
        if role != node.role || !safe_scope(role, &state, Some(rect), geom) {
            return Err(unavailable());
        }
        validate_grant(core, stamp, &node.source, grant, geom).await?;
        self.verify_calibration(stamp, true, geom).await?;
        core.current(stamp, true)
            .then_some(())
            .ok_or_else(unavailable)
    }

    async fn native_selection(
        &self,
        stamp: Stamp,
        node: &Node,
        grant: &TextGrant,
    ) -> Result<Option<(i32, i32)>> {
        let core = &self.core;
        let count: i32 = decode(
            &core
                .call(stamp, true, &node.source, TEXT, "GetNSelections", &())
                .await?,
        )?;
        if count == 0 {
            return Ok(None);
        }
        if count != 1 {
            return Err(unsupported());
        }
        let range: (i32, i32) = decode(
            &core
                .call(stamp, true, &node.source, TEXT, "GetSelection", &(0_i32,))
                .await?,
        )?;
        if !Mutation::Add(range.0, range.1).valid(grant) {
            return Err(unavailable());
        }
        Ok(Some(range))
    }

    async fn mutate_text(&self, mutation: Mutation) -> Result<bool> {
        let core = &self.core;
        let _permit = core.ingress.try_acquire().map_err(|_| unavailable())?;
        let deadline = tokio::time::Instant::now() + PUBLIC_READ;
        let (stamp, node, geom) = core.get(self.epoch, self.id, true)?;
        let grant = node.text.as_ref().ok_or_else(unsupported)?;
        if !mutation.valid(grant) {
            return Err(invalid());
        }
        let _dispatch = tokio::time::timeout_at(
            deadline.min(tokio::time::Instant::now() + RPC),
            core.dispatch.lock(),
        )
        .await
        .map_err(|_| unavailable())?;
        tokio::time::timeout_at(deadline, async {
            self.check_mutation_text(stamp, &node, geom, grant).await?;
            let old = if matches!(mutation, Mutation::Caret(_)) {
                None
            } else {
                let selected = self.native_selection(stamp, &node, grant).await?;
                let caret: i32 = core
                    .property(stamp, true, &node.source, TEXT, "CaretOffset")
                    .await?
                    .try_into()
                    .map_err(|_| unavailable())?;
                if !mutation.can_apply(grant, selected, caret) {
                    return Ok(false);
                }
                self.verify_calibration(stamp, true, geom).await?;
                selected
            };
            // Native AddSelection is a single frame-range replacement. Do
            // not treat a zero local selection count as globally empty:
            // require an actual interior native caret in this object's
            // domain first. Set/Remove require a non-clipped existing range.
            let (expected, caret, result) = match mutation {
                Mutation::Caret(offset) => (
                    None,
                    offset,
                    core.call(
                        stamp,
                        true,
                        &node.source,
                        TEXT,
                        "SetCaretOffset",
                        &(offset,),
                    )
                    .await?,
                ),
                Mutation::Add(start, end) if old.is_none() => (
                    Some((start, end)),
                    end,
                    core.call(
                        stamp,
                        true,
                        &node.source,
                        TEXT,
                        "AddSelection",
                        &(start, end),
                    )
                    .await?,
                ),
                Mutation::Set(index, start, end) if old.is_some() => (
                    Some((start, end)),
                    end,
                    core.call(
                        stamp,
                        true,
                        &node.source,
                        TEXT,
                        "SetSelection",
                        &(index, start, end),
                    )
                    .await?,
                ),
                Mutation::Remove(index) if let Some((_, end)) = old => (
                    None,
                    end,
                    core.call(
                        stamp,
                        true,
                        &node.source,
                        TEXT,
                        "RemoveSelection",
                        &(index,),
                    )
                    .await?,
                ),
                _ => return Ok(false),
            };
            if !decode::<bool>(&result)? {
                return Ok(false);
            }
            // Native selectRange may report true for an unchanged/no-op
            // selection. Require actual native state and the same text scope.
            // Never invent a caret offset, selection or change event.
            self.check_mutation_text(stamp, &node, geom, grant).await?;
            let observed = self.native_selection(stamp, &node, grant).await?;
            let actual_caret: i32 = core
                .property(stamp, true, &node.source, TEXT, "CaretOffset")
                .await?
                .try_into()
                .map_err(|_| unavailable())?;
            if !core.current(stamp, true) {
                return Err(unavailable());
            }
            Ok(observed == expected && actual_caret == caret)
        })
        .await
        .map_err(|_| unavailable())?
    }
}

#[interface(name = "org.a11y.atspi.Text")]
impl ReadText {
    #[zbus(property)]
    async fn character_count(&self) -> Result<i32> {
        Ok(self.0.text_query().await?.grant.count)
    }
    #[zbus(property)]
    async fn caret_offset(&self) -> Result<i32> {
        let q = self.0.text_query().await?;
        let n = q.property("CaretOffset").await?;
        if n < -1 || n > q.grant.count {
            return Err(unavailable());
        }
        Ok(n)
    }
    async fn set_caret_offset(&self, offset: i32) -> Result<bool> {
        self.0.mutate_text(Mutation::Caret(offset)).await
    }
    async fn add_selection(&self, start: i32, end: i32) -> Result<bool> {
        self.0.mutate_text(Mutation::Add(start, end)).await
    }
    async fn set_selection(&self, index: i32, start: i32, end: i32) -> Result<bool> {
        self.0.mutate_text(Mutation::Set(index, start, end)).await
    }
    async fn remove_selection(&self, index: i32) -> Result<bool> {
        self.0.mutate_text(Mutation::Remove(index)).await
    }
    async fn get_text(&self, start: i32, end: i32) -> Result<String> {
        let q = self.0.text_query().await?;
        let (start, end) = q.grant.range(start, end)?;
        q.visible_range(start, end).await?;
        let value: String = q.rpc("GetText", &(start, end)).await?;
        q.grant.validate(start, end, &value)?;
        Ok(value)
    }
    async fn get_string_at_offset(
        &self,
        offset: i32,
        granularity: u32,
    ) -> Result<(String, i32, i32)> {
        self.0
            .text_query()
            .await?
            .delimiter("GetStringAtOffset", offset, granularity, 4)
            .await
    }
    async fn get_text_at_offset(&self, offset: i32, kind: u32) -> Result<(String, i32, i32)> {
        self.0
            .text_query()
            .await?
            .delimiter("GetTextAtOffset", offset, kind, 6)
            .await
    }
    async fn get_text_before_offset(&self, offset: i32, kind: u32) -> Result<(String, i32, i32)> {
        self.0
            .text_query()
            .await?
            .delimiter("GetTextBeforeOffset", offset, kind, 6)
            .await
    }
    async fn get_text_after_offset(&self, offset: i32, kind: u32) -> Result<(String, i32, i32)> {
        self.0
            .text_query()
            .await?
            .delimiter("GetTextAfterOffset", offset, kind, 6)
            .await
    }
    async fn get_character_at_offset(&self, offset: i32) -> Result<i32> {
        let q = self.0.text_query().await?;
        q.grant.char_index(offset)?;
        q.visible_range(offset, offset + 1).await?;
        let value: i32 = q.rpc("GetCharacterAtOffset", &(offset,)).await?;
        let expected = q
            .grant
            .approved
            .chars()
            .nth(offset as usize)
            .ok_or_else(unavailable)? as i32;
        if value != expected {
            return Err(unavailable());
        }
        Ok(value)
    }
    #[zbus(name = "GetNSelections")]
    async fn get_nselections(&self) -> Result<i32> {
        let q = self.0.text_query().await?;
        let n: i32 = q.rpc("GetNSelections", &()).await?;
        if !(0..=16).contains(&n) {
            return Err(unavailable());
        }
        Ok(n)
    }
    async fn get_selection(&self, index: i32) -> Result<(i32, i32)> {
        let q = self.0.text_query().await?;
        let n: i32 = q.rpc("GetNSelections", &()).await?;
        if index < 0 || index >= n || n > 16 {
            return Err(invalid());
        }
        let (start, end): (i32, i32) = q.rpc("GetSelection", &(index,)).await?;
        if start < 0 || end < start || end > q.grant.count {
            return Err(unavailable());
        }
        q.visible_range(start, end).await?;
        Ok((start, end))
    }
    async fn get_character_extents(&self, offset: i32, coord: u32) -> Result<(i32, i32, i32, i32)> {
        let q = self.0.text_query().await?;
        q.grant.char_index(offset)?;
        if coord > 2 || coord == 0 {
            return Err(unsupported());
        }
        let r: (i32, i32, i32, i32) = q.rpc("GetCharacterExtents", &(offset, 1_u32)).await?;
        q.transformed(Rect::from_tuple(r), coord)
    }
    async fn get_range_extents(
        &self,
        start: i32,
        end: i32,
        coord: u32,
    ) -> Result<(i32, i32, i32, i32)> {
        let q = self.0.text_query().await?;
        let (start, end) = q.grant.range(start, end)?;
        if coord > 2 || coord == 0 {
            return Err(unsupported());
        }
        let r: (i32, i32, i32, i32) = q.rpc("GetRangeExtents", &(start, end, 1_u32)).await?;
        q.transformed(Rect::from_tuple(r), coord)
    }
    async fn get_offset_at_point(&self, x: i32, y: i32, coord: u32) -> Result<i32> {
        if coord != 1 {
            return Err(unsupported());
        }
        let q = self.0.text_query().await?;
        let Some((sx, sy)) = q.geom.source_point(x.into(), y.into()) else {
            return Ok(-1);
        };
        let offset: i32 = q.rpc("GetOffsetAtPoint", &(sx, sy, 1_u32)).await?;
        if offset == -1 {
            return Ok(-1);
        }
        q.grant.char_index(offset).map_err(|_| unavailable())?;
        q.visible_range(offset, offset + 1).await?;
        Ok(offset)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn grant_uses_unicode_offsets_and_rejects_unknown_content() {
        let g = TextGrant::new("á界🦀").unwrap();
        assert_eq!(g.count(), 3);
        assert!(g.validate(1, 3, "界🦀").is_ok());
        assert!(g.validate(1, 3, "界x").is_err());
        assert!(g.validate(1, 3, "界").is_err());
        assert_eq!(g.range(1, -1).unwrap(), (1, 3));
        assert!(g.range(-1, 2).is_err());
        assert!(g.range(0, i32::MAX).is_err());
        assert!(TextGrant::new(&"a".repeat(MAX_CHARS + 1)).is_none());
    }
    #[test]
    fn mutation_offsets_do_not_allow_native_clamping_or_other_selection_indices() {
        let grant = TextGrant::new("á界🦀").unwrap();
        for mutation in [
            Mutation::Caret(0),
            Mutation::Caret(3),
            Mutation::Add(0, 3),
            Mutation::Set(0, 1, 2),
            Mutation::Remove(0),
        ] {
            assert!(mutation.valid(&grant));
        }
        for mutation in [
            Mutation::Caret(-1),
            Mutation::Caret(4),
            Mutation::Add(0, -1),
            Mutation::Add(1, 1),
            Mutation::Add(2, 1),
            Mutation::Add(0, 4),
            Mutation::Set(1, 0, 1),
            Mutation::Remove(-1),
            Mutation::Remove(1),
        ] {
            assert!(!mutation.valid(&grant));
        }
    }

    #[test]
    fn selection_mutations_reject_outside_or_clipped_native_ranges() {
        let grant = TextGrant::new("visible text").unwrap();
        let add = Mutation::Add(1, 4);
        assert!(add.can_apply(&grant, None, 2));
        // Native GetNSelections can return zero for an external selection.
        for caret in [-1, 0, grant.count(), grant.count() + 1] {
            assert!(!add.can_apply(&grant, None, caret));
        }
        assert!(!add.can_apply(&grant, Some((1, 4)), 4));
        for mutation in [Mutation::Set(0, 2, 4), Mutation::Remove(0)] {
            assert!(mutation.can_apply(&grant, Some((1, 4)), 4));
            assert!(!mutation.can_apply(&grant, None, 4));
            assert!(!mutation.can_apply(&grant, Some((0, 4)), 4));
            assert!(!mutation.can_apply(&grant, Some((1, grant.count())), grant.count()));
            assert!(!mutation.can_apply(&grant, Some((1, 4)), 5));
        }
        // Explicit caret navigation intentionally collapses any selection.
        assert!(Mutation::Caret(2).can_apply(&grant, None, -1));
    }
}
