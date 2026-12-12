#!/usr/bin/env python3
"""Temporary KWin observer, loaded once; always unload on SIGTERM/normal exit."""
import json
import pathlib
import signal
import subprocess
import time
import dbus
import dbus.service
import dbus.mainloop.glib
from gi.repository import GLib

dbus.mainloop.glib.DBusGMainLoop(set_as_default=True)
bus = dbus.SessionBus()
name = dbus.service.BusName('org.toolbox.OverlayProbe', bus)
loop = GLib.MainLoop()
class Observer(dbus.service.Object):
    @dbus.service.method('org.toolbox.OverlayProbe', in_signature='s', out_signature='b', async_callbacks=('reply','error'))
    def Sample(self, data, reply, error):
        d=json.loads(data)
        d['received_ns']=time.monotonic_ns()
        d['delivery_ms']=time.time()*1000-d['sent_ms']
        pathlib.Path(__file__).with_name('logs').joinpath('cursor.tsv').write_text(f"{d['x']} {d['y']} {d['received_ns']}\n")
        print(json.dumps(d), flush=True)
        def answer():
            reply(True)
            return False
        GLib.timeout_add(100, answer)
obj=Observer(bus,'/probe')
scripting=dbus.Interface(bus.get_object('org.kde.KWin','/Scripting'),'org.kde.kwin.Scripting')
plugin='toolbox-overlay-spike-observer'
script=int(bus.call_blocking('org.kde.KWin','/Scripting','org.kde.kwin.Scripting','loadScript','ss',(str(pathlib.Path(__file__).resolve().with_name('kwin-observer.js')),plugin)))
print('SCRIPT_ID',script,flush=True)
if script<0:raise RuntimeError('KWin rejected script')
# KWin exposes /Scripting/ScriptN on this session; use introspection to confirm fallback.
for path in [f'/Scripting/Script{script}',f'/{script}']:
    try:
        dbus.Interface(bus.get_object('org.kde.KWin',path),'org.kde.kwin.Script').run()
        print('SCRIPT_RUNNING',path,flush=True)
        break
    except dbus.DBusException as e:
        print('SCRIPT_PATH_ERROR',path,str(e),flush=True)
else:
    scripting.unloadScript(plugin)
    raise RuntimeError('No usable script object')
signal.signal(signal.SIGTERM, lambda *_: loop.quit())
signal.signal(signal.SIGINT, lambda *_: loop.quit())
try:loop.run()
finally:
    print('SCRIPT_UNLOADED',bool(scripting.unloadScript(plugin)),flush=True)
