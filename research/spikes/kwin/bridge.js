// Disposable KWin bridge. Loaded once; long-poll command channel, no cursor polling.
const service = "dev.toolbox.Spike";
const path = "/dev/toolbox/Spike";
const iface = "dev.toolbox.Spike";
let previous = null;
let initial = workspace.activeWindow;
let originalFullscreen = initial ? initial.fullScreen : false;
let watched = [];
function windowInfo(w) {
    return w ? {resourceClass: String(w.resourceClass), caption: String(w.caption),
        pid: w.pid, fullScreen: w.fullScreen, output: w.output ? w.output.name : "",
        id: String(w.internalId)} : null;
}
function report(kind, data, done) {
    callDBus(service, path, iface, "Report", JSON.stringify({kind: kind, data: data}), done || function() {});
}
function watch(w) {
    if (!w || watched.indexOf(w) !== -1) return;
    watched.push(w);
    w.fullScreenChanged.connect(function() { report("fullscreen", windowInfo(w)); });
    if (w.outputChanged) w.outputChanged.connect(function() { report("output", windowInfo(w)); });
}
workspace.windowList().forEach(watch);
workspace.windowAdded.connect(watch);
workspace.windowActivated.connect(function(w) {
    if (last && last !== w) previous = last;
    last = w;
    watch(w);
    report("active", windowInfo(w));
});
workspace.windowRemoved.connect(function(w) {
    if (previous === w) previous = null;
    if (initial === w) initial = null;
    if (last === w) last = null;
    watched = watched.filter(function(x) { return x !== w; });
});
let last = initial;
function cursor() {
    let p = workspace.cursorPos;
    let o = workspace.screens.find(function(s) {
        let g = s.geometry;
        return p.x >= g.x && p.x < g.x + g.width && p.y >= g.y && p.y < g.y + g.height;
    });
    return {x: p.x, y: p.y, output: o ? o.name : null};
}
function pump() {
    callDBus(service, path, iface, "Next", function(raw) {
        try {
            let cmd = JSON.parse(raw);
            if (cmd === "idle") { pump(); return; }
            let result;
            if (cmd === "cursor") result = cursor();
            else if (cmd === "snapshot") result = {active: windowInfo(workspace.activeWindow), windows: workspace.windowList().map(windowInfo)};
            else if (cmd === "fullscreen-on") { if (initial) initial.fullScreen = true; result = windowInfo(initial); }
            else if (cmd === "fullscreen-restore") { if (initial) initial.fullScreen = originalFullscreen; result = windowInfo(initial); }
            else if (cmd === "focus-other") {
                let target = workspace.windowList().find(function(w) { return w !== initial && w.normalWindow && !w.minimized; });
                if (target) workspace.activeWindow = target;
                result = {found: !!target, activated: !!target && workspace.activeWindow === target};
            } else if (cmd === "focus-previous") {
                let target = previous;
                if (target) workspace.activeWindow = target;
                result = {found: !!target, activated: !!target && workspace.activeWindow === target};
            } else if (cmd === "restore") {
                if (initial) { initial.fullScreen = originalFullscreen; workspace.activeWindow = initial; }
                result = {restored: workspace.activeWindow === initial};
            } else throw new Error("unknown command");
            report("reply", result, pump);
        } catch (e) { report("error", String(e), pump); }
    });
}
report("ready", windowInfo(initial), pump);
