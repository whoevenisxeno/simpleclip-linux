// Loaded into KWin by SimpleClip: passes on which window is active.
// Plasma 6 and Plasma 5 use different names for the same things.
var watched = [];

function active() {
    return workspace.activeWindow || workspace.activeClient || null;
}

function tell() {
    var w = active();
    callDBus("@SERVICE@", "@PATH@", "cc.thisis98k.SimpleClip.Front", "Tell", JSON.stringify({
        "class": w ? String(w.resourceClass) : "",
        "pid": w ? Number(w.pid) : 0,
        "full": w ? Boolean(w.fullScreen) : false
    }));
}

function changed() {
    var w = active();
    if (w && w.fullScreenChanged && watched.indexOf(w) < 0) {
        watched.push(w);
        w.fullScreenChanged.connect(tell);
    }
    tell();
}

(workspace.windowRemoved || workspace.clientRemoved).connect(function (w) {
    var i = watched.indexOf(w);
    if (i >= 0) {
        watched.splice(i, 1);
    }
});
(workspace.windowActivated || workspace.clientActivated).connect(changed);
changed();
