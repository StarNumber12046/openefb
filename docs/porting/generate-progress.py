#!/usr/bin/env python3
"""Backfill progress history from git and render the porting progress chart.

The roadmap checklist in ``implementation-roadmap.md`` is the progress
source of truth. For every commit that contains the roadmap this script
counts completed and open checklist items, then writes:

* ``progress-history.json`` - one data point per commit (machine readable)
* ``progress-chart.html``   - self-contained chart with the data embedded

Run from anywhere:

    python docs/porting/generate-progress.py

If the working tree roadmap differs from HEAD, a final "working tree" point
is added using the current local time so uncommitted progress is visible.
"""

from __future__ import annotations

import json
import re
import subprocess
from datetime import datetime, timezone
from pathlib import Path

SCRIPT_DIR = Path(__file__).resolve().parent
ROOT = SCRIPT_DIR.parents[1]
ROADMAP = "docs/porting/implementation-roadmap.md"
HISTORY_JSON = SCRIPT_DIR / "progress-history.json"
CHART_HTML = SCRIPT_DIR / "progress-chart.html"

CHECKBOX = re.compile(r"^\s*-\s*\[([ xX])\]\s+(.*)$")
PHASE = re.compile(r"^##\s+(Phase\s+\d+\s+[^\n]+?)\s*$")


def git(*args: str) -> str:
    return subprocess.run(
        ["git", *args], cwd=ROOT, check=True, capture_output=True, text=True, encoding="utf-8"
    ).stdout


def parse_roadmap(text: str) -> dict:
    """Count checklist items overall and per phase in one roadmap revision."""
    phases: dict[str, dict[str, int]] = {}
    current = "Unassigned"
    done = total = 0
    for line in text.splitlines():
        heading = PHASE.match(line)
        if heading:
            current = heading.group(1).strip()
            phases.setdefault(current, {"done": 0, "total": 0})
            continue
        item = CHECKBOX.match(line)
        if not item:
            continue
        total += 1
        if item.group(1).lower() == "x":
            done += 1
        phases.setdefault(current, {"done": 0, "total": 0})
        phases[current]["total"] += 1
        if item.group(1).lower() == "x":
            phases[current]["done"] += 1
    return {
        "done": done,
        "total": total,
        "percent": round(100.0 * done / total, 1) if total else 0.0,
        "phases": phases,
    }


def commits() -> list[dict]:
    """Return (hash, author date, subject) for every commit, oldest first."""
    records: list[dict] = []
    for line in git("log", "--reverse", "--format=%H%x1f%aI%x1f%s").splitlines():
        sha, date, subject = line.split("\x1f", 2)
        records.append({"sha": sha, "date": date, "subject": subject})
    return records


def roadmap_at(sha: str) -> str | None:
    result = subprocess.run(
        ["git", "show", f"{sha}:{ROADMAP}"],
        cwd=ROOT, capture_output=True, text=True, encoding="utf-8",
    )
    return result.stdout if result.returncode == 0 else None


def build_points() -> list[dict]:
    points: list[dict] = []
    previous_text: str | None = None
    for record in commits():
        text = roadmap_at(record["sha"])
        if text is None:
            continue  # commit predates the roadmap
        counts = parse_roadmap(text)
        previous_counts = points[-1] if points else None
        points.append({
            "commit": record["sha"],
            "short": record["sha"][:7],
            "date": record["date"],
            "subject": record["subject"],
            **counts,
            "changed": text != previous_text,
            "delta_done": counts["done"] - previous_counts["done"] if previous_counts else counts["done"],
            "delta_total": counts["total"] - previous_counts["total"] if previous_counts else counts["total"],
        })
        previous_text = text

    # Uncommitted progress is real progress; show it as an explicit final point.
    disk = (ROOT / ROADMAP).read_text(encoding="utf-8")
    head = roadmap_at("HEAD") or ""
    if disk != head and points:
        counts = parse_roadmap(disk)
        now = datetime.now(timezone.utc).astimezone().isoformat(timespec="seconds")
        previous_counts = points[-1]
        points.append({
            "commit": "working-tree",
            "short": "working tree",
            "date": now,
            "subject": "Uncommitted roadmap changes",
            **counts,
            "changed": True,
            "delta_done": counts["done"] - previous_counts["done"],
            "delta_total": counts["total"] - previous_counts["total"],
        })
    return points


