//! Restricted native document and link metadata. URI and arbitrary attribute
//! values intentionally never cross this interface. All references are
//! rewritten through the current broker mapping.
use super::*;
pub(super) const DOCUMENT: &str = "org.a11y.atspi.Document";
pub(super) const HYPERTEXT: &str = "org.a11y.atspi.Hypertext";
pub(super) const HYPERLINK: &str = "org.a11y.atspi.Hyperlink";
const MAX_LINKS: i32 = 16;
const MAX_SELECTIONS: usize = 16;

pub(super) struct ReadDocument(pub(super) Object);
pub(super) struct ReadHypertext(pub(super) Object);
pub(super) struct ReadHyperlink(pub(super) Object);
type Selection = (PublicRef, i32, PublicRef, i32, bool);
type RawSelection = (RawRef, i32, RawRef, i32, bool);

impl Core {
    pub(super) fn id_for(
        &self,
        stamp: Stamp,
        source: &OwnedObjectPath,
        ancestor: u32,
    ) -> Result<u32> {
        let state = self.state.lock().expect("broker state");
        if !state.ready || !state.current(stamp, false) {
            return Err(unavailable());
        }
        let Some((id, _)) = state.nodes.iter().find(|(_, n)| n.source == *source) else {
            return Err(unavailable());
        };
        if !descendant(&state.nodes, *id, ancestor) {
            return Err(unavailable());
        }
        Ok(*id)
    }
}
fn descendant(nodes: &BTreeMap<u32, Node>, id: u32, ancestor: u32) -> bool {
    let mut parent = Some(id);
    for _ in 0..=MAX_DEPTH {
        match parent {
            Some(id) if id == ancestor => return true,
            Some(id) => parent = nodes.get(&id).and_then(|n| n.parent),
            None => return false,
        }
    }
    false
}

