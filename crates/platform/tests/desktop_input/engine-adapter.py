#!/usr/bin/env python3
"""Test-only direct IBus context: actual engine signals, no panel or desktop input."""
import os, pathlib, subprocess, sys, time
import gi
gi.require_version("IBus","1.0")
from gi.repository import IBus, GLib

root=pathlib.Path(os.environ["RADIANCE_REAL_ENGINE_ROOT"])
assert root.name.startswith("radiance-engine-v3-")
assert pathlib.Path(os.environ["HOME"]) == root/"home"
assert pathlib.Path(os.environ["XDG_RUNTIME_DIR"]) == root/"runtime"
assert os.environ["IBUS_ADDRESS"] == f"unix:path={root}/runtime/ibus"
assert os.environ["DBUS_SYSTEM_BUS_ADDRESS"] == f"unix:path={root}/no-system-bus"
assert not any(key in os.environ for key in ("WAYLAND_DISPLAY","WAYLAND_SOCKET","DISPLAY"))
assert os.environ["DBUS_SESSION_BUS_ADDRESS"]
os.umask(0o077)

def command(*args):
    return subprocess.run(args,stdin=subprocess.DEVNULL,stdout=subprocess.PIPE,
                          stderr=subprocess.PIPE,timeout=25,check=True).stdout
def setting(schema,key,value):
    command("gsettings","set",schema,key,value)
    actual=command("gsettings","get",schema,key).decode().strip()
    assert actual==value, (key,actual,value)
name=os.environ["RADIANCE_MATRIX_ENGINE"]
assert name in ("hangul","anthy","libpinyin")
def prepare():
    setting("org.freedesktop.ibus.general","preload-engines",str([name]))
    setting("org.freedesktop.ibus.general","engines-order",str([name]))
    setting("org.freedesktop.ibus.general","use-system-keyboard-layout","true")
    if name != "hangul": return
    setting("org.freedesktop.ibus.engine.hangul","initial-input-mode","'hangul'")
    setting("org.freedesktop.ibus.engine.hangul","preedit-mode","'word'")
    setting("org.freedesktop.ibus.engine.hangul","hangul-keyboard","'2'")
def settle():
    # Process private engine signals only. Test timeout is not production behavior.
    end=time.monotonic()+.15
    while time.monotonic()<end:
        while GLib.MainContext.default().pending():
            assert time.monotonic()<end, "engine event budget expired"
            GLib.MainContext.default().iteration(False)
        time.sleep(.005)
def encode(text):
    assert "\0" not in text and len(text.encode())<=4000
    return text.encode().hex()
prepare()
daemon=subprocess.Popen(["ibus-daemon","--address",os.environ["IBUS_ADDRESS"],
                          "--panel","disable","--config","/usr/libexec/ibus-dconf",
                          "--emoji-extension","disable"],stdin=subprocess.DEVNULL,
                         stdout=sys.stderr,stderr=sys.stderr)
try:
    deadline=time.monotonic()+20
    while not (root/"runtime/ibus").is_socket():
        assert daemon.poll() is None and time.monotonic()<deadline
        time.sleep(.05)
    command("ibus","engine",name)
    assert command("ibus","engine").strip()==name.encode()
    IBus.init()
    bus=IBus.Bus.new()
    assert bus.is_connected() and bus.get_global_engine().get_name()==name
    context=bus.create_input_context("radiance-private-v3-adapter")
    context.set_capabilities(int(IBus.Capabilite.PREEDIT_TEXT|IBus.Capabilite.FOCUS|
                                 IBus.Capabilite.SYNC_PROCESS_KEY))
    events=[]; current=["",0]; active=False
    def preedit(_,text,cursor,visible):
        value=text.get_text() if visible else ""
        assert 0<=cursor<=len(text.get_text())
        current[:]=[value,len(value[:cursor].encode()) if visible else 0]
        events.append(("preedit",value,cursor,bool(visible)))
    def hidden(_):
        current[:]=["",0];events.append(("hide",))
    context.connect("update-preedit-text",preedit)
    context.connect("hide-preedit-text",hidden)
    context.connect("commit-text",lambda _,text:events.append(("commit",text.get_text())))
    context.connect("delete-surrounding-text",lambda _,offset,count:events.append(("delete",offset,count)))
    context.connect("forward-key-event",lambda _,keyval,code,state:events.append(("forward",keyval,code,state)))
    print("READY\tIBus "+name,flush=True)
    while True:
        line=sys.stdin.readline(101)
        if not line: break
        assert len(line)<=100 and line.endswith("\n")
        parts=line.strip().split()
        assert parts
        events.clear()
        if parts==["FOCUS"]:
            assert not active
            context.focus_in();context.set_engine(name);settle()
            assert context.get_engine().get_name()==name
            active=True
            assert not [e for e in events if e[0]=="commit"]
            print("OK",flush=True);continue
        if parts==["BLUR"]:
            assert active
            context.focus_out();context.reset();settle()
            active=False
            # Any engine events after retirement are discarded, never transferred.
            print("retired events:",repr(events),file=sys.stderr,flush=True)
            current[:]=["",0]
            print("OK",flush=True);continue
        if parts==["QUIT"]:
            break
        assert len(parts)==3 and parts[0]=="KEY" and active
        keyval,code=map(int,parts[1:])
        # Only fixed test sequence, no arbitrary input or raw event device access.
        allowed={(ord(ch),evdev) for ch,evdev in zip("gksrmf ",[34,37,31,19,50,33,57])}
        allowed.add((0xff08,14))
        if name=="anthy": allowed={(ord("k"),37),(ord("a"),30),(0xff0d,28)}
        if name=="libpinyin": allowed=set(zip(map(ord,"nihao "),[49,23,35,30,24,57]))
        assert (keyval,code) in allowed
        handled=bool(context.process_key_event(keyval,code,0))
        context.process_key_event(keyval,code,int(IBus.ModifierType.RELEASE_MASK))
        settle()
        # Real signals are the source of the batch. Bound output; unsupported
        # deletion or surprising multi-commit/forwarded input is a test failure.
        print("actual signals:",repr(events),"handled",handled,file=sys.stderr,flush=True)
        commits=[e[1] for e in events if e[0]=="commit"]
        assert len(commits)<=1 and not [e for e in events if e[0]=="delete"]
        forwarded=[e for e in events if e[0]=="forward"]
        assert all(e[1]==keyval and e[2]==code for e in forwarded)
        press_forwards=[e for e in forwarded if not e[3]&int(IBus.ModifierType.RELEASE_MASK)]
        assert len(press_forwards)<=1
        # Either explicit engine forward or unhandled physical press, once.
        raw=bool(press_forwards) or not handled
        if raw: assert (keyval,code)==(ord(" "),57), "unexpected forwarding"
        changed=any(e[0] in ("preedit","hide","commit") for e in events)
        commit=encode(commits[0]) if commits else "-"
        print("\t".join(["B",str(int(handled)),str(int(raw)),str(int(changed)),
                          encode(current[0]),str(current[1]),commit]),flush=True)
finally:
    if daemon.poll() is None:
        daemon.terminate()
        try:daemon.wait(timeout=2)
        except subprocess.TimeoutExpired:daemon.kill();daemon.wait()
