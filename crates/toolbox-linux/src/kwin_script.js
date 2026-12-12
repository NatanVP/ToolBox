// Ponte persistente do ToolBox. Não coleta títulos, teclado ou conteúdo de janelas.
const service = "dev.toolbox.Kwin";
const path = "/dev/toolbox/Kwin";
const iface = "dev.toolbox.Kwin";
// Substituído pelo daemon antes de gravar o memfd; aleatório a cada instância.
const token = "__TOOLBOX_TOKEN__";
let watched = [];
// A cadeia de foco do TabBox é interna ao KWin. Guardamos só IDs e a ordem dos
// sinais observados desde que a ponte iniciou, sem consultar o compositor.
const mruRanks = new Map();
let mruRank = 0;

function mruActivated(w) {
    if (!w) return;
    const id = String(w.internalId || "");
    if (!id) return;
    mruRanks.set(id, ++mruRank);
    callDBus(service, path, iface, "MruUpdate", token, id, String(mruRanks.get(id)));
}

// Pedido de um seletor: leva a janela ao monitor do mouse. O próprio KWin mantém o
// tamanho relativo e o estado maximizado ou em tela cheia.
function canBring(w) {
    return (w.normalWindow || w.dialog) && w.moveableAcrossScreens;
}

function bringToPointer(w) {
    if (workspace.activeWindow !== w || !canBring(w)) return;
    const target = workspace.screenAt(workspace.cursorPos);
    if (!target || w.output === target) return;
    workspace.sendClientToScreen(w, target);
    // Numa janela maximizada, a confirmação da ativação (ainda com a geometria antiga) pode
    // devolvê-la ao monitor anterior: refaz, poucas vezes e só logo em seguida.
    let tries = 3;
    const until = Date.now() + 1000;
    function keep() {
        if (w.output === target) return;
        if (tries-- > 0 && Date.now() < until) workspace.sendClientToScreen(w, target);
        else w.outputChanged.disconnect(keep);
    }
    w.outputChanged.connect(keep);
}

function publish(activated) {
    const w = workspace.activeWindow;
    const payload = w ? {
        token: token,
        app_id: String(w.resourceClass),
        pid: w.pid > 0 ? w.pid : null,
        // Só o estado de tela cheia do KWin. Não usar geometria: janelas
        // maximizadas cobrem a saída inteira (1920x1080) com fullScreen=false.
        fullscreen: w.fullScreen === true,
        output: w.output ? w.output.name : null,
        // Em TODO relatório (inicial, mudança de saída, ativação): sem ele o daemon não
        // distingue duas janelas do mesmo processo e recusa colar por dúvida.
        window_id: String(w.internalId || "") || null
    } : {token: token, app_id: "", pid: null, fullscreen: false, output: null, window_id: null};
    if (activated === true && w && canBring(w)) {
        payload.activated = true;
        callDBus(service, path, iface, "Report", JSON.stringify(payload), function(bring) {
            if (bring === true) bringToPointer(w);
        });
        return;
    }
    callDBus(service, path, iface, "Report", JSON.stringify(payload));
}
function watch(w) {
    if (!w || watched.indexOf(w) !== -1) return;
    watched.push(w);
    w.fullScreenChanged.connect(function() {
        if (workspace.activeWindow === w) publish();
    });
    if (w.outputChanged) w.outputChanged.connect(function() {
        if (workspace.activeWindow === w) publish();
    });
}
workspace.windowList().forEach(watch);
workspace.windowAdded.connect(watch);
workspace.windowRemoved.connect(function(w) {
    watched = watched.filter(function(candidate) { return candidate !== w; });
    const id = String(w.internalId || "");
    if (mruRanks.delete(id)) callDBus(service, path, iface, "MruUpdate", token, id, "0");
});
workspace.windowActivated.connect(function(w) {
    watch(w);
    mruActivated(w);
    publish(true);
});
mruActivated(workspace.activeWindow);
publish();