pub(super) async fn validate_links(
    core: &Core,
    stamp: Stamp,
    nodes: &mut BTreeMap<u32, Node>,
    new_ids: &HashSet<u32>,
) -> Result<()> {
    let ids: Vec<_> = nodes
        .iter()
        .filter(|(id, n)| new_ids.contains(id) && n.native_hypertext && n.text.is_some())
        .map(|(id, _)| *id)
        .collect();
    for id in ids {
        let parent = &nodes[&id];
        let source = parent.source.clone();
        let count_chars = parent.text.as_ref().expect("validated").count();
        let count: i32 = match decode(
            &core
                .call(stamp, false, &source, HYPERTEXT, "GetNLinks", &())
                .await?,
        ) {
            Ok(count) if (0..=MAX_LINKS).contains(&count) => count,
            _ => continue,
        };
        let mut links = Vec::new();
        let mut grants = Vec::new();
        let mut complete = true;
        for index in 0..count {
            let result = async {
                let (raw,): (RawRef,) = decode(
                    &core
                        .call(stamp, false, &source, HYPERTEXT, "GetLink", &(index,))
                        .await?,
                )?;
                let path = core.source_ref(stamp, false, raw).await?;
                let (link_id, record) = nodes
                    .iter()
                    .find(|(_, n)| n.source == path)
                    .ok_or_else(unavailable)?;
                if *link_id == id
                    || record.role != 88
                    || !record.native_hyperlink
                    || !descendant(nodes, *link_id, id)
                {
                    return Err(unavailable());
                }
                let start: i32 = core
                    .property(stamp, false, &record.source, HYPERLINK, "StartIndex")
                    .await?
                    .try_into()
                    .map_err(|_| unavailable())?;
                let end: i32 = core
                    .property(stamp, false, &record.source, HYPERLINK, "EndIndex")
                    .await?
                    .try_into()
                    .map_err(|_| unavailable())?;
                let anchors: i16 = core
                    .property(stamp, false, &record.source, HYPERLINK, "NAnchors")
                    .await?
                    .try_into()
                    .map_err(|_| unavailable())?;
                if start < 0 || end <= start || end > count_chars || !(1..=16).contains(&anchors) {
                    return Err(unavailable());
                }
                Ok((*link_id, (id, start, end, anchors)))
            }
            .await;
            match result {
                Ok((link, grant)) if !links.contains(&link) => {
                    links.push(link);
                    grants.push((link, grant));
                }
                _ => {
                    complete = false;
                    break;
                }
            }
        }
        if complete {
            nodes.get_mut(&id).expect("exists").hypertext = Some(links);
            for (link, grant) in grants {
                let n = nodes.get_mut(&link).expect("exists");
                if n.link.is_some() && n.link != Some(grant) {
                    // A link with multiple incompatible parent offsets is
                    // not safely representable by one proxy object.
                    return Err(unavailable());
                }
                n.link = Some(grant);
            }
        }
    }
    Ok(())
}
impl Object {
    async fn read_value<
        B: serde::Serialize + DynamicType,
        T: for<'de> serde::Deserialize<'de> + zbus::zvariant::Type,
    >(
        &self,
        stamp: Stamp,
        node: &Node,
        iface: &str,
        method: &str,
        body: &B,
    ) -> Result<T> {
        let value = decode(
            &self
                .core
                .call(stamp, false, &node.source, iface, method, body)
                .await?,
        )?;
        self.core.check_ancestry(stamp, self.id, false).await?;
        if !self.core.current(stamp, false) {
            return Err(unavailable());
        }
        Ok(value)
    }
}
impl ReadDocument {
    async fn record(&self) -> Result<(Stamp, Node, Geometry)> {
        let (s, n, g) = self.0.checked_unadmitted().await?;
        if !n.document {
            return Err(unsupported());
        }
        Ok((s, n, g))
    }
    async fn number(&self, property: &str) -> Result<i32> {
        self.0
            .guarded_read(async {
                let (stamp, n, _) = self.record().await?;
                let value: i32 = self
                    .0
                    .core
                    .property(stamp, false, &n.source, DOCUMENT, property)
                    .await?
                    .try_into()
                    .map_err(|_| unavailable())?;
                self.0.core.check_ancestry(stamp, self.0.id, false).await?;
                if !(-1..=1_000_000).contains(&value) || !self.0.core.current(stamp, false) {
                    return Err(unavailable());
                }
                Ok(value)
            })
            .await
    }
}
#[interface(name = "org.a11y.atspi.Document")]
impl ReadDocument {
    #[zbus(property)]
    async fn current_page_number(&self) -> Result<i32> {
        self.number("CurrentPageNumber").await
    }
    #[zbus(property)]
    async fn page_count(&self) -> Result<i32> {
        self.number("PageCount").await
    }
    async fn get_locale(&self) -> Result<String> {
        self.0
            .guarded_read(async {
                let (stamp, n, _) = self.record().await?;
                let locale: String = self
                    .0
                    .read_value(stamp, &n, DOCUMENT, "GetLocale", &())
                    .await?;
                // Only the exact trusted, previously verified locale for this
                // publication can be returned. No arbitrary metadata.
                if n.locale.as_deref() == Some(locale.as_str()) {
                    Ok(locale)
                } else {
                    Err(unsupported())
                }
            })
            .await
    }
    async fn get_attributes(&self) -> Result<BTreeMap<String, String>> {
        self.0.guarded_read(self.record()).await?;
        Ok(BTreeMap::new())
    }
    async fn get_attribute_value(&self, _name: &str) -> Result<String> {
        self.0.guarded_read(self.record()).await?;
        Err(unsupported())
    }
    async fn get_text_selections(&self) -> Result<Vec<Selection>> {
        self.0
            .guarded_read(async {
                let (stamp, n, _) = self.record().await?;
                let raw: Vec<RawSelection> = self
                    .0
                    .read_value(stamp, &n, DOCUMENT, "GetTextSelections", &())
                    .await?;
                if raw.len() > MAX_SELECTIONS {
                    return Err(unavailable());
                }
                let mut out = Vec::new();
                for (start_ref, start, end_ref, end, active) in raw {
                    let start_path = self.0.core.source_ref(stamp, false, start_ref).await?;
                    let end_path = self.0.core.source_ref(stamp, false, end_ref).await?;
                    let start_id = self.0.core.id_for(stamp, &start_path, self.0.id)?;
                    let end_id = self.0.core.id_for(stamp, &end_path, self.0.id)?;
                    self.0.core.check_ancestry(stamp, start_id, false).await?;
                    self.0.core.check_ancestry(stamp, end_id, false).await?;
                    let start_node = self.0.core.get(self.0.epoch, start_id, false)?.1;
                    let end_node = self.0.core.get(self.0.epoch, end_id, false)?.1;
                    if !start_node
                        .text
                        .is_some_and(|t| (0..=t.count()).contains(&start))
                        || !end_node
                            .text
                            .is_some_and(|t| (0..=t.count()).contains(&end))
                    {
                        return Err(unsupported());
                    }
                    // Cross-node ranges could contain an unapproved intermediate
                    // element; do not claim full document selection without proof.
                    if start_id != end_id || start > end {
                        return Err(unsupported());
                    }
                    let geometry = self.0.core.get(self.0.epoch, start_id, false)?.2;
                    self.0
                        .core
                        .visible_ancestors(stamp, start_id, false)
                        .await?;
                    self.0
                        .core
                        .check_text_descendants(stamp, start_id, geometry)
                        .await?;
                    out.push((
                        self.0.reference(start_id),
                        start,
                        self.0.reference(end_id),
                        end,
                        active,
                    ));
                }
                if !self.0.core.current(stamp, false) {
                    return Err(unavailable());
                }
                Ok(out)
            })
            .await
    }
}
#[interface(name = "org.a11y.atspi.Hypertext")]
impl ReadHypertext {
    #[zbus(name = "GetNLinks")]
    async fn get_nlinks(&self) -> Result<i32> {
        self.0
            .guarded_read(async {
                let (stamp, n, _) = self.0.checked_unadmitted().await?;
                let links = n.hypertext.as_ref().ok_or_else(unsupported)?;
                let actual: i32 = self
                    .0
                    .read_value(stamp, &n, HYPERTEXT, "GetNLinks", &())
                    .await?;
                if actual != links.len() as i32 {
                    return Err(unavailable());
                }
                Ok(actual)
            })
            .await
    }
    async fn get_link(&self, index: i32) -> Result<(PublicRef,)> {
        self.0
            .guarded_read(async {
                let (stamp, n, _) = self.0.checked_unadmitted().await?;
                let id = *n
                    .hypertext
                    .as_ref()
                    .and_then(|l| usize::try_from(index).ok().and_then(|i| l.get(i)))
                    .ok_or_else(invalid)?;
                let (raw,): (RawRef,) = self
                    .0
                    .read_value(stamp, &n, HYPERTEXT, "GetLink", &(index,))
                    .await?;
                let path = self.0.core.source_ref(stamp, false, raw).await?;
                if self.0.core.id_for(stamp, &path, self.0.id)? != id {
                    return Err(unavailable());
                }
                self.0.core.check_ancestry(stamp, id, false).await?;
                if !self.0.core.current(stamp, false) {
                    return Err(unavailable());
                }
                Ok((self.0.reference(id),))
            })
            .await
    }
    async fn get_link_index(&self, index: i32) -> Result<i32> {
        self.0
            .guarded_read(async {
                let (stamp, n, _) = self.0.checked_unadmitted().await?;
                let count = n.text.as_ref().ok_or_else(unsupported)?.count();
                if index < 0 || index >= count {
                    return Err(invalid());
                }
                let links = n.hypertext.as_ref().ok_or_else(unsupported)?;
                let actual: i32 = self
                    .0
                    .read_value(stamp, &n, HYPERTEXT, "GetLinkIndex", &(index,))
                    .await?;
                if actual == -1 {
                    return Ok(-1);
                }
                let id = *usize::try_from(actual)
                    .ok()
                    .and_then(|i| links.get(i))
                    .ok_or_else(unavailable)?;
                let link = self.0.core.get(self.0.epoch, id, false)?.1;
                self.0.core.check_ancestry(stamp, id, false).await?;
                let (_, start, end, _) = link.link.ok_or_else(unavailable)?;
                if !(start..end).contains(&index) {
                    return Err(unavailable());
                }
                Ok(actual)
            })
            .await
    }
}
impl ReadHyperlink {
    async fn indices(&self) -> Result<(i32, i32, i16)> {
        self.0
            .guarded_read(async {
                let (stamp, n, _) = self.0.checked_unadmitted().await?;
                let (_, expected_start, expected_end, expected_anchors) =
                    n.link.ok_or_else(unsupported)?;
                let start: i32 = self
                    .0
                    .core
                    .property(stamp, false, &n.source, HYPERLINK, "StartIndex")
                    .await?
                    .try_into()
                    .map_err(|_| unavailable())?;
                let end: i32 = self
                    .0
                    .core
                    .property(stamp, false, &n.source, HYPERLINK, "EndIndex")
                    .await?
                    .try_into()
                    .map_err(|_| unavailable())?;
                let anchors: i16 = self
                    .0
                    .core
                    .property(stamp, false, &n.source, HYPERLINK, "NAnchors")
                    .await?
                    .try_into()
                    .map_err(|_| unavailable())?;
                self.0.core.check_ancestry(stamp, self.0.id, false).await?;
                if (start, end, anchors) != (expected_start, expected_end, expected_anchors) {
                    return Err(unavailable());
                }
                Ok((start, end, anchors))
            })
            .await
    }
}
#[interface(name = "org.a11y.atspi.Hyperlink")]
impl ReadHyperlink {
    #[zbus(property)]
    async fn start_index(&self) -> Result<i32> {
        Ok(self.indices().await?.0)
    }
    #[zbus(property)]
    async fn end_index(&self) -> Result<i32> {
        Ok(self.indices().await?.1)
    }
    #[zbus(property)]
    async fn n_anchors(&self) -> Result<i16> {
        Ok(self.indices().await?.2)
    }
    async fn is_valid(&self) -> Result<bool> {
        self.0
            .guarded_read(async {
                let (stamp, n, _) = self.0.checked_unadmitted().await?;
                n.link.ok_or_else(unsupported)?;
                self.0
                    .read_value(stamp, &n, HYPERLINK, "IsValid", &())
                    .await
            })
            .await
    }
    async fn get_object(&self, index: i32) -> Result<(PublicRef,)> {
        self.0
            .guarded_read(async {
                let (stamp, n, _) = self.0.checked_unadmitted().await?;
                let (_, _, _, anchors) = n.link.ok_or_else(unsupported)?;
                if index < 0 || index >= i32::from(anchors) {
                    return Err(invalid());
                }
                let (raw,): (RawRef,) = self
                    .0
                    .read_value(stamp, &n, HYPERLINK, "GetObject", &(index,))
                    .await?;
                let path = self.0.core.source_ref(stamp, false, raw).await?;
                let id = self.0.core.id_for(stamp, &path, self.0.id)?;
                self.0.core.check_ancestry(stamp, id, false).await?;
                if !self.0.core.current(stamp, false) {
                    return Err(unavailable());
                }
                Ok((self.0.reference(id),))
            })
            .await
    }
    #[zbus(name = "GetURI")]
    async fn get_uri(&self, _index: i32) -> Result<String> {
        self.0.checked().await?;
        Err(unsupported())
    }
}
