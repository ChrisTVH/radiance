//! Optional Linux StatusNotifierItem bridge. Failure leaves the normal window available.
use std::{
    io::{BufRead, BufReader, Write},
    process::{Child, Command, Stdio},
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Event {
    Available(bool),
    Activate,
    Quit,
    Toggle,
}

type Icons = &'static [(i32, &'static [u8])];
type Update = (Icons, &'static str, bool, u16);
type Mailbox = Arc<(Mutex<(bool, Option<Update>)>, Condvar)>;

pub(crate) struct Tray {
    available: Arc<AtomicBool>,
    child: Option<Child>,
    updates: Option<Mailbox>,
}

impl Tray {
    pub(crate) fn start(callback: impl Fn(Event) + Send + 'static) -> Self {
        let available = Arc::new(AtomicBool::new(false));
        let mut tray = Self {
            available,
            child: None,
            updates: None,
        };
        if !cfg!(target_os = "linux") {
            return tray;
        }
        let Ok(mut child) = Command::new("/usr/bin/python3")
            .args(["-I", "-u", "-c", BRIDGE])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
        else {
            return tray;
        };
        let mut input = child.stdin.take().expect("piped stdin");
        let output = child.stdout.take().expect("piped stdout");
        let ready = Arc::clone(&tray.available);
        if thread::Builder::new()
            .name("radiance-tray-events".into())
            .spawn(move || {
                let publish = |value| {
                    if ready.swap(value, Ordering::AcqRel) != value {
                        callback(Event::Available(value));
                    }
                };
                for line in BufReader::new(output).lines() {
                    match line.as_deref() {
                        Ok("ready") => publish(true),
                        Ok("lost") => publish(false),
                        Ok("activate") => callback(Event::Activate),
                        Ok("quit") => callback(Event::Quit),
                        Ok("toggle") => callback(Event::Toggle),
                        Ok(_) => {}
                        Err(_) => break,
                    }
                }
                publish(false);
            })
            .is_err()
        {
            let _ = child.kill();
            let _ = child.wait();
            return tray;
        }
        let updates: Mailbox = Arc::new((Mutex::new((false, None)), Condvar::new()));
        let writer = Arc::clone(&updates);
        if thread::Builder::new()
            .name("radiance-tray-updates".into())
            .spawn(move || {
                loop {
                    let (slot, changed) = &*writer;
                    let mut next = changed
                        .wait_while(slot.lock().unwrap(), |(closed, update)| {
                            !*closed && update.is_none()
                        })
                        .unwrap();
                    if next.0 {
                        break;
                    }
                    let (icons, tooltip, spanish, count) = next.1.take().unwrap();
                    drop(next);
                    use std::fmt::Write as _;
                    let mut line = format!("{} {count} ", u8::from(spanish));
                    for byte in tooltip.as_bytes() {
                        let _ = write!(line, "{byte:02x}");
                    }
                    for &(size, rgba) in icons {
                        let _ = write!(line, " {size}:");
                        for pixel in rgba.as_chunks::<4>().0 {
                            for byte in [pixel[3], pixel[0], pixel[1], pixel[2]] {
                                let _ = write!(line, "{byte:02x}");
                            }
                        }
                    }
                    line.push('\n');
                    if input.write_all(line.as_bytes()).is_err() {
                        break;
                    }
                }
            })
            .is_err()
        {
            let _ = child.kill();
            let _ = child.wait();
            return tray;
        }
        tray.child = Some(child);
        tray.updates = Some(updates);
        tray
    }

    pub(crate) fn is_available(&self) -> bool {
        self.available.load(Ordering::Acquire)
    }

    pub(crate) fn set_icon(&self, icons: Icons, tooltip: &'static str, spanish: bool, count: u16) {
        if (1..=4).contains(&icons.len())
            && tooltip.len() <= 256
            && !tooltip.contains('\0')
            && icons.iter().all(|&(size, rgba)| {
                (1..=64).contains(&size) && rgba.len() == (size * size * 4) as usize
            })
            && let Some(updates) = &self.updates
        {
            let (slot, changed) = &**updates;
            slot.lock().unwrap().1 = Some((icons, tooltip, spanish, count));
            changed.notify_one();
        }
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        if let Some(updates) = &self.updates {
            let (slot, changed) = &**updates;
            slot.lock().unwrap().0 = true;
            changed.notify_one();
        }
        if let Some(child) = &mut self.child {
            // Closing stdin lets the helper clear the taskbar badge before it exits.
            let deadline = Instant::now() + Duration::from_millis(150);
            while let Ok(None) = child.try_wait() {
                if Instant::now() >= deadline {
                    break;
                }
                thread::sleep(Duration::from_millis(5));
            }
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

const BRIDGE: &str = r#"
import os
import sys
from gi.repository import Gio, GLib

bus = Gio.bus_get_sync(Gio.BusType.SESSION, None)
watcher = 'org.kde.StatusNotifierWatcher'
path = '/StatusNotifierItem'
interface = 'org.kde.StatusNotifierItem'
xml = """<node><interface name="org.kde.StatusNotifierItem">
<method name="Activate"><arg type="i" direction="in"/><arg type="i" direction="in"/></method>
<method name="SecondaryActivate"><arg type="i" direction="in"/><arg type="i" direction="in"/></method>
<method name="ContextMenu"><arg type="i" direction="in"/><arg type="i" direction="in"/></method>
<method name="Scroll"><arg type="i" direction="in"/><arg type="s" direction="in"/></method>
<property name="Category" type="s" access="read"/>
<property name="Id" type="s" access="read"/>
<property name="Title" type="s" access="read"/>
<property name="Status" type="s" access="read"/>
<property name="WindowId" type="u" access="read"/>
<property name="Menu" type="o" access="read"/>
<property name="ItemIsMenu" type="b" access="read"/>
<property name="IconName" type="s" access="read"/>
<property name="IconPixmap" type="a(iiay)" access="read"/>
<property name="ToolTip" type="(sa(iiay)ss)" access="read"/>
<signal name="NewIcon"/><signal name="NewToolTip"/>
</interface></node>"""
node = Gio.DBusNodeInfo.new_for_xml(xml)
pixmap = []
tooltip = ''
spanish = False
revision = 1
launcher_count = None
menu_path = '/MenuBar'
menu_interface = 'com.canonical.dbusmenu'
owner = None
ready = False
registered = None
loop = GLib.MainLoop()

def set_ready(value):
    global ready
    if ready != value:
        ready = value
        print('ready' if value else 'lost')

def invoke(connection, sender, obj, iface, method, params, invocation):
    if ready:
        if method == 'Activate':
            print('activate')
        elif method == 'SecondaryActivate':
            print('toggle')
    invocation.return_value(None)

def prop(connection, sender, obj, iface, key):
    sig, value = {
        'Category': ('s', 'ApplicationStatus'), 'Id': ('s', 'radiance'),
        'Title': ('s', 'Radiance'), 'Status': ('s', 'Active'),
        'WindowId': ('u', 0), 'Menu': ('o', menu_path), 'ItemIsMenu': ('b', False),
        'IconName': ('s', 'radiance' if not pixmap else ''),
        'IconPixmap': ('a(iiay)', pixmap),
        'ToolTip': ('(sa(iiay)ss)', ('', [], 'Radiance', tooltip)),
    }[key]
    return GLib.Variant(sig, value)

bus.register_object(path, node.interfaces[0], invoke, prop, None)

# Minimal version 3 DBusMenu; the desktop host displays this object as its own menu.
menu_methods = {
    'GetLayout': ('i i as', 'u (ia{sv}av)'),
    'GetGroupProperties': ('ai as', 'a(ia{sv})'),
    'GetProperty': ('i s', 'v'),
    'Event': ('i s v u', ''),
    'EventGroup': ('a(isvu)', 'ai'),
    'AboutToShow': ('i', 'b'),
    'AboutToShowGroup': ('ai', 'ai ai'),
}
menu_properties = {
    'Version': ('u', 3),
    'TextDirection': ('s', 'ltr'),
    'Status': ('s', 'normal'),
    'IconThemePath': ('as', []),
}
menu_xml = ['<node><interface name="com.canonical.dbusmenu">']
for name, (incoming, outgoing) in menu_methods.items():
    menu_xml.append('<method name="{}">'.format(name))
    for direction, types in [('in', incoming), ('out', outgoing)]:
        for sig in types.split():
            menu_xml.append('<arg type="{}" direction="{}"/>'.format(sig, direction))
    menu_xml.append('</method>')
for name, (sig, _) in menu_properties.items():
    menu_xml.append('<property name="{}" type="{}" access="read"/>'.format(name, sig))
menu_xml.append('<signal name="LayoutUpdated"><arg type="u"/><arg type="i"/></signal>')
menu_xml.append('</interface></node>')
menu_node = Gio.DBusNodeInfo.new_for_xml(''.join(menu_xml))

def menu_item(item, keys=()):
    if item == 0:
        result = {'children-display': GLib.Variant('s', 'submenu')}
    else:
        labels = ('Abrir Radiance', 'Salir de Radiance') if spanish else ('Open Radiance', 'Quit Radiance')
        result = {'label': GLib.Variant('s', labels[item - 1]),
                  'enabled': GLib.Variant('b', True),
                  'visible': GLib.Variant('b', True)}
    return {key: value for key, value in result.items() if not keys or key in keys}

def menu_event(item, event):
    if item not in (0, 1, 2):
        return False
    if ready and event == 'clicked' and item in (1, 2):
        print('activate' if item == 1 else 'quit')
    return True

def menu_invoke(connection, sender, obj, iface, method, params, invocation):
    # This menu has three entries and a small fixed set of properties. Bound
    # array requests before converting potentially large variants to Python.
    if params.get_size() > 8192:
        invocation.return_dbus_error(menu_interface + '.InvalidArguments', 'Menu request too large')
        return
    args = params.unpack()
    known = (0, 1, 2)
    if method in ('GetLayout', 'GetProperty', 'Event', 'AboutToShow') and args[0] not in known:
        invocation.return_dbus_error(menu_interface + '.InvalidMenuItem', 'Unknown menu item')
        return
    result = None
    if method == 'GetLayout':
        item, depth, keys = args
        children = [GLib.Variant('(ia{sv}av)', (i, menu_item(i, keys), []))
                    for i in (1, 2)] if item == 0 and depth != 0 else []
        result = GLib.Variant('(u(ia{sv}av))', (revision, (item, menu_item(item, keys), children)))
    elif method == 'GetGroupProperties':
        ids, keys = args
        selected = known if not ids else dict.fromkeys(i for i in ids if i in known)
        result = GLib.Variant('(a(ia{sv}))', ([(i, menu_item(i, keys)) for i in selected],))
    elif method == 'GetProperty':
        item, key = args
        value = menu_item(item).get(key)
        if value is None:
            invocation.return_dbus_error(menu_interface + '.UnknownProperty', 'Unknown menu property')
            return
        result = GLib.Variant('(v)', (value,))
    elif method == 'Event':
        menu_event(*args[:2])
    elif method == 'EventGroup':
        failed = []
        handled = set()
        for item, event, _, _ in args[0]:
            if item not in known:
                failed.append(item)
            elif (item, event) not in handled:
                handled.add((item, event))
                menu_event(item, event)
        result = GLib.Variant('(ai)', (failed,))
    elif method == 'AboutToShow':
        result = GLib.Variant('(b)', (False,))
    elif method == 'AboutToShowGroup':
        result = GLib.Variant('(aiai)', ([], [i for i in args[0] if i not in known]))
    invocation.return_value(result)

def menu_prop(connection, sender, obj, iface, key):
    sig, value = menu_properties[key]
    return GLib.Variant(sig, value)

bus.register_object(menu_path, menu_node.interfaces[0], menu_invoke, menu_prop, None)


def call(dest, obj, iface, method, params, reply):
    return bus.call_sync(dest, obj, iface, method, params,
                         GLib.VariantType.new(reply), Gio.DBusCallFlags.NO_AUTO_START, 500, None)

def probe():
    global registered
    if bus.is_closed():
        loop.quit()
        return False
    if owner is None or not pixmap:
        set_ready(False)
        return True
    try:
        (present,) = call(owner, '/StatusNotifierWatcher', 'org.freedesktop.DBus.Properties',
                          'Get', GLib.Variant('(ss)', (watcher, 'IsStatusNotifierHostRegistered')), '(v)').unpack()
        if not present:
            registered = None
            set_ready(False)
            return True
        if registered != owner:
            call(owner, '/StatusNotifierWatcher', watcher, 'RegisterStatusNotifierItem',
                 GLib.Variant('(s)', (path,)), '()')
            registered = owner
        set_ready(True)
    except GLib.Error:
        registered = None
        set_ready(False)
    return True

def appeared(connection, name, unique):
    global owner
    owner = unique
    probe()

def vanished(connection, name):
    global owner, registered
    owner = registered = None
    set_ready(False)

Gio.bus_watch_name_on_connection(bus, watcher, Gio.BusNameWatcherFlags.NONE, appeared, vanished)

def update_launcher(count):
    global launcher_count
    if launcher_count == count:
        return
    launcher_count = count
    payload = GLib.Variant('(sa{sv})', ('application://radiance.desktop', {
        'count': GLib.Variant('x', count),
        'count-visible': GLib.Variant('b', count > 0),
    }))
    bus.emit_signal(None, '/com/canonical/Unity/LauncherEntry',
                    'com.canonical.Unity.LauncherEntry', 'Update', payload)

def shutdown():
    if not bus.is_closed() and launcher_count:
        update_launcher(0)
        bus.flush_sync(None)
    loop.quit()
    return False

buffer = b''
def read_icon(fd, condition):
    global buffer, pixmap, tooltip, spanish, revision
    if condition & (GLib.IO_HUP | GLib.IO_ERR):
        return shutdown()
    data = os.read(fd, 65536)
    if not data:
        return shutdown()
    buffer += data
    changed = False
    tooltip_changed = False
    language_changed = False
    while b'\n' in buffer:
        line, buffer = buffer.split(b'\n', 1)
        try:
            language, count, title, *frames = line.split(b' ')
            count = int(count)
            if not 0 <= count <= 65535:
                continue
            if language not in (b'0', b'1'):
                continue
            new_tooltip = bytes.fromhex(title.decode('ascii')).decode('utf-8')
            candidate = []
            for frame in frames:
                size, argb = frame.split(b':', 1)
                size = int(size)
                if not 1 <= size <= 64 or len(argb) != size * size * 8:
                    raise ValueError('invalid icon frame')
                candidate.append((size, size, bytes.fromhex(argb.decode('ascii'))))
            if not candidate:
                continue
            update_launcher(count)
            if pixmap != candidate:
                pixmap = candidate
                changed = True
            if spanish != (language == b'1'):
                spanish = language == b'1'
                language_changed = True
            if tooltip != new_tooltip:
                tooltip = new_tooltip
                tooltip_changed = True
        except ValueError:
            continue
    if changed:
        bus.emit_signal(None, path, interface, 'NewIcon', None)
        if not ready:
            probe()
    if tooltip_changed:
        bus.emit_signal(None, path, interface, 'NewToolTip', None)
    if language_changed:
        revision = (revision + 1) & 0xffffffff
        bus.emit_signal(None, menu_path, menu_interface, 'LayoutUpdated', GLib.Variant('(ui)', (revision, 0)))
    return True

GLib.io_add_watch(sys.stdin.fileno(), GLib.PRIORITY_DEFAULT,
                  GLib.IO_IN | GLib.IO_HUP | GLib.IO_ERR, read_icon)
GLib.timeout_add_seconds(2, probe)
loop.run()
"#;
