// Runs inside KWin (Plasma 5 and 6): tells MiniToo Studio which programs have a window and which
// one is in front. No titles.
function all() {
    return workspace.windowList ? workspace.windowList() : workspace.clientList();
}
function row(w) {
    return [w.pid, String(w.desktopFileName || w.resourceClass || ""), !!w.minimized];
}
function tell(removed) {
    var a = workspace.activeWindow !== undefined ? workspace.activeWindow : workspace.activeClient;
    // panels, menus and notices are no program to be in; without any window it is the desktop
    var front = null;
    if (!a || a === removed) {
        front = [0, "plasmashell", false];
    } else if (a.normalWindow || a.dialog || a.utility || a.desktopWindow) {
        front = row(a);
    }
    var list = all().filter(function (w) { return w !== removed && (w.normalWindow || w.dialog); }).map(row);
    callDBus("@SERVICE@", "/windows", "io.github.minitoo.Windows", "Update", JSON.stringify({ front: front, list: list }));
}
function changed() {
    tell(null);
}
function added(w) {
    w.minimizedChanged.connect(changed);
    tell(null);
}
all().forEach(function (w) { w.minimizedChanged.connect(changed); });
(workspace.windowAdded || workspace.clientAdded).connect(added);
(workspace.windowRemoved || workspace.clientRemoved).connect(tell);
(workspace.windowActivated || workspace.clientActivated).connect(changed);
tell(null);
