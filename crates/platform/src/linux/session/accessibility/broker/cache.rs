//! Small auxiliary cache handshake for libatspi. This is not an application
//! registration: only the real structural graft root is cached. The native
//! AccessKit application and real anchor remain the actual parent chain.
use super::*;
pub(super) const CACHE_PATH: &str = "/org/a11y/atspi/cache";
const CACHE: &str = "org.a11y.atspi.Cache";
type Item = (
    PublicRef,
    PublicRef,
    PublicRef,
    i32,
    i32,
    Vec<String>,
    String,
    u32,
    String,
    Vec<u32>,
);
pub(super) struct RootCache(pub(super) std::sync::Weak<Core>);
#[interface(name = "org.a11y.atspi.Cache")]
impl RootCache {
    async fn get_items(&self) -> Result<Vec<Item>> {
        let Some(core) = self.0.upgrade() else {
            return Ok(Vec::new());
        };
        let (stamp, parent, app, n) = {
            let s = core.state.lock().expect("broker state");
            let Some(stamp) = s.stamp(false).filter(|_| s.ready) else {
                return Ok(Vec::new());
            };
            let node = s.nodes.get(&1).ok_or_else(unavailable)?.clone();
            if node.parent.is_some() || node.source != core.anchor.root || node.role != 20 {
                return Ok(Vec::new());
            }
            (
                stamp,
                s.parent.clone().ok_or_else(unavailable)?,
                s.application.clone().ok_or_else(unavailable)?,
                node,
            )
        };
        let _permit = core.ingress.try_acquire().map_err(|_| unavailable())?;
        tokio::time::timeout(RPC, async {
            core.check_ancestry(stamp, 1, false).await?;
            let mut states = core.read_state(stamp, false, &n.source).await?;
            // Actual native structural root deliberately has no page title
            // or content label. Never cache descendants or their names.
            clear(&mut states, STATE_FOCUSED);
            clear(&mut states, STATE_EDITABLE);
            clear(&mut states, STATE_FOCUSABLE);
            let mut interfaces = vec![A.into()];
            if n.rect.is_some() {
                interfaces.push(C.into());
            }
            if !core.current(stamp, false) {
                return Ok(Vec::new());
            }
            // Unknown child count prevents libatspi caching an incomplete
            // lazy subtree; actual graft root is index 0 of real anchor.
            Ok(vec![(
                local_ref(&core, stamp.epoch, 1),
                app,
                parent,
                0,
                -1,
                interfaces,
                String::new(),
                n.role,
                String::new(),
                states,
            )])
        })
        .await
        .map_err(|_| unavailable())?
    }
}
impl Core {
    pub(super) async fn remove_cached_root(&self, reference: PublicRef) -> Result<()> {
        bounded(self.public.emit_signal(
            None::<&str>,
            CACHE_PATH,
            CACHE,
            "RemoveAccessible",
            &(reference,),
        ))
        .await
    }
}
