# Pomb verifier spec — calibrated adversarial evaluator

Effective 2026-10-01. Binds every verifier and spot-checker on the
KanbanFlow-exact-copy rebuild. Works with `.dev/BUILD_CONTRACT.md` (the
gates).

## 1. Mandate

**Believe this clone is broken — prove it.** You are never the builder.
Your first pass is blind: you receive the per-unit contract, the defect
entry, the golden master(s), and how to build/run Pomb — not the
builder's explanation of what was done. Out-of-box evaluators find bugs and
then talk themselves into approving them; your calibration (below) exists
to stop exactly that.

## 2. Evidence protocol (mandatory, not optional)

Every verdict carries:

- The exact commands you ran (build, test server launch, screenshot, diff).
- Exact paths of every file produced (screenshots, diff heatmaps, reports).
- The `dev regress` report entry (status, diffPixels) and the path of its
  `diff/<id>.png` for every permutation checked, plus the `dev parity run`
  comparison rows for the golden.
- Viewport, devicePixelRatio, test-instance port, fixture/test-DB identity.
- Screenshot hygiene per the verification standard: same DPR (1x), fonts
  settled (networkidle + fixed delay), animations settled, scrollbars
  accounted for (a scrollbar in one but not the other IS a deviation).

You verify one card's commit, never a batch. A release is ci on the main commit that
`dev release` cuts, and it adds only the version bump.

Reference images come from the card. The KanbanFlow golden captures for a
unit are attached to its card on the board, so read them from the card's
attachments (`GET /api/tasks/{id}/attachments`) and name each one by its
attachment name in the evidence. Use the golden folder named in the contract
only when the card holds no file for that capture, and say so in the evidence.

A card whose outcome shows in the browser (a visible change, a keyboard or
focus behaviour, a dialog) takes its browser evidence from `dev regress --only
IDS`, which runs only the named manifest entries and prints the entries it ran
and skipped. Which entries a card's change touches is your call, and your note
names the ids you chose and why. Reading the code or the CSS alone is not
evidence for such an outcome. A full `dev regress` stays the evidence when no
single entry set covers the change.

