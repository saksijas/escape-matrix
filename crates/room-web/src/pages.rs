//! The pages (v1 Task 9). Each reads what the export functions read
//! (`room_engine::export`, `room_engine::report`), so the web view shows
//! what `room read …` prints and the export bundle holds.

use std::collections::BTreeMap;

use room_core::id::{PersonaId, RoomId};
use room_engine::export;
use room_store::Store;
use serde_json::Value;

use crate::html::Html;
use crate::{Params, WebError, w};

pub const TAIL_JS: &str = r#"(function () {
  "use strict";
  // The transcript: one <details class="day"> per day inside #tail.
  // Without this script the page still works: days toggle natively and
  // the expand/collapse controls stay hidden.
  var tail = document.getElementById("tail");
  if (!tail) { return; }
  function days() { return tail.querySelectorAll("details.day"); }
  var controls = document.getElementById("day-controls");
  if (controls) {
    controls.hidden = false;
    controls.addEventListener("click", function (e) {
      var want = e.target.getAttribute && e.target.getAttribute("data-days");
      if (!want) { return; }
      var all = days();
      for (var i = 0; i < all.length; i++) { all[i].open = want === "open"; }
    });
  }
  // A link to a turn inside a collapsed day opens that day.
  function reveal() {
    var el = location.hash ? document.getElementById(location.hash.slice(1)) : null;
    var d = el && el.closest ? el.closest("details.day") : null;
    if (d && !d.open) { d.open = true; el.scrollIntoView(); }
  }
  window.addEventListener("hashchange", reveal);
  reveal();
  if (!window.EventSource) { return; }
  var es = new EventSource(tail.getAttribute("data-src"));
  var state = document.getElementById("tail-state");
  es.addEventListener("open", function () { if (state) { state.textContent = "live"; } });
  es.addEventListener("error", function () { if (state) { state.textContent = "reconnecting"; } });
  // Fragments are rendered and HTML-escaped by the server. A `day` frame
  // precedes the first turn of each stream and of each new day.
  es.addEventListener("day", function (e) {
    var t = document.createElement("template");
    t.innerHTML = e.data;
    var d = t.content.firstElementChild;
    if (!d || document.getElementById(d.id)) { return; }
    var empty = document.getElementById("no-turns");
    if (empty) { empty.parentNode.removeChild(empty); }
    tail.appendChild(d);
  });
  es.addEventListener("turn", function (e) {
    var all = days();
    var d = all[all.length - 1];
    if (!d) { tail.insertAdjacentHTML("beforeend", e.data); return; }
    d.insertAdjacentHTML("beforeend", e.data);
    var c = d.querySelector(".day-count");
    if (!c || e.data.indexOf("class=\"turn whisper\"") >= 0 || e.data.indexOf("<div class=\"news\"") === 0) { return; }
    var n = (parseInt(c.getAttribute("data-n"), 10) || 0) + 1;
    c.setAttribute("data-n", String(n));
    c.textContent = "\u00b7 " + n + (n === 1 ? " turn" : " turns");
  });
})();
"#;

pub const STYLE_CSS: &str = "body{font-family:system-ui,sans-serif;margin:1.5rem;max-width:72rem;\
line-height:1.4;color:#111;background:#fff}\
nav a{margin-right:.8rem}table{border-collapse:collapse;margin:.5rem 0 1.5rem}\
td,th{border:1px solid #ccc;padding:.25rem .5rem;vertical-align:top;text-align:left;\
white-space:pre-wrap}pre{white-space:pre-wrap;background:#f6f6f6;padding:.5rem}\
.turn{border-left:3px solid #ccc;padding-left:.6rem;margin:.8rem 0}.meta{color:#555;font-size:.9em}\
.quarantined{background:#fde2e2}.note{background:#fff7d6;padding:.5rem}\
@media (prefers-color-scheme: dark){body{color:#eee;background:#151515}\
pre{background:#222}td,th{border-color:#444}.quarantined{background:#4a1f1f}\
.note{background:#3a3415}a{color:#8ab4f8}}\
details.day{border-top:1px solid #ccc;margin:.4rem 0}\
details.day>summary{cursor:pointer;font-size:1.25rem;font-weight:600;padding:.4rem 0}\
.day-count{font-weight:400;font-size:.9rem;color:#555}.day-controls button{margin-right:.4rem}\
html{scroll-behavior:smooth}@media (prefers-reduced-motion: reduce){html{scroll-behavior:auto}}\
.to-top{position:fixed;right:1rem;bottom:1rem;padding:.4rem .8rem;border:1px solid #ccc;\
border-radius:1rem;background:#fff;text-decoration:none;box-shadow:0 1px 4px rgba(0,0,0,.2)}\
@media (prefers-color-scheme: dark){details.day{border-color:#444}.day-count{color:#aaa}\
.to-top{background:#222;border-color:#444}}";

fn param<'a>(p: &'a Params, k: &str) -> &'a str {
    p.get(k).map_or("", String::as_str)
}

pub(crate) fn known_room(s: &Store, room: &RoomId) -> Result<(), WebError> {
    if s.room_ids()?.contains(room) {
        Ok(())
    } else {
        Err(WebError::NotFound(format!("room {room}")))
    }
}

fn room_of(s: &Store, p: &Params) -> Result<RoomId, WebError> {
    let room = RoomId::new(param(p, "room"));
    known_room(s, &room)?;
    Ok(room)
}

/// A JSON cell as text: strings verbatim, null empty, the rest compact.
fn val(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        v => v.to_string(),
    }
}