CHART_TEMPLATE = r"""<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>OpenEFB porting progress</title>
<style>
  :root {
    --bg: #f6f7f4;
    --surface: #ffffff;
    --ink: #15232b;
    --muted: #5c6b72;
    --line: #d8dfdc;
    --grid: #e7ece9;
    --accent: #0f766e;
    --accent-soft: #d5ece7;
    --secondary: #8a6d3b;
    --done: #0f766e;
    --open: #c9d3cf;
    --focus: #0b5ed7;
    color-scheme: light;
  }
  @media (prefers-color-scheme: dark) {
    :root {
      --bg: #10191c;
      --surface: #172327;
      --ink: #e8f0ee;
      --muted: #a2b3b0;
      --line: #2c3b3e;
      --grid: #233034;
      --accent: #5fd4c2;
      --accent-soft: #1e403e;
      --secondary: #d8b979;
      --done: #5fd4c2;
      --open: #364749;
      --focus: #8ab4ff;
      color-scheme: dark;
    }
  }
  * { box-sizing: border-box; }
  body {
    margin: 0;
    background: var(--bg);
    color: var(--ink);
    font: 15px/1.5 ui-sans-serif, system-ui, -apple-system, "Segoe UI", sans-serif;
    font-variant-numeric: tabular-nums;
  }
  .wrap { max-width: 1080px; margin: 0 auto; padding: 40px 24px 64px; }
  header { border-bottom: 1px solid var(--line); padding-bottom: 20px; margin-bottom: 24px; }
  .eyebrow {
    font: 600 11px/1.4 ui-monospace, SFMono-Regular, Consolas, monospace;
    letter-spacing: .14em; text-transform: uppercase; color: var(--accent);
  }
  h1 { font-size: clamp(26px, 4vw, 38px); line-height: 1.1; margin: 8px 0 6px; letter-spacing: -.02em; }
  .lede { color: var(--muted); max-width: 66ch; margin: 0; }
  .stats { display: grid; grid-template-columns: repeat(4, minmax(0, 1fr)); gap: 1px; background: var(--line); border: 1px solid var(--line); border-radius: 10px; overflow: hidden; margin: 24px 0; }
  .stat { background: var(--surface); padding: 16px 18px; }
  .stat dt { color: var(--muted); font-size: 12px; margin: 0 0 4px; }
  .stat dd { margin: 0; font-size: 26px; font-weight: 650; line-height: 1.1; letter-spacing: -.02em; }
  .stat dd small { font-size: 13px; font-weight: 500; color: var(--muted); letter-spacing: 0; }
  section { background: var(--surface); border: 1px solid var(--line); border-radius: 10px; padding: 20px; margin: 20px 0; }
  h2 { font-size: 15px; margin: 0 0 3px; letter-spacing: -.01em; }
  .hint { color: var(--muted); font-size: 12px; margin: 0 0 16px; }
  .plot-scroll { overflow-x: auto; }
  svg { display: block; width: 100%; min-width: 620px; height: auto; touch-action: pan-x; }
  .axis { stroke: var(--line); stroke-width: 1; }
  .gridline { stroke: var(--grid); stroke-width: 1; }
  .tick { fill: var(--muted); font: 11px ui-monospace, SFMono-Regular, Consolas, monospace; }
  .series { fill: none; stroke: var(--accent); stroke-width: 2.5; stroke-linejoin: round; }
  .band { fill: var(--accent); opacity: .09; }
  .total-line { fill: none; stroke: var(--secondary); stroke-width: 1.5; stroke-dasharray: 4 4; opacity: .75; }
  .dot { fill: var(--surface); stroke: var(--accent); stroke-width: 2; cursor: pointer; }
  .dot.milestone { fill: var(--accent); r: 4.5; }
  .dot:focus-visible { outline: 3px solid var(--focus); outline-offset: 2px; }
  .key { display: flex; flex-wrap: wrap; gap: 18px; margin-top: 14px; font-size: 12px; color: var(--muted); }
  .key span { display: inline-flex; align-items: center; gap: 7px; }
  .swatch { width: 20px; height: 0; border-top: 2px solid var(--accent); }
  .swatch.dashed { border-top: 2px dashed var(--secondary); }
  .swatch.point { width: 9px; height: 9px; border-radius: 50%; border: 2px solid var(--accent); }
  .phases { display: grid; grid-template-columns: repeat(auto-fit, minmax(220px, 1fr)); gap: 12px; }
  .phase { border: 1px solid var(--line); border-radius: 8px; padding: 12px 14px; background: var(--bg); }
  .phase h3 { font-size: 12px; margin: 0 0 9px; font-weight: 600; }
  .bar { height: 6px; border-radius: 4px; background: var(--open); overflow: hidden; }
  .bar i { display: block; height: 100%; background: var(--done); }
  .phase p { margin: 7px 0 0; font-size: 12px; color: var(--muted); }
  .table-scroll { overflow-x: auto; }
  table { width: 100%; border-collapse: collapse; font-size: 13px; min-width: 640px; }
  th, td { text-align: left; padding: 8px 10px; border-bottom: 1px solid var(--line); }
  th { font-size: 11px; text-transform: uppercase; letter-spacing: .08em; color: var(--muted); font-weight: 600; }
  td.num { text-align: right; white-space: nowrap; }
  tr:hover td { background: var(--bg); }
  code { font: 12px ui-monospace, SFMono-Regular, Consolas, monospace; color: var(--muted); }
  .up { color: var(--accent); }
  footer { color: var(--muted); font-size: 12px; margin-top: 22px; border-top: 1px solid var(--line); padding-top: 14px; }
  @media (max-width: 720px) {
    .stats { grid-template-columns: repeat(2, minmax(0, 1fr)); }
    .wrap { padding: 28px 16px 48px; }
  }
  @media (prefers-reduced-motion: reduce) { * { transition: none !important; } }
</style>
</head>
<body>
<div class="wrap">
  <header>
    <div class="eyebrow">OpenEFB &middot; porting tracker</div>
    <h1>Progress over time</h1>
    <p class="lede">Checklist completion of <code>docs/porting/implementation-roadmap.md</code>, measured at every commit in the repository history. The denominator grows when new work is discovered, so the percentage can dip even as completed items rise.</p>
  </header>

  <dl class="stats" id="stats"></dl>

  <section aria-labelledby="chart-title">
    <h2 id="chart-title">Roadmap completion by commit</h2>
    <p class="hint">Solid: share of checklist items complete (left axis). Dashed: total items discovered (right axis). Larger dots mark commits that changed the roadmap.</p>
    <div class="plot-scroll">
      <svg id="plot" role="img" aria-labelledby="chart-title chart-desc" viewBox="0 0 980 400">
        <desc id="chart-desc"></desc>
      </svg>
    </div>
    <div class="key" aria-hidden="true">
      <span><i class="swatch"></i> complete (%)</span>
      <span><i class="swatch dashed"></i> items discovered (right axis)</span>
      <span><i class="swatch point"></i> roadmap changed</span>
    </div>
  </section>

  <section aria-labelledby="phases-title">
    <h2 id="phases-title">Current phase status</h2>
    <p class="hint">Measured at the latest point in the history, including uncommitted changes when present.</p>
    <div class="phases" id="phases"></div>
  </section>

  <section aria-labelledby="table-title">
    <h2 id="table-title">Commit-by-commit backfill</h2>
    <p class="hint">Exact values behind the chart, oldest first.</p>
    <div class="table-scroll">
      <table>
        <thead><tr><th>Date</th><th>Commit</th><th>Subject</th><th class="num">Done / total</th><th class="num">Complete</th><th class="num">Change</th></tr></thead>
        <tbody id="rows"></tbody>
      </table>
    </div>
  </section>

  <footer id="footer"></footer>
</div>

<script id="progress-data" type="application/json">__PROGRESS_DATA__</script>
<script>
(function () {
  "use strict";
  const data = JSON.parse(document.getElementById("progress-data").textContent);
  const points = data.points;
  const last = points[points.length - 1];
  const first = points[0];
  const $ = (id) => document.getElementById(id);
  const esc = (s) => String(s).replace(/[&<>]/g, (c) => ({"&": "&amp;", "<": "&lt;", ">": "&gt;"}[c]));
  const day = (iso) => new Date(iso).toLocaleDateString(undefined, { month: "short", day: "numeric", year: "numeric" });
  const shortDay = (iso) => new Date(iso).toLocaleDateString(undefined, { month: "short", day: "numeric" });
  const days = (a, b) => Math.max(0, (new Date(b) - new Date(a)) / 86400000);

  $("stats").innerHTML = [
    ["Complete", last.percent.toFixed(1) + "%", ""],
    ["Checklist items", last.done + " / " + last.total, "done"],
    ["Commits tracked", points.filter(p => p.commit !== "working-tree").length, ""],
    ["Elapsed", days(first.date, last.date).toFixed(1), "days"],
  ].map(([k, v, suffix]) => `<div class="stat"><dt>${esc(k)}</dt><dd>${esc(v)}${suffix ? ` <small>${esc(suffix)}</small>` : ""}</dd></div>`).join("");

  const W = 980, H = 400, m = { top: 22, right: 52, bottom: 46, left: 46 };
  const x0 = m.left, x1 = W - m.right, y0 = m.top, y1 = H - m.bottom;
  const times = points.map(p => new Date(p.date).getTime());
  const t0 = Math.min(...times), t1 = Math.max(...times);
  const span = t1 - t0 || 1;
  const X = (t) => x0 + (t - t0) / span * (x1 - x0);
  const maxTotal = Math.max(...points.map(p => p.total), 1);
  const Y = (pct) => y1 - (pct / 100) * (y1 - y0);
  const YT = (n) => y1 - (n / (maxTotal + 2)) * (y1 - y0);
  const ns = "http://www.w3.org/2000/svg";
  const svg = $("plot");
  const el = (name, attrs, text) => {
    const node = document.createElementNS(ns, name);
    for (const [k, v] of Object.entries(attrs)) node.setAttribute(k, v);
    if (text != null) node.textContent = text;
    svg.appendChild(node);
    return node;
  };

  for (let pct = 0; pct <= 100; pct += 25) {
    el("line", { x1: x0, x2: x1, y1: Y(pct), y2: Y(pct), class: "gridline" });
    el("text", { x: x0 - 9, y: Y(pct) + 4, class: "tick", "text-anchor": "end" }, pct + "%");
  }
  el("line", { x1: x0, x2: x1, y1: y1, y2: y1, class: "axis" });
  for (let i = 0; i < maxTotal + 1; i += Math.max(1, Math.ceil(maxTotal / 4))) {
    el("text", { x: x1 + 9, y: YT(i) + 4, class: "tick" }, String(i));
  }
  const ticks = points.length <= 8 ? points : points.filter((_, i) => i % Math.ceil(points.length / 6) === 0 || i === points.length - 1);
  ticks.forEach((p) => {
    const tx = X(new Date(p.date).getTime());
    el("line", { x1: tx, x2: tx, y1: y1, y2: y1 + 5, class: "axis" });
    el("text", { x: tx, y: y1 + 19, class: "tick", "text-anchor": "middle" }, shortDay(p.date));
  });

  const coords = points.map(p => [X(new Date(p.date).getTime()), Y(p.percent)]);
  const band = `${coords.map((c, i) => `${i ? "L" : "M"}${c[0].toFixed(1)},${c[1].toFixed(1)}`).join(" ")} L${coords[coords.length - 1][0].toFixed(1)},${y1} L${coords[0][0].toFixed(1)},${y1} Z`;
  el("path", { d: band, class: "band" });
  const line = coords.map((c, i) => `${i ? "L" : "M"}${c[0].toFixed(1)},${c[1].toFixed(1)}`).join(" ");
  el("path", { d: line, class: "series" });
  el("path", { d: points.map((p, i) => `${i ? "L" : "M"}${X(new Date(p.date).getTime()).toFixed(1)},${YT(p.total).toFixed(1)}`).join(" "), class: "total-line" });

  $("chart-desc").textContent = `Progress rose from ${first.percent}% to ${last.percent}% across ${points.length} recorded points.`;

  points.forEach((p, i) => {
    const dot = el("circle", {
      cx: coords[i][0].toFixed(1), cy: coords[i][1].toFixed(1), r: p.changed ? 4.5 : 3,
      class: "dot" + (p.changed ? " milestone" : ""), tabindex: "0", role: "img",
      "aria-label": `${day(p.date)}: ${p.percent}% complete, ${p.done} of ${p.total} items, ${p.subject}`,
    });
    const tip = () => {
      svg.querySelectorAll(".tip").forEach(n => n.remove());
      const tx = Math.min(Math.max(coords[i][0], 96), W - 96);
      const ty = Math.max(coords[i][1] - 12, 62);
      const g = el("g", { class: "tip", transform: `translate(${tx - 96},${ty - 54})`, "pointer-events": "none" });
      el("rect", { x: 0, y: 0, width: 192, height: 54, rx: 5, fill: "var(--surface)", stroke: "var(--line)" });
      el("text", { x: 9, y: 16, fill: "var(--ink)", "font-size": 11, "font-weight": 600 }, `${day(p.date)}  ${p.percent}%`);
      el("text", { x: 9, y: 32, fill: "var(--muted)", "font-size": 10 }, `${p.done}/${p.total} items  ${p.short}`);
      el("text", { x: 9, y: 46, fill: "var(--muted)", "font-size": 10 }, p.subject.length > 28 ? p.subject.slice(0, 27) + "…" : p.subject);
    };
    dot.addEventListener("mouseenter", tip);
    dot.addEventListener("focus", tip);
    dot.addEventListener("mouseleave", () => svg.querySelectorAll(".tip").forEach(n => n.remove()));
    dot.addEventListener("blur", () => svg.querySelectorAll(".tip").forEach(n => n.remove()));
  });

  const phaseEntries = Object.entries(last.phases);
  $("phases").innerHTML = phaseEntries.map(([name, c]) => {
    const pct = c.total ? Math.round(100 * c.done / c.total) : 0;
    return `<div class="phase"><h3>${esc(name)}</h3><div class="bar"><i style="width:${pct}%"></i></div><p>${c.done} of ${c.total} items &middot; ${pct}%</p></div>`;
  }).join("");

  $("rows").innerHTML = points.slice().reverse().map(p => {
    const delta = p.delta_done > 0 ? `+${p.delta_done} item${p.delta_done > 1 ? "s" : ""}` : (p.delta_done < 0 ? String(p.delta_done) : "—");
    return `<tr><td>${esc(day(p.date))}</td><td><code>${esc(p.short)}</code></td><td>${esc(p.subject)}</td><td class="num">${p.done} / ${p.total}</td><td class="num">${p.percent.toFixed(1)}%</td><td class="num ${p.delta_done > 0 ? "up" : ""}">${delta}</td></tr>`;
  }).join("");

  $("footer").textContent = `Generated ${new Date(data.generated_at).toLocaleString()} from ${data.roadmap} via generate-progress.py. Source: local git history.`;
})();
</script>
</body>
</html>
"""


def main() -> None:
    points = build_points()
    payload = {
        "roadmap": ROADMAP,
        "metric": "completed checklist items / total checklist items in implementation-roadmap.md at each commit",
        "generated_at": datetime.now(timezone.utc).astimezone().isoformat(timespec="seconds"),
        "points": points,
    }
    HISTORY_JSON.write_text(json.dumps(payload, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    html = CHART_TEMPLATE.replace("__PROGRESS_DATA__", json.dumps(payload, ensure_ascii=False, separators=(",", ":")))
    CHART_HTML.write_text(html, encoding="utf-8")
    print(f"Wrote {len(points)} points to {HISTORY_JSON.relative_to(ROOT)}")
    print(f"Wrote chart to {CHART_HTML.relative_to(ROOT)}")
    latest = points[-1]
    print(f"Latest: {latest['short']} {latest['done']}/{latest['total']} = {latest['percent']}%")


if __name__ == "__main__":
    main()
