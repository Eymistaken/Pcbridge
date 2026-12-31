var request = REQUEST;
function normalize(value) {
    var text = String(value === undefined || value === null ? "" : value);
    try { text = text.normalize("NFKC"); } catch (e) {}
    return text.replace(/([a-z0-9])([A-Z])/g, "$1 $2").toLowerCase()
               .replace(/[\s._-]+/g, " ").trim();
}
function fieldScore(query, value) {
    if (!value) return 0;
    if (value === query) return 3;
    if (value.indexOf(query) === 0 || value.slice(-query.length) === query) return 2;
    return value.indexOf(query) >= 0 ? 1 : 0;
}
function describe(w) {
    if (!w) return {found: false, app: "", title: "", geometry: null};
    var g = w.frameGeometry;
    return {found: true,
            app: String(w.desktopFileName || w.resourceClass || "").slice(0, 200),
            title: String(w.caption || "").slice(0, 200),
            geometry: [g.x, g.y, g.width, g.height]};
}
var out = {ok: true};
if (request.cmd === "activate") {
    var query = normalize(request.target);
    var ranked = [];
    var list = workspace.windowList();
    for (var i = 0; query && query.length <= 200 && i < list.length; i++) {
        var w = list[i];
        if (!w || w.skipTaskbar || !w.normalWindow) continue;
        var score = Math.max(fieldScore(query, normalize(w.caption)),
                             fieldScore(query, normalize(w.resourceClass)),
                             fieldScore(query, normalize(w.desktopFileName)));
        if (score > 0) ranked.push({w: w, score: score});
    }
    var best = 0;
    for (var j = 0; j < ranked.length; j++) best = Math.max(best, ranked[j].score);
    var top = ranked.filter(function (item) { return item.score === best; });
    out.activated = false;
    if (top.length === 1) {
        var target = top[0].w;
        if (target.minimized) target.minimized = false;
        workspace.activeWindow = target;
        out.activated = workspace.activeWindow === target;
    }
    out.ambiguous = top.length > 1;
    var d = describe(workspace.activeWindow);
    out.app = d.app; out.title = d.title;
} else if (request.cmd === "focused") {
    var f = describe(workspace.activeWindow);
    out.found = f.found; out.app = f.app; out.title = f.title; out.geometry = f.geometry;
} else {
    out = {ok: false, error: "unknown command"};
}
callDBus("NAME", "/", "io.github.eymistaken.Pcbridge.KWin", "Reply", JSON.stringify(out));
