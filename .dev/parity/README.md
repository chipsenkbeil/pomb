# Screenshot harness

Replays manifest states on two running Pomb builds and counts the pixels that
differ between their screenshots. `dev regress` runs it on a ci browser runner,
and `regress.mjs` is its core. The other scripts here check one page or flow on
a candidate server: `overflow.mjs`, `finder.mjs`, `cardmenu.mjs` and
`chartexport.mjs`. Every script has a `dev shots` wrapper.

## Requirements

- Node 22 or newer and Playwright 1.63 (not a repo dependency). Point
  `PW_NODE_MODULES` at a `node_modules` directory that contains `playwright`
  with its Chromium (installed with `PLAYWRIGHT_BROWSERS_PATH=0`).
- libfaketime (`brew install libfaketime`, or the `faketime` package on Linux),
  `jq`, `curl`, `rg`, ImageMagick (`magick`).
  `dev shots startserver` preloads `/opt/homebrew/lib/faketime/libfaketime.1.dylib`
  through `DYLD_INSERT_LIBRARIES` on macOS and
  `/usr/lib/faketime/libfaketime.so.1` through `LD_PRELOAD` on Linux; set
  `FAKETIME_LIB` to the library path on any other install.
- Network on the first run, to fill the CDN cache (`cdn-cache/` next to the
  state file) with htmx and SortableJS. Later runs on that workdir work offline.

## Run

`dev shots startserver` always passes `--database-path` (a fresh redb in the
workdir) and `--auth none`, so the first request creates the owner, named
`owner`. It seeds the Golden Master board
(`dev tools seedgoldenmaster`, `.dev/golden-master-board.json`) and the
Visual Test board (`dev shots seedvisualtest`), the Epic Test board
(`dev shots seedepic`), the Panel Test board (`dev shots seedpanel`) and
the Question Test board (`dev shots seedquestion`), and writes `state.json`. The
server clock is frozen with libfaketime: the Golden Master board is seeded on
2026-09-30 15:22 and served from 2026-10-16 18:00 (America/Chicago). The
browser clock is pinned to the same instant.

`dev regress [REV]` runs this on a ci browser runner against REV (default
`main` on the remote of record). The two sides run apart: the `regress-baseline` ci job
screenshots every entry on the baseline build and keeps the shots, which ci reuses for a later
run on the same tree, and the `regress` job screenshots the candidate and compares with them.
To run it by hand, start a server from each binary (two ports, two workdirs), then:

```bash
export PW_NODE_MODULES=/path/to/node_modules
dev shots startserver target/release/pomb 3421 /tmp/shots-3421
dev shots startserver /path/to/baseline/pomb 3420 /tmp/shots-3420
dev shots regress --baseline /tmp/shots-3420/state.json --out /tmp/baseline
dev shots regress --candidate /tmp/shots-3421/state.json \
  --baseline-dir /tmp/baseline --out /tmp/regress [--only id,id] [--expect id,id] [--max-diff N]
kill $(jq -r .pid /tmp/shots-3421/state.json) $(jq -r .pid /tmp/shots-3420/state.json)
```

The first call writes `shots/<id>.png` and `baseline.json` (the Chromium version, the entry ids
and any entry that failed to replay) and exits 1 when an entry failed. The second call refuses
shots made for another entry list or by another Chromium before it replays an entry.

Each entry is screenshotted on both, the pixels that differ by more than
`--fuzz` (default 1%, about 2 levels per channel, because software
rasterisation jitters by a level on anti-aliased corners between page loads)
are counted, and `diff/<id>.png` marks them in red. Exit status is 1 when any
entry exceeds `--max-diff` (default 0). Prove the two builds differ (binary
hash plus a string unique to the change) before trusting a zero. `--only id,id`
selects entries by id (an id also selects entries named `<id>-...`, and an id
that selects nothing exits 2). `--expect id,id` lists the entries a change is
meant to alter, by exact id with no prefix match, and only on the second call. A
listed entry passes when it differs or changes size and fails the run when it
comes back the same, skipped or in error, and an id that names no entry or that
`--only` leaves out exits 2 before a browser starts. `report.json` marks each
listed entry `expected` and counts them in its summary, and the output ends with
an `expected:` line that names each with its status.

The same server can be replayed repeatedly: entries that change server data
declare a `teardown`, and timer entries reset the timer and today's time
entries around themselves.

This harness is a change detector, not a scope check. Any entry that
renders a changed element is flagged, including entries the change was not
about (a new Done "Today" header shows up in every board entry). Read the diff
images to decide whether each change is intended.

The server lists boards in random-id order, so entries that show the board
list sort it first. Anything else that depends on server ordering has to be
made repeatable the same way, or two same-build servers will differ.

`dev regress` also runs `dev shots overflow`, which loads the board (with and
without a task modal open), settings and the report pages of the
candidate at 390 px wide and fails when `documentElement.scrollWidth`
exceeds the viewport, naming the elements that stick out.

`dev shots finder --candidate STATE.json` checks the finder on a candidate server, with `PW_NODE_MODULES` set as above.

`dev shots cardmenu --candidate STATE.json` runs every action and case of the card right-click menu on a candidate server, with `PW_NODE_MODULES` set as above.

`dev shots chartexport --candidate STATE.json` exports the Throughput report of the gm board as a PDF on a candidate server, with `PW_NODE_MODULES` set as above. It takes the file from the download event and asserts the name, the `%PDF-1.4` header, the title and one `/DCTDecode` image with its JPEG markers.

It decodes that JPEG in a page, holds its size to the PDF `/Width` and `/Height` and twice the chart viewBox, and bounds its share of dark pixels around a measured share. Three control exports, each on its own fresh page, must fall outside the bounds: the chart svg emptied, `drawImage` a no-op and `drawImage` at the image natural size.

## Determinism

Fixed viewport per entry, device scale factor 1, reduced motion, transitions
and animations off, a fresh browser context per entry, htmx and SortableJS
served from a local cache of the CDN, fonts awaited, network idle plus two
animation frames plus a fixed delay. Entries with `"clock": "controlled"`
install a paused browser clock and move the server clock (`ft-<port>.txt`,
re-read by libfaketime about once a second) in step with it through the
`advance` step. The step first waits up to 5 seconds for in-flight requests,
and prints a warning naming the pending URLs when it gives up with any still
pending.

## Manifest

`manifest.json` holds an `include` list of `entries/*.json`.
`regress.mjs` reads these fields of each entry: `id`, `viewport`, `clock`,
`skip`, `settleMs`, `setup` and `teardown`. An entry looks like this:

```json
{"id": "board-03-menu-panel",
 "viewport": {"width": 1440, "height": 612}, "clock": "controlled",
 "setup": [{"goto": "/b/{gm}"}, {"click": "#board-menu-btn"}],
 "teardown": []}
```

`{gm}`, `{vt}`, `{ep}`, `{pn}` and `{qn}` are the Golden Master, Visual Test,
Epic Test, Panel Test and Question Test board ids.

Setup and teardown steps (one key each): `goto`, `click` (with `nth`,
`button`), `dblclick`, `hover`, `contextmenu`, `clickAt` ([x,y], `button`),
`dragTo` ([x,y], `to`, `steps`), `fill`, `select`, `press`, `mouse`,
`waitFor`, `wait`, `eval`, `localStorage`, `reload`, `resize`, `api`
([method, path, body], `{task:vt:Name prefix}` in the path or body
becomes a task id),
`apiColumn` ([board, column name, patch]), `apiTask` ([board, name prefix,
method, suffix, body]), `advance` and `jump` (seconds, controlled clock only).