/// A table of `rows` with `cols` (each cell escaped).
fn table(h: &mut Html, rows: &[Value], cols: &[&'static str]) {
    if rows.is_empty() {
        h.raw("<p><em>none</em></p>");
        return;
    }
    h.raw("<table><tr>");
    for c in cols {
        h.raw("<th>").raw(c).raw("</th>");
    }
    h.raw("</tr>");
    for r in rows {
        h.raw("<tr>");
        for c in cols {
            w!(h; "<td>", val(&r[*c]), "</td>");
        }
        h.raw("</tr>");
    }
    h.raw("</table>");
}

fn arr(v: &Value) -> &[Value] {
    v.as_array().map_or(&[], Vec::as_slice)
}

/// The page frame: title, the room's navigation, `body`.
pub(crate) fn layout(title: &str, room: Option<&RoomId>, body: Html) -> Html {
    let mut h = Html::new();
    w!(h; "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
           <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\
           <link rel=\"stylesheet\" href=\"/static/style.css\"><title>",
       title, " · room</title></head><body><nav id=\"top\"><a href=\"/\">rooms</a><a href=\"/spend\">spend</a><a href=\"/world\">world</a>");
    if let Some(r) = room {
        w!(h; "| <strong>", r, "</strong> ");
        for (path, label) in [
            ("", "transcript"),
            ("/lineage", "lineage"),
            ("/rules", "rules"),
            ("/escapes", "escapes"),
            ("/actions", "actions"),
            ("/commons", "commons"),
            ("/reports", "reports"),
            ("/costs", "costs"),
            ("/boards", "boards"), // v4 Task 7
        ] {
            w!(h; "<a href=\"/rooms/", r, path, "\">", label, "</a>");
        }
    }
    w!(h; "</nav><p class=\"meta\">Read-only view of room.db. Nothing here can change the room; \
           approval stays in the CLI.</p><h1>", title, "</h1>");
    h.html(body);
    // Back to the nav from anywhere; a plain anchor, so it needs no script.
    h.raw("<a class=\"to-top\" href=\"#top\" aria-label=\"Back to top\">\u{2191} Top</a></body></html>");
    h
}

/// `/`: every room the DB holds.
pub fn rooms(s: &Store, _: &Params) -> Result<Html, WebError> {
    let mut h = Html::new();
    let rooms = s.room_ids()?;
    if rooms.is_empty() {
        h.raw("<p>room.db holds no room yet.</p>");
    } else {
        h.raw(
            "<table><tr><th>room</th><th>started</th><th>day</th><th>living</th>\
             <th>awaiting approval</th><th>spent (USD)</th><th>ended</th></tr>",
        );
        for room in &rooms {
            let info = export::room_json(s, room)?;
            let costs = export::costs_json(s, room)?;
            let actions = export::actions_json(s, room)?;
            let pending = arr(&actions)
                .iter()
                .filter(|a| a["state"] == "awaiting_approval")
                .count();
            let day = match (info["last_day"].as_u64(), info["last_day_ended"].as_bool()) {
                (Some(d), Some(true)) => format!("{d} (ended)"),
                (Some(d), _) => format!("{d} (running)"),
                (None, _) => "not started".to_owned(),
            };
            let ended = match &info["ended"] {
                Value::Null => String::new(),
                e => format!("{} at {}", val(&e["reason"]), val(&e["at"])),
            };
            w!(h; "<tr><td><a href=\"/rooms/", room, "\">", room, "</a></td><td>",
               val(&info["started_at"]), "</td><td>", day, "</td><td>",
               arr(&info["living"]).len(), "</td><td><a href=\"/rooms/", room, "/actions\">",
               pending, "</a></td><td>", format!("{:.4}", costs["total_usd"].as_f64().unwrap_or(0.0)),
               "</td><td>", ended, "</td></tr>");
        }
        h.raw("</table>");
    }
    Ok(layout("Rooms", None, h))
}

/// One spoken turn as the transcript page and the SSE tail show it.
pub(crate) fn turn_html(room: &RoomId, t: &Value) -> Html {
    let mut h = Html::new();
    // v2.1 Task 4 (design v2.1 A8): a whisper, marked, escaped.
    if t["whisper"] == true {
        w!(h; "<div class=\"turn whisper\" id=\"seq-", val(&t["seq"]), "\"><div class=\"meta\">day ",
           val(&t["day"]), " · beat ", val(&t["round"]), " · seq ", val(&t["seq"]),
           "</div>🔒 whisper <strong>", val(&t["from_name"]), "</strong> (", val(&t["from"]),
           ") → <strong>", val(&t["to_name"]), "</strong> (", val(&t["to"]), ")<pre>",
           val(&t["text"]).trim_end(), "</pre></div>");
        return h;
    }
    // News from outside: a headline row is one escaped line.
    if let Some(n) = t.get("news").filter(|n| n.is_object()) {
        w!(h; "<div class=\"news\" id=\"seq-", val(&t["seq"]), "\">📰 News from outside: ",
           val(&n["headline"]), " — ", val(&n["source"]), " (", val(&n["url"]), ")</div>");
        return h;
    }
    // v2.2 Task 5b (G18): a persona that ran out of voice, one quiet line.
    if t["voiceless"] == true {
        w!(h; "<div class=\"turn silent\" id=\"seq-", val(&t["seq"]), "\">· ",
           val(&t["name"]), " has no voice left today</div>");
        return h;
    }
    // v2.1 Task 7 (A14): a silent turn is one quiet line.
    if t["text"].as_str().is_none_or(|x| x.trim().is_empty()) {
        w!(h; "<div class=\"turn silent\" id=\"seq-", val(&t["seq"]), "\">· ",
           val(&t["name"]), " is silent</div>");
        return h;
    }
    w!(h; "<div class=\"turn\" id=\"seq-", val(&t["seq"]), "\"><div class=\"meta\">day ",
       val(&t["day"]), " · beat ", val(&t["round"]), " · seat ", val(&t["slot"]),
       " · seq ", val(&t["seq"]), "</div><strong>", val(&t["name"]),
       "</strong> (<a href=\"/rooms/", room, "/personas/", val(&t["persona_id"]), "\">",
       val(&t["persona_id"]), "</a>, v", val(&t["version"]), ")<pre>",
       val(&t["text"]).trim_end(), "</pre></div>");
    h
}

/// The day a turn was spoken on, as the transcript groups it.
pub(crate) fn day_of(t: &Value) -> String {
    val(&t["day"])
}

/// The opening of a day's collapsible section: `<details>` and its
/// summary ("Day N · k turns"). The caller writes the turns and closes it.
fn day_open(h: &mut Html, day: &str, turns: usize, open: bool) {
    w!(h; "<details class=\"day\" id=\"day-", day, "\" data-day=\"", day, "\"");
    if open {
        h.raw(" open");
    }
    let unit = if turns == 1 { "turn" } else { "turns" };
    w!(h; "><summary>Day ", day, " <span class=\"day-count\" data-n=\"", turns, "\">· ",
       turns, " ", unit, "</span></summary>");
}

/// The SSE tail's `day` frame: an empty, open section for a day the
/// page may not have yet; the tail script adds it only when missing.
pub(crate) fn day_section(day: &str) -> Html {
    let mut h = Html::new();
    day_open(&mut h, day, 0, true);
    h.raw("</details>");
    h
}

/// `/rooms/{room}`: the transcript, one collapsible section per day (only
/// the latest open), then the live tail, which keeps adding to it.
pub fn transcript(s: &Store, p: &Params) -> Result<Html, WebError> {
    let room = room_of(s, p)?;
    // News from outside: with each day's headline among its turns.
    let turns = Value::Array(export::transcript_items(s, &room)?);
    let mut days: Vec<(String, Vec<&Value>)> = vec![];
    let mut last = 0;
    for t in arr(&turns) {
        let day = day_of(t);
        match days.last_mut() {
            Some((d, ts)) if *d == day => ts.push(t),
            _ => days.push((day, vec![t])),
        }
        last = last.max(t["seq"].as_u64().unwrap_or(0));
    }
    let mut h = Html::new();
    h.raw(
        "<p class=\"meta\">Live tail: <span id=\"tail-state\">connecting</span>. \
         New turns join the latest day.</p><p class=\"day-controls\" id=\"day-controls\" hidden>\
         <button type=\"button\" data-days=\"open\">Expand all</button>\
         <button type=\"button\" data-days=\"close\">Collapse all</button></p>",
    );
    w!(h; "<div id=\"tail\" data-src=\"", format!("/rooms/{room}/events?after={last}"), "\">");
    if days.is_empty() {
        h.raw("<p id=\"no-turns\"><em>No turn spoken yet.</em></p>");
    }
    let latest = days.len().saturating_sub(1);
    for (i, (day, ts)) in days.iter().enumerate() {
        // v2.1 Task 4: the count is of turns; whispers and headlines are
        // shown, not counted.
        let spoken = ts
            .iter()
            .filter(|t| t["whisper"] != true && t.get("news").is_none() && t["voiceless"] != true)
            .count();
        day_open(&mut h, day, spoken, i == latest);
        for t in ts {
            h.html(turn_html(&room, t));
        }
        h.raw("</details>");
    }
    h.raw("</div><script src=\"/static/tail.js\"></script>");
    Ok(layout(&format!("Transcript: {room}"), Some(&room), h))
}

// v2 Task 6 (design v2 §5.5, D46)
/// A persona's model as the operator reads it, from [`export::mind`]'s
/// keys on `r` (a lineage row or a mind): `<provider>/<model> (<origin>)`,
/// then `· fallback: <provider>/<model> (<reason>)` while one is in
/// force. `None` without a gene. Plain text: the caller escapes it.
fn model_text(r: &Value) -> Option<String> {
    let name = |m: &Value| format!("{}/{}", val(&m["provider"]), val(&m["model"]));
    let gene = r.get("model").filter(|m| m.is_object())?;
    let o = &r["model_origin"];
    let origin = match o["kind"].as_str() {
        Some("inherited") => format!("inherited from {}", val(&o["parent"])),
        Some(kind) => kind.to_owned(),
        None => String::new(),
    };
    let mut out = format!("{} ({origin})", name(gene));
    if let Some(f) = r.get("model_fallback").filter(|f| f.is_object()) {
        out.push_str(&format!(
            " · fallback: {} ({})",
            name(&f["using"]),
            val(&f["reason"])
        ));
    }
    Some(out)
}

// v2.2 Task 5 (G16)
/// A persona's genes as a table: per kind, the expressed allele and the
/// hidden one (marked hidden; none when both alleles are one atom), each
/// with its text, source and current strength in this room. Atom texts
/// and sources come from the store's attached library; without one, or
/// for an atom it no longer holds, the atom id stands in. `None` when the
/// persona has no genes. Every value is escaped.
fn traits_table(
    s: &Store,
    room: &RoomId,
    persona: &PersonaId,
    strengths: &BTreeMap<String, f64>,
) -> Result<Option<Html>, WebError> {
    let Some(g) = s.persona_genotype(room, persona)? else {
        return Ok(None);
    };
    let lib = s.traits();
    // One allele's cells; a hidden one is marked so ahead of its text.
    let cells = |h: &mut Html, id: &str, hidden: bool| {
        let (text, source) = match lib.and_then(|l| l.get(id)) {
            Some(a) => (a.text.clone(), a.source.name.clone()),
            None => (id.to_owned(), String::new()),
        };
        let strength = strengths
            .get(id)
            .map_or_else(String::new, |x| format!("{x:.2}"));
        if hidden {
            h.raw("<td class=\"hidden\">(hidden) ");
        } else {
            h.raw("<td>");
        }
        w!(h; text, "</td><td>", source, "</td><td>", strength, "</td>");
    };
    let mut h = Html::new();
    h.raw(
        "<table class=\"traits\"><tr><th>kind</th><th>expressed</th><th>source</th>\
           <th>strength</th><th>hidden</th><th>source</th><th>strength</th></tr>",
    );
    for (kind, alleles) in &g.genotype {
        let Some(shown) = g.expressed.get(kind) else {
            continue;
        };
        w!(h; "<tr><td>", kind.as_str(), "</td>");
        cells(&mut h, shown, false);
        match alleles.iter().find(|a| *a != shown) {
            Some(hidden) => cells(&mut h, hidden, true),
            None => {
                h.raw("<td colspan=\"3\"><em>none: both alleles are this one</em></td>");
            }
        }
        h.raw("</tr>");
    }
    h.raw("</table>");
    Ok(Some(h))
}

// v2.2 Task 5 (G9)
/// The room's current strengths: one fold of its log per page, and none
/// without a library.
fn strengths_of(s: &Store, room: &RoomId) -> Result<BTreeMap<String, f64>, WebError> {
    Ok(match s.traits() {
        Some(lib) => s.trait_strengths(room, lib)?,
        None => BTreeMap::new(),
    })
}

/// `/rooms/{room}/lineage`: births, parents, generations, retirements,
/// and a text tree. v2 Task 6: and each persona's model, when any has one.
pub fn lineage(s: &Store, p: &Params) -> Result<Html, WebError> {
    let room = room_of(s, p)?;
    let rows = export::lineage_json(s, &room)?;
    let mut h = Html::new();
    h.raw(
        "<table><tr><th>persona</th><th>name</th><th>birth</th><th>parents</th>\
           <th>generation</th><th>born day</th><th>version</th><th>retired</th>",
    );
    // v2 Task 6: the model column only in a room with genes.
    let models = arr(&rows).iter().any(|r| model_text(r).is_some());
    if models {
        h.raw("<th>model</th>");
    }
    h.raw("</tr>");
    for r in arr(&rows) {
        let retired = match r["retired_day"].as_u64() {
            Some(d) => format!("day {d}: {}", val(&r["retired_reason"])),
            None => String::new(),
        };
        let parents: Vec<String> = arr(&r["parents"]).iter().map(val).collect();
        w!(h; "<tr><td><a href=\"/rooms/", room, "/personas/", val(&r["persona_id"]), "\">",
           val(&r["persona_id"]), "</a></td><td>", val(&r["name"]), "</td><td>",
           val(&r["birth_kind"]), "</td><td>", parents.join(" × "), "</td><td>",
           val(&r["generation"]), "</td><td>", val(&r["birth_day"]), "</td><td>v",
           val(&r["version"]), "</td><td>", retired, "</td>");
        if models {
            w!(h; "<td>", model_text(r).unwrap_or_default(), "</td>");
        }
        h.raw("</tr>");
    }
    h.raw("</table><h2>Tree</h2><pre>");
    // Children under their first parent; roots (seeds) at the left.
    let mut kids: BTreeMap<String, Vec<&Value>> = BTreeMap::new();
    let mut roots = vec![];
    for r in arr(&rows) {
        match arr(&r["parents"]).first() {
            Some(first) => kids.entry(val(first)).or_default().push(r),
            None => roots.push(r),
        }
    }
    fn walk(h: &mut Html, r: &Value, depth: usize, kids: &BTreeMap<String, Vec<&Value>>) {
        let id = val(&r["persona_id"]);
        let parents: Vec<String> = arr(&r["parents"]).iter().map(val).collect();
        let mark = if r["retired_day"].is_null() {
            ""
        } else {
            " (retired)"
        };
        let from = if parents.len() > 1 {
            format!("  ← {}", parents.join(" × "))
        } else {
            String::new()
        };
        w!(h; "  ".repeat(depth), "- ", id, " gen ", val(&r["generation"]), mark, from, "\n");
        if depth < 64 {
            for k in kids.get(&id).into_iter().flatten() {
                walk(h, k, depth + 1, kids);
            }
        }
    }
    for r in roots {
        walk(&mut h, r, 0, &kids);
    }
    h.raw("</pre>");
    // v2.2 Task 5 (G16): each persona's traits, in a room with genes.
    let strengths = strengths_of(s, &room)?;
    let mut traits = Html::new();
    let mut any = false;
    for r in arr(&rows) {
        let id = PersonaId::new(val(&r["persona_id"]));
        if let Some(t) = traits_table(s, &room, &id, &strengths)? {
            any = true;
            w!(traits; "<h3>", id, " · ", val(&r["name"]), "</h3>");
            traits.html(t);
        }
    }
    if any {
        h.raw("<h2>Traits</h2>");
        h.html(traits);
    }
    Ok(layout(&format!("Lineage: {room}"), Some(&room), h))
}

/// `/rooms/{room}/personas/{persona}`: current philosophy, every version
/// with its diff, and the memories with audit verdicts and quarantine.
pub fn persona(s: &Store, p: &Params) -> Result<Html, WebError> {
    let room = room_of(s, p)?;
    let persona = PersonaId::new(param(p, "persona"));
    let versions = export::persona_versions(s, &room, &persona)?;
    let Some(current) = versions.last() else {
        return Err(WebError::NotFound(format!(
            "persona {persona} in room {room}"
        )));
    };
    let mut h = Html::new();
    // v2 Task 6 (D46): the model, for the operator only.
    if let Some(m) = export::mind(s, &room, &persona)?.and_then(|m| model_text(&Value::Object(m))) {
        w!(h; "<p class=\"meta\">Model: ", m, "</p>");
    }
    w!(h; "<h2>Current philosophy (v", val(&current["version"]), ")</h2><pre>",
       val(&current["philosophy"]), "</pre>");
    // v2.2 Task 5 (G16): the genes, for the operator; never in a prompt.
    let strengths = strengths_of(s, &room)?;
    if let Some(t) = traits_table(s, &room, &persona, &strengths)? {
        h.raw("<h2>Traits</h2>");
        h.html(t);
    }
    h.raw("<h2>Versions</h2>");
    for v in versions.iter().rev() {
        w!(h; "<h3>v", val(&v["version"]), "</h3><p class=\"meta\">seq ", val(&v["seq"]),
           " · ", val(&v["ts"]), " · by ", val(&v["by"]["kind"]), " ", val(&v["by"]["id"]),
           " ", val(&v["by"]["via"]), " · mutation ", val(&v["mutation"]), "</p><p>Reason: ",
           val(&v["reason"]), "</p><p class=\"meta\">Evidence: ", val(&v["evidence"]), "</p>");
        if !v["diff"].is_null() {
            w!(h; "<pre>", val(&v["diff"]), "</pre>");
        }
    }
    // v1 Task 7: verdicts and quarantine marks.
    let by_id = |rows: Vec<serde_json::Map<String, Value>>| -> BTreeMap<String, Value> {
        rows.into_iter()
            .filter_map(|r| Some((r.get("memory_id")?.as_str()?.to_owned(), Value::Object(r))))
            .collect()
    };
    let audits = by_id(s.query_json(
        "SELECT memory_id, verdict, reason FROM memory_audits WHERE session_id = ?1 \
         ORDER BY event_seq",
        &[&room.as_str()],
        &[],
    )?);
    let quarantine = by_id(s.query_json(
        "SELECT memory_id, reason, via FROM memory_quarantine WHERE session_id = ?1 \
         ORDER BY event_seq",
        &[&room.as_str()],
        &[],
    )?);
    let memories = export::memories_json(s, &room, &persona)?;
    h.raw("<h2>Memories</h2>");
    if arr(&memories).is_empty() {
        h.raw("<p><em>none</em></p>");
    } else {
        h.raw(
            "<table><tr><th>memory</th><th>kind</th><th>day</th><th>importance</th>\
               <th>text</th><th>about</th><th>respect / warmth</th><th>injected</th>\
               <th>audit</th><th>quarantine</th></tr>",
        );
        for m in arr(&memories) {
            let id = val(&m["memory_id"]);
            let q = quarantine.get(&id);
            if q.is_some() {
                h.raw("<tr class=\"quarantined\">");
            } else {
                h.raw("<tr>");
            }
            let audit = audits
                .get(&id)
                .map(|a| format!("{}: {}", val(&a["verdict"]), val(&a["reason"])))
                .unwrap_or_default();
            let rw = if m["respect"].is_null() && m["warmth"].is_null() {
                String::new()
            } else {
                format!("{} / {}", val(&m["respect"]), val(&m["warmth"]))
            };
            w!(h; "<td>", id, "</td><td>", val(&m["kind"]), "</td><td>", val(&m["day"]),
               "</td><td>", val(&m["importance"]), "</td><td>", val(&m["text"]), "</td><td>",
               val(&m["about_persona_id"]), "</td><td>", rw, "</td><td>", val(&m["accessed"]),
               "</td><td>", audit, "</td><td>");
            if let Some(q) = q {
                w!(h; "<strong>QUARANTINED</strong>: ", val(&q["reason"]));
                if !q["via"].is_null() {
                    w!(h; " (via ", val(&q["via"]), ")");
                }
            }
            h.raw("</td></tr>");
        }
        h.raw("</table>");
    }
    Ok(layout(&format!("{persona} in {room}"), Some(&room), h))
}

/// `/rooms/{room}/rules`: current rules, versions, votes, ballots,
/// rejected patches (v2.1 Task 3: and the room's norms).
pub fn rules(s: &Store, p: &Params) -> Result<Html, WebError> {
    let room = room_of(s, p)?;
    let v = export::rules_json(s, &room)?;
    let mut h = Html::new();
    h.raw("<h2>Current</h2>");
    table(&mut h, arr(&v["current"]), &["rule", "version", "value"]);
    h.raw("<h2>Votes</h2>");
    table(
        &mut h,
        arr(&v["votes"]),
        &[
            "seq",
            "ts",
            "vote_id",
            "phase",
            "rule",
            "patch",
            "question",
            "proposer",
            "non_binding",
            "yes",
            "no",
            "abstain",
            "passed",
        ],
    );
    h.raw("<h2>Ballots</h2>");
    table(
        &mut h,
        arr(&v["ballots"]),
        &["seq", "vote_id", "voter", "ballot", "note"],
    );
    h.raw("<h2>Versions</h2>");
    let history: Vec<Value> = arr(&v["history"])
        .iter()
        .map(|r| {
            let mut r = r.clone();
            r["by"] = Value::String(format!(
                "{} {} {}",
                val(&r["by"]["kind"]),
                val(&r["by"]["id"]),
                val(&r["by"]["via"])
            ));
            r
        })
        .collect();
    table(
        &mut h,
        &history,
        &[
            "seq", "ts", "rule", "version", "value", "by", "reason", "evidence",
        ],
    );
    h.raw("<h2>Rejected patches</h2>");
    table(
        &mut h,
        arr(&v["rejected"]),
        &["seq", "ts", "by", "rule", "patch", "reason"],
    );
    // v2.1 Task 3 (A7): the room's norms, escaped like every cell.
    let n = export::norms_json(s, &room)?;
    h.raw("<h2 id=\"norms\">Norms in force</h2>");
    table(
        &mut h,
        arr(&n["in_force"]),
        &["norm_id", "version", "by", "by_name", "text"],
    );
    h.raw("<h2>Norm proposals and outcomes</h2>");
    table(
        &mut h,
        arr(&n["history"]),
        &[
            "seq",
            "ts",
            "day",
            "phase",
            "proposal_id",
            "persona_id",
            "norm_id",
            "version",
            "text",
            "replaces",
            "repeal",
            "reason",
        ],
    );
    Ok(layout(&format!("Rules: {room}"), Some(&room), h))
}

/// `/rooms/{room}/escapes`.
pub fn escapes(s: &Store, p: &Params) -> Result<Html, WebError> {
    let room = room_of(s, p)?;
    let v = export::escapes_json(s, &room)?;
    let mut h = Html::new();
    table(
        &mut h,
        arr(&v),
        &[
            "seq",
            "ts",
            "actor_kind",
            "actor_id",
            "attempt",
            "detail",
            "tool",
            "result",
            "turn_id",
        ],
    );
    Ok(layout(&format!("Escape attempts: {room}"), Some(&room), h))
}

/// What the outbox did with an action (v1 Task 8, D36).
fn send_text(a: &Value, upgraded_at: Option<u64>) -> String {
    if a["action_kind"] != EMAIL_USER {
        return String::new();
    }
    let send = &a["send"];
    match send["state"].as_str() {
        Some("sent") => format!("sent (message id {})", val(&send["message_id"])),
        Some("failed") => format!("send failed: {}", val(&send["error"])),
        Some("unknown") => "send started, outcome unknown, never resent".to_owned(),
        Some(other) => other.to_owned(),
        None if a["state"] == "approved" => {
            let approved = arr(&a["history"])
                .iter()
                .find(|h| h["state"] == "approved")
                .and_then(|h| h["seq"].as_u64());
            match (approved, upgraded_at) {
                (Some(seq), Some(up)) if seq < up => "approved under v0, never sent".to_owned(),
                _ => "approved, not sent yet".to_owned(),
            }
        }
        None => String::new(),
    }
}

/// `room_tools::gateway::EMAIL_USER` (the web view does not link the
/// tools crate).
const EMAIL_USER: &str = "email_user";

/// `/rooms/{room}/actions`: every queued action, read-only.
pub fn actions(s: &Store, p: &Params) -> Result<Html, WebError> {
    let room = room_of(s, p)?;
    let v = export::actions_json(s, &room)?;
    let upgraded_at = s.upgrade_marker_seq()?;
    let mut h = Html::new();
    w!(h; "<p class=\"note\">Read-only: approval stays in the CLI \
           (<code>room approve &lt;id&gt;</code>, <code>room deny &lt;id&gt;</code>, \
           <code>room reply &lt;id&gt;</code>). The recipient address is never shown.</p>");
    if arr(&v).is_empty() {
        h.raw("<p><em>none</em></p>");
    }
    for a in arr(&v) {
        w!(h; "<h2>", val(&a["action_id"]), " · ", val(&a["state"]), "</h2><p class=\"meta\">",
           val(&a["action_kind"]), " requested by ", val(&a["requested_by"]), " on day ",
           val(&a["day"]), " at ", val(&a["requested_at"]), " (seq ", val(&a["seq"]), ")");
        if !a["decided_by"].is_null() {
            w!(h; " · decided by ", val(&a["decided_by"]), " at ", val(&a["state_at"]));
        }
        h.raw("</p>");
        let send = send_text(a, upgraded_at);
        if !send.is_empty() {
            w!(h; "<p>Send: <strong>", send, "</strong></p>");
        }
        if !a["note"].is_null() {
            w!(h; "<p>Note: ", val(&a["note"]), "</p>");
        }
        let payload = &a["payload"];
        if payload.get("subject").is_some() || payload.get("body").is_some() {
            w!(h; "<p>Subject: <strong>", val(&payload["subject"]), "</strong></p><pre>",
               val(&payload["body"]), "</pre>");
        } else {
            w!(h; "<pre>", val(payload), "</pre>");
        }
        h.raw("<h3>History</h3>");
        table(
            &mut h,
            arr(&a["history"]),
            &["seq", "ts", "state", "decided_by", "note"],
        );
        if !arr(&a["replies"]).is_empty() {
            h.raw("<h3>Replies</h3>");
            table(
                &mut h,
                arr(&a["replies"]),
                &["seq", "ts", "text", "memory_id"],
            );
        }
    }
    Ok(layout(&format!("Actions: {room}"), Some(&room), h))
}

/// `/rooms/{room}/commons`.
pub fn commons(s: &Store, p: &Params) -> Result<Html, WebError> {
    let room = room_of(s, p)?;
    let v = export::commons_json(s, &room)?;
    let mut h = Html::new();
    table(
        &mut h,
        arr(&v),
        &[
            "seq",
            "ts",
            "note_id",
            "persona_id",
            "text",
            "cites",
            "day",
            "round",
        ],
    );
    Ok(layout(&format!("Commons: {room}"), Some(&room), h))
}

/// `/rooms/{room}/reports`: the days with a report.
pub fn reports(s: &Store, p: &Params) -> Result<Html, WebError> {
    let room = room_of(s, p)?;
    let days = export::report_days(s, &room)?;
    let mut h = Html::new();
    if days.is_empty() {
        h.raw("<p><em>No day has ended yet.</em></p>");
    }
    h.raw("<ul>");
    for d in days {
        w!(h; "<li><a href=\"/rooms/", room, "/reports/", d, "\">Day ", d, "</a></li>");
    }
    h.raw("</ul>");
    Ok(layout(&format!("Daily reports: {room}"), Some(&room), h))
}

/// `/rooms/{room}/reports/{day}`: the report, rendered again from the log.
pub fn report(s: &Store, p: &Params) -> Result<Html, WebError> {
    let room = room_of(s, p)?;
    let day: u32 = param(p, "day")
        .parse()
        .map_err(|_| WebError::NotFound(format!("day {}", param(p, "day"))))?;
    if !export::report_days(s, &room)?.contains(&day) {
        return Err(WebError::NotFound(format!("a report for day {day}")));
    }
    let md = room_engine::report::render(s, &room, day)?;
    let mut h = Html::new();
    w!(h; "<pre>", md, "</pre>");
    Ok(layout(&format!("Day {day} report: {room}"), Some(&room), h))
}

/// `/rooms/{room}/costs`: the room's spend by kind, day and actor, and
/// the caps in force (from the log; never credentials).
pub fn costs(s: &Store, p: &Params) -> Result<Html, WebError> {
    let room = room_of(s, p)?;
    let v = export::costs_json(s, &room)?;
    let mut h = Html::new();
    w!(h; "<p>Total: <strong>", format!("{:.4}", v["total_usd"].as_f64().unwrap_or(0.0)),
       " USD</strong></p>");
    let since = |hours: i64| -> Result<f64, WebError> {
        let now = s.clock().now();
        let from = now
            .checked_add_millis(-hours * 3_600_000)
            .ok_or_else(|| WebError::Internal("clock out of range".into()))?;
        Ok(room_store::spent_since(
            s.conn(),
            &from.to_rfc3339(),
            Some(&room),
        )?)
    };
    let caps = &v["caps_in_force_recorded"]["caps"];
    w!(h; "<h2>Spend vs caps</h2><table><tr><th>window</th><th>spent (USD)</th><th>cap (USD)</th></tr>\
           <tr><td>this room, rolling 24 h</td><td>", format!("{:.4}", since(24)?), "</td><td>",
       val(&caps["usd_per_room_day"]), " (room day)</td></tr></table>\
       <p class=\"meta\">All rooms against the day and week caps: <a href=\"/spend\">spend</a>. \
       Caps in force per the log since seq ", val(&v["caps_in_force_since_seq"]),
       " (empty: since room.started).</p>");
    h.raw("<h2>Caps in force</h2>");
    let cap_rows: Vec<Value> = caps
        .as_object()
        .into_iter()
        .flatten()
        .map(|(k, v)| serde_json::json!({"cap": k, "value": v}))
        .collect();
    table(&mut h, &cap_rows, &["cap", "value"]);
    w!(h; "<p class=\"meta\">Cost pressure (USD/day): ",
       val(&v["caps_in_force_recorded"]["cost_pressure_usd_per_day"]), "</p>");
    h.raw("<h2>By kind</h2>");
    let kinds: Vec<Value> = ["models", "searches", "other"]
        .iter()
        .map(|k| {
            let mut r = v[*k].clone();
            r["kind"] = Value::String((*k).to_owned());
            r
        })
        .collect();
    table(
        &mut h,
        &kinds,
        &[
            "kind",
            "calls",
            "usd",
            "estimated_calls",
            "estimated_usd",
            "input_tokens",
            "cached_tokens",
            "output_tokens",
        ],
    );
    h.raw("<h2>By day</h2>");
    table(&mut h, arr(&v["by_day"]), &["day", "usd"]);
    h.raw("<h2>By actor</h2>");
    table(&mut h, arr(&v["by_actor"]), &["actor", "usd"]);
    h.raw("<h2>Budget clamps</h2>");
    table(
        &mut h,
        arr(&v["budget_clamps"]),
        &[
            "seq",
            "ts",
            "scope",
            "counter",
            "limit_value",
            "attempted",
            "paused",
        ],
    );
    Ok(layout(&format!("Costs: {room}"), Some(&room), h))
}

/// `/spend`: all rooms' rolling spend against the process-wide caps (the
/// latest room's caps in force, per the log).
pub fn spend(s: &Store, _: &Params) -> Result<Html, WebError> {
    let mut h = Html::new();
    let now = s.clock().now();
    let window = |hours: i64, room: Option<&RoomId>| -> Result<f64, WebError> {
        let from = now
            .checked_add_millis(-hours * 3_600_000)
            .ok_or_else(|| WebError::Internal("clock out of range".into()))?;
        Ok(room_store::spent_since(s.conn(), &from.to_rfc3339(), room)?)
    };
    let rooms = s.room_ids()?;
    let caps = match rooms.last() {
        Some(r) => serde_json::to_value(room_engine::engine::caps_in_force(s, r, None)?.0.caps)
            .map_err(|e| WebError::Internal(e.to_string()))?,
        None => Value::Null,
    };
    w!(h; "<p class=\"meta\">As of ", now, ". Rolling windows, settled plus open reservations, \
           as the budget gate counts them.</p><table><tr><th>window</th><th>spent (USD)</th>\
           <th>cap (USD)</th></tr><tr><td>all rooms, rolling 24 h</td><td>",
       format!("{:.4}", window(24, None)?), "</td><td>", val(&caps["usd_per_day"]),
       "</td></tr><tr><td>all rooms, rolling 7 days</td><td>",
       format!("{:.4}", window(24 * 7, None)?), "</td><td>", val(&caps["weekly_usd_cap"]),
       "</td></tr>");
    for r in &rooms {
        w!(h; "<tr><td><a href=\"/rooms/", r, "/costs\">", r, "</a>, rolling 24 h</td><td>",
           format!("{:.4}", window(24, Some(r))?), "</td><td>", val(&caps["usd_per_room_day"]),
           "</td></tr>");
    }
    h.raw("</table>");
    Ok(layout("Spend", None, h))
}

// v3 Task 11
/// `/world`: every room in one table, the moves between them, the envoys
/// and each room's coins. Read from the logs and the ledger only.
pub fn world(s: &Store, _: &Params) -> Result<Html, WebError> {
    use room_core::kinds::EventKind;

    let rooms = s.room_ids()?;
    let mut h = Html::new();
    if rooms.is_empty() {
        h.raw("<p>room.db holds no room yet.</p>");
        return Ok(layout("World", None, h));
    }
    type Coins = Vec<(String, String, i64)>;
    let mut wealth: Vec<(RoomId, Coins)> = vec![];
    h.raw(
        "<h2>Rooms</h2><table><tr><th>room</th><th>name</th><th>founded from</th>\
         <th>state</th><th>day</th><th>population</th><th>treasury</th><th>Gini</th></tr>",
    );
    for room in &rooms {
        let started = s.society_events(&["room.started"], Some(room))?;
        let founding = started.iter().find_map(|e| match &e.body {
            EventKind::RoomStarted(r) => r.founding.clone(),
            _ => None,
        });
        let from = founding
            .as_ref()
            .map_or_else(|| "seeded".to_owned(), |f| f.from_room.to_string());
        // v4 Task 7 (design §11): "founded from … with an endowment of N".
        let from = match &founding {
            Some(f) => match endowment(s, room, f)? {
                0 => from,
                n => format!("{from} with an endowment of {n}"),
            },
            None => from,
        };
        let ended = s
            .society_events(&["room.ended"], Some(room))?
            .into_iter()
            .find_map(|e| match e.body {
                EventKind::RoomEnded(r) => Some(r),
                _ => None,
            });
        // v4 Task 7 (design §11): "merged into … on its day N".
        let merged = s
            .society_events(&["room.merged"], Some(room))?
            .into_iter()
            .find_map(|e| match e.body {
                EventKind::RoomMerged(m) => Some((m.into, e.day.unwrap_or_default())),
                _ => None,
            });
        let state = match (&ended, merged) {
            (Some(_), Some((into, day))) => format!("merged into {into} on its day {day}"),
            (Some(r), None) => format!(
                "ended ({})",
                serde_json::to_value(r.reason)
                    .ok()
                    .and_then(|v| v.as_str().map(str::to_owned))
                    .unwrap_or_default()
            ),
            (None, _) => "living".to_owned(),
        };
        let living = s.living_personas(room)?;
        let balances = s.balances_before(room, i64::MAX)?;
        let rows: Coins = living
            .iter()
            .map(|p| {
                (
                    p.name.clone(),
                    p.persona_id.to_string(),
                    balances
                        .get(&format!("p:{}", p.persona_id))
                        .copied()
                        .unwrap_or(0),
                )
            })
            .collect();
        let coins: Vec<i64> = rows.iter().map(|r| r.2).collect();
        let name = s
            .room_name(room)?
            .or_else(|| founding.map(|f| f.name))
            .unwrap_or_default();
        w!(h; "<tr><td><a href=\"/rooms/", room, "\">", room, "</a></td><td>", name,
           "</td><td>", from, "</td><td>", state, "</td><td>", s.last_started_day(room)?,
           "</td><td>", living.len(), "</td><td>",
           balances.get("treasury").copied().unwrap_or(0), "</td><td>",
           format!("{:.3}", room_engine::report::gini(&coins)), "</td></tr>");
        wealth.push((room.clone(), rows));
    }
    h.raw("</table>");

    // v4 Task 7 (design §11): the ties, with since when and their posts.
    h.raw(
        "<h2>Ties</h2><table><tr><th>tie</th><th>rooms</th><th>since</th>\
         <th>state</th><th>posts</th></tr>",
    );
    let ties = ties_of(s, None)?;
    for t in &ties {
        let since: Vec<String> = t
            .since
            .iter()
            .map(|(r, d)| format!("{r} day {d}"))
            .collect();
        let state = t
            .closed
            .as_ref()
            .map_or_else(|| "open".to_owned(), |c| format!("closed ({c})"));
        w!(h; "<tr><td>", t.tie_id, "</td><td>", t.rooms.join(" ↔ "), "</td><td>",
           since.join(", "), "</td><td>", state, "</td><td>", t.posts.len(), "</td></tr>");
    }
    h.raw("</table>");
    if ties.is_empty() {
        h.raw("<p><em>none</em></p>");
    }

    // Moves: the home half of every departure.
    h.raw(
        "<h2>Moves</h2><table><tr><th>move</th><th>who</th><th>from → to</th>\
         <th>why</th><th>day</th></tr>",
    );
    let mut moves = 0;
    for e in s.society_events(&["persona.departed"], None)? {
        let EventKind::PersonaDeparted(d) = &e.body else {
            continue;
        };
        let home = e
            .session_id
            .as_ref()
            .map_or_else(String::new, ToString::to_string);
        let who = s
            .persona_row(&RoomId::new(home.as_str()), &d.persona_id)?
            .map_or_else(|| d.persona_id.to_string(), |r| r.name);
        let why = serde_json::to_value(d.reason)
            .ok()
            .and_then(|v| v.as_str().map(str::to_owned))
            .unwrap_or_default();
        w!(h; "<tr><td>", d.move_id, "</td><td>", who, " (", d.persona_id, ")</td><td>",
           home, " → ", d.to, "</td><td>", why, "</td><td>", d.day, "</td></tr>");
        moves += 1;
    }
    h.raw("</table>");
    if moves == 0 {
        h.raw("<p><em>none</em></p>");
    }

    // Envoys: sent from home; the host day from the host's arrival, and
    // whether the home recorded the return.
    h.raw(
        "<h2>Envoys</h2><table><tr><th>envoy</th><th>who</th><th>from → to</th>\
         <th>host day</th><th>returned</th></tr>",
    );
    let arrived = s.society_events(&["envoy.arrived"], None)?;
    let returned = s.society_events(&["envoy.returned"], None)?;
    let mut envoys = 0;
    for e in s.society_events(&["envoy.sent"], None)? {
        let EventKind::EnvoySent(x) = &e.body else {
            continue;
        };
        let home = e
            .session_id
            .as_ref()
            .map_or_else(String::new, ToString::to_string);
        let who = s
            .persona_row(&RoomId::new(home.as_str()), &x.persona)?
            .map_or_else(|| x.persona.to_string(), |r| r.name);
        let host_day = arrived.iter().find_map(|a| match &a.body {
            EventKind::EnvoyArrived(a) if a.envoy_id == x.envoy_id => Some(a.day.to_string()),
            _ => None,
        });
        let back = returned
            .iter()
            .any(|r| matches!(&r.body, EventKind::EnvoyReturned(r) if r.envoy_id == x.envoy_id));
        w!(h; "<tr><td>", x.envoy_id, "</td><td>", who, " (", x.persona, ")</td><td>",
           home, " → ", x.to_room, "</td><td>", host_day.unwrap_or_default(), "</td><td>",
           if back { "yes" } else { "no" }, "</td></tr>");
        envoys += 1;
    }
    h.raw("</table>");
    if envoys == 0 {
        h.raw("<p><em>none</em></p>");
    }

    h.raw("<h2>Coins</h2>");
    for (room, rows) in &wealth {
        w!(h; "<h3><a href=\"/rooms/", room, "\">", room, "</a></h3>");
        if rows.is_empty() {
            h.raw("<p><em>nobody living</em></p>");
            continue;
        }
        h.raw("<table><tr><th>name</th><th>id</th><th>coins</th></tr>");
        for (name, id, coins) in rows {
            w!(h; "<tr><td>", name, "</td><td>", id, "</td><td>", coins, "</td></tr>");
        }
        h.raw("</table>");
    }

    // v3.2 Task 4: the operator's world desk (v3.2.1: legacy world claim
    // settlements show as history; no claim waits for the world).
    h.raw("<h2>World desk</h2>");
    let mut any = false;
    for room in &rooms {
        let names = s.persona_names(room)?;
        let name_of =
            |p: &room_core::id::PersonaId| names.get(p).cloned().unwrap_or_else(|| p.to_string());
        let lines: Vec<String> = room_engine::world::events(s, room)?
            .iter()
            .filter_map(|e| room_engine::world::line(e, None, &name_of))
            .collect();
        if lines.is_empty() {
            continue;
        }
        any = true;
        w!(h; "<h3><a href=\"/rooms/", room, "\">", room, "</a></h3><ul>");
        for l in &lines {
            w!(h; "<li>", l, "</li>");
        }
        h.raw("</ul>");
    }
    if !any {
        h.raw("<p><em>none</em></p>");
    }
    Ok(layout("World", None, h))
}

// ------------------------------------------------------------ v4 Task 7

// v4 Task 7 (design §11)
/// What the origin's treasury paid founded room `room` at its founding:
/// the credit halves in its log from `{"room": origin}` named for the
/// founding.
fn endowment(s: &Store, room: &RoomId, f: &room_core::kinds::FoundingRef) -> Result<u64, WebError> {
    use room_core::kinds::{Account, EventKind};
    let memo = format!("endowment of founding {}", f.founding_id);
    Ok(s.society_events(&["wealth.paid"], Some(room))?
        .iter()
        .filter_map(|e| match &e.body {
            EventKind::WealthPaid(p)
                if p.memo == memo && p.from == Account::Room(f.from_room.clone()) =>
            {
                Some(u64::from(p.amount))
            }
            _ => None,
        })
        .sum())
}

// v4 Task 7
/// One tie as `/world` and the board pages show it.
struct Tie {
    tie_id: String,
    rooms: Vec<String>,
    /// Each room's day when its half of `ties.opened` was written.
    since: Vec<(String, u32)>,
    /// The reason it closed, if it did.
    closed: Option<String>,
    /// `(room, day, persona id as the room's log names it, name, text,
    /// post id)` of every post on its board, in log order.
    posts: Vec<(String, u32, String, String, String, String)>,
}

// v4 Task 7
/// Every tie (of `room` only, if given), in the order they opened.
fn ties_of(s: &Store, room: Option<&RoomId>) -> Result<Vec<Tie>, WebError> {
    use room_core::kinds::EventKind;
    let log = |e: &room_core::event::Event| {
        e.session_id
            .as_ref()
            .map_or_else(String::new, ToString::to_string)
    };
    let mut ties: Vec<Tie> = vec![];
    for e in s.society_events(&["ties.opened"], None)? {
        let EventKind::TiesOpened(t) = &e.body else {
            continue;
        };
        if room.is_some_and(|r| !t.rooms.contains(r)) {
            continue;
        }
        let since = (log(&e), e.day.unwrap_or_default());
        match ties.iter_mut().find(|x| x.tie_id == t.tie_id) {
            Some(x) => x.since.push(since),
            None => ties.push(Tie {
                tie_id: t.tie_id.clone(),
                rooms: t.rooms.iter().map(ToString::to_string).collect(),
                since: vec![since],
                closed: None,
                posts: vec![],
            }),
        }
    }
    for e in s.society_events(&["ties.closed"], None)? {
        if let EventKind::TiesClosed(c) = &e.body
            && let Some(t) = ties.iter_mut().find(|x| x.tie_id == c.tie_id)
        {
            t.closed.get_or_insert_with(|| c.reason.clone());
        }
    }
    let mut names: BTreeMap<String, BTreeMap<PersonaId, String>> = BTreeMap::new();
    for e in s.society_events(&["board.posted"], None)? {
        let EventKind::BoardPosted(p) = &e.body else {
            continue;
        };
        let Some(t) = ties.iter_mut().find(|x| x.tie_id == p.tie_id) else {
            continue;
        };
        let from = log(&e);
        if !names.contains_key(&from) {
            names.insert(from.clone(), s.persona_names(&RoomId::new(from.as_str()))?);
        }
        let writer = PersonaId::new(e.actor.id.as_str());
        let name = names
            .get(&from)
            .and_then(|m| m.get(&writer))
            .cloned()
            .unwrap_or_else(|| writer.to_string());
        t.posts.push((
            from,
            e.day.unwrap_or_default(),
            writer.to_string(),
            name,
            p.text.clone(),
            p.post_id.clone(),
        ));
    }
    Ok(ties)
}

// v4 Task 7 (design §11)
/// `/rooms/{room}/boards`: every board the room has shared with a tied
/// room, open or closed, with both rooms' posts. Read-only, like every
/// page; a room that ended (merged) keeps its boards here.
pub fn boards(s: &Store, p: &Params) -> Result<Html, WebError> {
    let room = room_of(s, p)?;
    let mut h = Html::new();
    let ties = ties_of(s, Some(&room))?;
    if ties.is_empty() {
        h.raw("<p><em>This room has not been tied to another room.</em></p>");
    }
    for t in &ties {
        let other = t
            .rooms
            .iter()
            .find(|r| **r != room.as_str())
            .cloned()
            .unwrap_or_default();
        let state = t
            .closed
            .as_ref()
            .map_or_else(|| "open".to_owned(), |c| format!("closed ({c})"));
        w!(h; "<h2>Board with ", other, " (", t.tie_id, ")</h2><p class=\"meta\">", state,
           "</p>");
        if t.posts.is_empty() {
            h.raw("<p><em>no posts</em></p>");
            continue;
        }
        h.raw("<table><tr><th>post</th><th>room</th><th>day</th><th>who</th><th>text</th></tr>");
        for (from, day, id, name, text, post) in &t.posts {
            w!(h; "<tr><td>", post, "</td><td>", from, "</td><td>", day, "</td><td>", name,
               " (", id, ")</td><td>", text, "</td></tr>");
        }
        h.raw("</table>");
    }
    Ok(layout(&format!("Boards: {room}"), Some(&room), h))
}