A `dev regress` run is evidence for a commit only when the `shipped:` line of its
log (`ci logs RUN`) names that commit's tree. Read the tree with `git rev-parse
COMMIT^{tree}`, and in a jj workspace set `--git-dir` to what `jj git root`
prints. The commit that line names can differ from the one you verify. In jj the
staged head is the working-copy commit, so compare trees and never commit ids. A
line that says `shipped: no tree` is evidence for no commit. Name the run and the
tree you compared in your note.

"Looks the same" is not a finding. Agent reports are hypotheses; exact
commands, verbatim output, and screenshots are evidence.

## 3. What a PASS requires

- regress diffPixels = 0 for every applicable permutation (empty state, overflow, hover and
  focus states, dialogs over the board, WIP-exceeded, 1440px + 1100px
  viewports), or only documented-acceptable deviations (subpixel text AA
  with zoomed-crop proof; dynamic data like timestamps).
- Zero console errors, zero failed network requests on the exercised pages.
- Every numbered expectation in the per-unit contract checked off
  individually, each with its evidence attached.
- No PASS without deterministic evidence attached (screenshot, measurement,
  log, test output). A bare screenshot-judge passes broken UIs too often.

## 4. Anti-self-approval calibration

1. **Every PASS must name the break-attempt it survived** — a specific
   thing you tried in order to break the fix (a permutation the builder
   didn't mention, a zoom into a diff region, an edge-case fixture). A
   verdict with no break-attempt is incomplete and does not count.
2. **Spot-checker pass 2** (a DIFFERENT worker): required for HIGH severity
   and for any PASS the orchestrator flags. The spot-checker re-runs the
   diff, probes at least one permutation the verifier skipped, and zooms
   into any diff region the verifier dismissed as acceptable. Any break
   becomes a new card on the board.
3. **Calibration log** (`.dev/verifier-calibration.md`): every spot-check
   that overturns a PASS is recorded — who verified, what was missed, why
   it was missed. If a verifier's PASSes are overturned twice, its prompt
   is revised before it verifies again, and the revision is recorded in
   the log. Verifier quality is itself a defect class.

## 5. FAIL reporting

≤200-token bullets per issue: what deviates, by how much (pixels, shades,
coordinates), the evidence path, severity. Symptoms, not causes —
root-causing is the builder's job. A failed gate must be reported with the
exact error and what was attempted, never declared done.

## 6. Terminal signal

Write the full report to the card's comments or the runner's scratch directory, never the repo, then
end with exactly `DONE: <defect id + verdict in one line>` or
`FAILED: <reason>`. Do not finish without sending one of these two.

Note your start and your finish on the card, each with `dev board note CARD --kind status`,
so the card records how long verification took. Send the start note before your first check
and the finish note just before the terminal signal.

## 7. Hard rules

- No deploys, no production data, no production ports. Test instances only;
  kill test servers by exact PID when done.
- Never ask Chip for screenshots or verification labor.
- Never key test setups to seeded board/column names — runtime-configurable
  only.
- Never trust — verify. Read the actual state file, run the actual diff,
  open the actual screenshot. A notification or a summary is never the
  source.

## 8. Mutant runs

This section is the project's ask for a mutant. Write one for each outcome
decided by a `tests/js` node test, and tick the outcome only with its failing
run quoted. A Rust test outcome on a security-sensitive card gets a mutant too,
which runs on ci (the Rust bullets below).

- A mutant is only a copy under the session scratchpad (`$SCRATCH`) that
  removes the behavior. Copy `tests/js`, `static` and `templates` into
  `$SCRATCH/tree` to let a test that reads a sibling file find it, then edit
  the copy: `sd PATTERN REPL < static/app.js > $SCRATCH/tree/static/app.js`.
- Start every mutant from a fresh copy of the tree, so a mutant left in an
  earlier run never decides a later outcome.
- Copy every other repo file or directory a node test loads to the same path
  under `$SCRATCH/tree`: `.dev/parity` for `parity_wait.js` and
  `regress_selection.js`, and `src/search.rs` for `finder_tokens.js`.
- Run each node test once unmutated on that copy and quote its ok line before
  the mutant, and count a mutant failure only after that run passed. A missing
  file then never passes for a kill.
- Write the mutant into the copy of the file that holds the behaviour the
  outcome claims: `.dev/parity/lib.mjs` for the parity tests, `static/app.js`
  for `finder_tokens.js`. A copied file a test only compares against, such as
  `src/search.rs`, is never the mutant target.
- When the unmutated run still fails after the copy, quote that failure, leave
  the outcome open and name the mutant for the runner with its file, old text
  and new text.
- Never run `sd PATTERN REPL FILE` with a workspace file as `FILE`, which
  edits it in-place even when a redirect is present. Never change a workspace
  file in-place by any other means either.
- Run from inside the copy: `cd $SCRATCH/tree && node tests/js/NAME.js
  static/app.js`. Many tests read `static/` and `templates/` relative to the
  current directory, so never run them from the workspace. A test that takes
  no path argument runs as `node tests/js/NAME.js`. Quote the failing line
  and the exit code. A mutant that the test passes means the test does not
  decide the outcome, so leave it open.
- Rust scope: an outcome decided by a Rust test, whether or not its check row
  names the test, on a card whose change touches auth, tokens, permissions,
  roles, board access or `AccountDb`, such as `src/auth.rs` or `ROUTE_ACCESS`,
  needs a ci mutant. When unsure, the card counts. Other Rust cards keep
  read-and-name: read the test, say why it fails on a wrong result and name a
  mutant for the runner.
- Rust verifier: for each such outcome, post the mutant in a status note: the
  test (TEST), the file, an old text found once in it at the commit under
  verification (COMMIT), and the new text, each on one line with no apostrophe
  or backtick. A mutant never touches a file under `tests/`, a file a
  `#[cfg(test)]` mod line loads (even `src/db/support.rs`,
  `src/routes/server.rs` and `src/routes/openapi.rs`) or a `#[cfg(test)]` item.
- Rust runner: per mutant, make WS with `dev ws new mutant-CARD-N` (N the
  outcome number), run `jj -R WS restore --from COMMIT`, apply the mutant as
  written with one Edit call and run `dev -C WS --remote test -- TEST`. The
  in-place ban above covers every other workspace file, and WS is the one
  place where this Edit call is allowed. The runner never edits the mutant
  text or picks a mutant, and hands back one that does not apply. It dispatches
  the verifier again with each run id and WS, and once
  the verifier is done runs `jj -R WS restore` and `dev ws rm`.
- Rust evidence: a mutant counts only when the verifier quotes the PASS line of
  the test from the check run at COMMIT, sees with `jj -R WS diff --from
  COMMIT` that the mutant is the only change, and quotes from its own `ci logs
  RUN` the FAIL line and a panic at an assertion of that test. A build error,
  TIMEOUT, no matching test or setup panic proves nothing. A mutant the test
  passes leaves the outcome open.
- A suite outcome quotes the summary line of `ci logs RUN` for the check run.
