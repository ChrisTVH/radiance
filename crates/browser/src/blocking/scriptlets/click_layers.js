function (rules) {
    'use strict';
    // Only the domain-scoped rules may patch page functions.
    const hostname = location.hostname.toLowerCase().replace(/\.$/, '');
    const within = (domain) => hostname === domain || hostname.endsWith('.' + domain);
    const scoped = rules.filter(r =>
        (r.include.length === 0 || r.include.some(within)) && !r.exclude.some(within));
    // Match exceptions before execution without a rules × exceptions scan.
    // A rule needle cannot contain control characters, so the key is unique.
    const key = op => op.event + '\0' + op.needle;
    const excluded = new Set();
    for (const rule of scoped) {
        if (!rule.exception) continue;
        if (rule.operation.kind === 'all') return;
        excluded.add(key(rule.operation));
    }
    const byEvent = new Map();
    for (const rule of scoped) {
        const op = rule.operation;
        if (rule.exception || op.kind !== 'listener' || excluded.has(key(op))) continue;
        if (!byEvent.has(op.event)) byEvent.set(op.event, new Set());
        byEvent.get(op.event).add(op.needle);
    }
    if (!byEvent.size) return;
    const { apply } = Reflect;
    const fnString = Function.prototype.toString;
    const nativeAdd = EventTarget.prototype.addEventListener;
    const matches = (needles, callback) => {
        const body = apply(fnString, callback, []);
        for (const needle of needles) if (body.includes(needle)) return true;
        return false;
    };
    const pending = new Set();
    let observer;
    let cleanup;
    // A matched listener can belong to an empty, transparent overlay that
    // absorbs clicks. Make only that proven element non-interactive,
    // without deleting its DOM node or affecting unrelated modals and controls.
    const neutralize = (node) => {
        if (!['DIV', 'SPAN', 'A'].includes(node.tagName) || node.childElementCount ||
            node.textContent.trim() || node.getAttribute('role') || node.hasAttribute('aria-label')) return true;
        if (!node.isConnected) return false;
        const style = getComputedStyle(node);
        const box = node.getBoundingClientRect();
        const invisible = Number(style.opacity) <= 0.05 ||
            ((style.backgroundColor === 'rgba(0, 0, 0, 0)' || style.backgroundColor === 'transparent') &&
                style.backgroundImage === 'none' &&
                ['Top','Right','Bottom','Left'].every(side => parseFloat(style['border'+side+'Width']) === 0));
        if ((style.position === 'absolute' || style.position === 'fixed') &&
            invisible && box.width >= innerWidth * 0.65 && box.height >= innerHeight * 0.65) {
            node.style.setProperty('pointer-events', 'none', 'important');
            node.style.setProperty('visibility', 'hidden', 'important');
            return true;
        }
        return false;
    };
    const inspect = () => {
        for (const node of pending) {
            if (neutralize(node)) pending.delete(node);
        }
        if (!pending.size && observer) observer.disconnect();
    };
    const track = (node) => {
        if (!(node instanceof HTMLElement) || pending.size >= 128 || neutralize(node)) return;
        pending.add(node);
        if (!observer) observer = new MutationObserver(inspect);
        observer.observe(document, { subtree:true, childList:true, attributes:true, attributeFilter:['style','class'] });
        if (cleanup === undefined) cleanup = setTimeout(() => {
            inspect();
            pending.clear();
            observer.disconnect();
            cleanup = undefined;
        }, 5000);
    };
    {
        // Keep the original registrations, including document-level delegated handlers.
        // The matched rule identifies candidates; only a proven transparent overlay
        // is removed from hit testing. Never abort a page's initialization.
        const proxy = new Proxy(nativeAdd, {
            apply(target, receiver, args) {
                const result = apply(target, receiver, args);
                // A page may customize DOM methods. Optional overlay
                // inspection must never cancel its native registration.
                try {
                    const [type, callback] = args;
                    const needles = byEvent.get(type);
                    if (needles && typeof callback === 'function' && matches(needles, callback)) {
                        track(receiver);
                    }
                } catch { /* Keep native event behavior. */ }
                return result;
            }
        });
        EventTarget.prototype.addEventListener = proxy;
        apply(nativeAdd, document, ['DOMContentLoaded', inspect, { once:true }]);
    }

    {
        // Property-based handlers do not go through addEventListener. Inspect
        // only newly added elements and explicit handler attributes on matching
        // domains. Never hide an element just because it has a high z-index.
        const events = [...byEvent.keys()];
        const selector = events.map(event => '[on' + event + ']').join(',');
        const inspectHandler = (element) => {
            if (!(element instanceof HTMLElement) || !['DIV', 'SPAN', 'A'].includes(element.tagName)) return;
            for (const [event, needles] of byEvent) {
                const handler = element['on' + event];
                if (typeof handler === 'function' && matches(needles, handler)) {
                    track(element);
                    break;
                }
            }
        };
        const inspectAdded = (element) => {
            inspectHandler(element);
            if (element instanceof Element) {
                const children = element.querySelectorAll(selector);
                for (let i = 0; i < Math.min(children.length, 128); i++) inspectHandler(children[i]);
            }
        };
        const added = new MutationObserver(records => {
            let budget = 128;
            for (const record of records) {
                if (record.type === 'attributes') {
                    inspectHandler(record.target);
                    if (--budget === 0) return;
                } else {
                    for (const element of record.addedNodes) {
                        inspectAdded(element);
                        if (--budget === 0) return;
                    }
                }
            }
        });
        added.observe(document, { subtree:true, childList:true, attributes:true,
            attributeFilter:events.map(event => 'on' + event) });
    }
}
