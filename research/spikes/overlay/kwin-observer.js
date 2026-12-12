// ToolBox spike: own observational script, inspired by CursorPie/Kando's documented approach.
// No window titles, application content, input injection or settings writes.
function sample() {
    var p = workspace.cursorPos;
    var a = workspace.activeWindow;
    var n = 0;
    var own = [];
    var windows = workspace.stackingOrder;
    for (var i = 0; i < windows.length; i++) {
        if (String(windows[i].resourceClass).indexOf('toolbox-overlay-spike') >= 0) { n++; own.push({skipTaskbar:windows[i].skipTaskbar,skipPager:windows[i].skipPager,dock:windows[i].dock,normalWindow:windows[i].normalWindow}); }
    }
    var outputs = [];
    var screens = workspace.screens;
    for (var j=0;j<screens.length;j++) {
        var g=screens[j].geometry;
        outputs.push({name:screens[j].name,x:g.x,y:g.y,w:g.width,h:g.height});
    }
    callDBus('org.toolbox.OverlayProbe', '/probe', 'org.toolbox.OverlayProbe', 'Sample',
       JSON.stringify({x:p.x,y:p.y,active:a?String(a.internalId):'',own_windows:n,own:own,outputs:outputs,sent_ms:Date.now()}),
       function(again) { if(again) sample(); });
}
sample();
