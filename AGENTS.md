# OpenEFB repository guidelines

## Upstream integrations

Do not forward requests to an upstream service unless the user explicitly
requests forwarding. Reimplement integrations directly against their intended
service APIs from the relevant OpenEFB crate.

## Porting progress chart

`docs/porting/implementation-roadmap.md` is the progress source of truth.
After any checklist change — marking an item done, adding work, or splitting an
item — regenerate the chart and its data:

```powershell
python docs/porting/generate-progress.py
```

That rewrites `docs/porting/progress-history.json` (one point per commit, plus
a working-tree point when the roadmap has uncommitted changes) and
`docs/porting/progress-chart.html`. Commit both alongside the roadmap change so
the chart stays in sync with the history.
