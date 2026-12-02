---
name: verify-discard-undo
description: Formal check (TLA+ model, TLC) that L1 Git never loses work you discard, across Discard, Undo, Redo, later writes, kills, errors, and power cuts. Use before and after any change to the undo store or to how Discard, Undo, or Redo place files - crates/git-core/src/write/{store.rs, discard.rs, files.rs, change.rs, txn.rs, mod.rs} - and when a bug report mentions lost discarded changes or a broken undo history.
---

# Verify that discarded work can always come back

**The promise.** When you discard changes in L1 Git, Undo can always bring them back.

**The harm if it breaks.** Your uncommitted work is gone for good: once Discard replaces a file, the copy in the undo entry is the only place that work lives.

Tests check the orders someone thought to write. This check explores every order of the steps below, with L1 Git killed or stopped by an error between any two of them and, in some configurations, the power going out at any point.

## What is verified, and what is not

`model/DiscardUndo.tla` is a TLA+ model of one discard (undo entry `E`) of two files, `a` and `b`, and of what can follow it:

- **The discard**, `discard.rs land()`. It copies each file into `entries/<E>/files`, writes `applied.json` and `change.json`, saves `log.json` with `E` pending, replaces each file with HEAD's version, and confirms. It can also stop after replacing some or none of the files.
- **Recovery after a kill**, `store.rs settled_log()`, which keeps a pending discard.
- **Undo and Redo**, `mod.rs Coordinator::step` → `change.rs Change::step` → `discard.rs step()` → `files.rs check_files/place_checked/prepare/place`, including a step that stops partway.
- **Your next write**: `store.rs Log::pushed()` drops the redo side, and `forget()` deletes the dropped entry's folder.
- **Kills**: L1 Git is force-quit at any point.
- **Power cuts**, in the `*-power` configurations. The file system model commits metadata (creates, renames, deletes) in order, and a file's data reaches disk only when it is fsynced or written back. A file whose name survives a cut without its data reads empty. That is kinder than POSIX, so any loss found here can also happen there.

The property is `WorkIsNeverLost`: for each file, the worktree still holds your edit, or a readable undo entry (`log.json` lists it, its record is readable, and its copy holds the edit) can bring it back.

**Bounds:** two files, one discard, at most 3 of your Undo, Redo or later-write requests, and at most one power cut. TLC explores every order within these bounds: 819 to 8,808 distinct states per configuration, about 5 s in total.

**Left out:**
- Other writes' own undo entries. Stage, commit, stash and rebase appear only as "a later write" that drops the redo side.
- More than 100 entries (`MAX_ENTRIES`), when `E` falls off the undo side by design.
- Two L1 Git processes. The store's file lock serializes them, and the model treats each request as holding it.
- An editor saving a file in the instant between `unchanged()` and `rename()`. That window is not closable with plain file APIs.
- Damaged files other than by a power cut.
- Untracked files (placed as "absent" rather than HEAD's version).
- Windows file semantics.

A pass covers this model under these bounds, not the whole of L1 Git.

## Findings (open as of the sync commit)

**Finding 1, without any crash: a Redo that stops partway, then any write, deletes the only copy of discarded work.** It was reproduced on the real code (`repro/finding1_test.rs`).

1. You discard `a` and `b`, then click Undo. Both edits are back, and entry `E` is on the Redo side.
2. You click Redo. L1 Git replaces `a` with HEAD's version, then finds `b` changed (your editor saved it), and stops: "b changed since L1 Git read it. Refresh and try again. The files L1 Git already discarded again stay discarded."
3. `log.json` still has `E` on the Redo side, because the step returns before `store.save(step.log())`. The history now offers no Undo for `E`, and Redo is refused because `b` matches neither side.
4. You stage or commit anything. `Log::pushed()` drops the redo side, and `forget()` deletes `entries/<E>`, which holds the only copy of your edit to `a`.

The same happens when L1 Git is killed during the Redo, when a rename fails mid-Redo, or when `commit_step()`'s `let _ = store.save(step.log())` fails. Code: `change.rs Change::step` (Discard arm), `files.rs place_checked` (`(_, Direction::Redo) => stopped(...)`), `txn.rs commit_step`.

Fix the model was checked with (`RedoSavesLogFirst`): before a discard's Redo replaces any file, save the log with `E` back on the Undo side. A stopped or killed Redo then leaves an entry that Undo can use. Config `fix1-crash` shows this alone makes the promise hold while the power stays on.

**Finding 2, power cuts: nothing on the discard path is fsynced, so a power cut can keep the replaced file and lose the copy.** This is shortest path `code-power`:

1. You discard `a` and `b`. L1 Git copies both, writes the record, and saves `E` as pending. None of it is fsynced.
2. L1 Git replaces `a` with HEAD's version.
3. The power goes out. The renames reached disk but the new files' data did not, so the copies, the record and `log.json` read empty, and so does `a`.

Three separate gaps, each shown necessary by its `fixes-but-*` configuration:

- **2a:** `store.rs record_with()` never fsyncs the entry, and `discard.rs land()` never calls `recorded.durable()`. Replay, rebase, conflicts and resolution do call it, but after `pending()` has saved the log. A kill between the two leaves a pending entry whose copies are never synced, and a later Redo relies on them. The model's fix (`EntryFsyncedFirst`) syncs the entry before `pending()` names it.
- **2b:** Undo's restored files (`files.rs prepare()`, `fs::copy` then rename) are not fsynced. A later write's `forget()` deletes the copies, and a power cut can then keep that delete but lose the restored data (`fixes-but-2b`). The fix (`UndoFsyncsRestored`) fsyncs each restored file before its rename.
- **2c:** `store.rs save()` and `write_file()` write `<name>.new` and rename it without fsync. A cut can leave `log.json` empty, and L1 Git then refuses the whole history: "L1 Git cannot read this repository's undo history. Delete <dir> to start a new one." That folder holds the copies (`fixes-but-2c`). The fix (`StoreWritesFsync`) fsyncs the new file before the rename.

With all four fixes the promise holds within the bounds, power cuts included (`all-fixes`). Finding 2 depends on the file system dropping unsynced data. Ext4's `auto_da_alloc` and APFS make some of these paths less likely, but nothing guarantees them.

No product code was changed. These are reports.

## Coverage and sync

Last confirmed that the model describes the code at **commit `9a2f0f8f6a0efc620a88753782a83c0b850f0a8e`** (main, "feat(history): search the whole history and jump to unloaded matches (#217)").

| File (`crates/git-core/src/write/`) | Functions the model stands for |
| --- | --- |
| `discard.rs` | `land`, `step`, `place_step` |
| `store.rs` | `record_with`, `pending`, `save`, `write_file`, `settled_log`, `landed`, `Log::pushed`, `Log::position`, `Recorded::confirm_checked`, `Recorded::durable`, `forget` |
| `files.rs` | `capture`, `copy_private`, `check_files`, `holds`, `place_checked`, `prepare`, `place`, `unchanged` |
| `change.rs` | `Change::step` (Discard arm), `keeps_overwritten_files`, `Restored::finish` |
| `txn.rs` | `commit_step`, `commit_recorded`, `publish` |
| `mod.rs` | `Coordinator::step`, `Coordinator::write` |

`anchors.json` pins the statements and order the model relies on in each of these. Every anchor names the model action it backs.

**Does a change touch the verified code?** Run:

```sh
git diff --stat 9a2f0f8f6a0efc620a88753782a83c0b850f0a8e -- crates/git-core/src/write/{discard,store,files,change,txn,mod}.rs
```

If it lists changes to the functions above, run the check. Move the sync commit (here and in the command) forward only after you have read those changes and confirmed that the model, anchors and configurations still describe the code at the new commit.

## Run it

From the repo root:

```sh
.agents/skills/verify-discard-undo/bin/check            # anchors, then all 8 configurations (~5 s)
.agents/skills/verify-discard-undo/bin/check anchors    # anchors only, no Java needed
.agents/skills/verify-discard-undo/bin/check code-crash # anchors and one configuration
.agents/skills/verify-discard-undo/bin/check tools      # paths of the pinned java and tla2tools.jar
```

It needs `node`, `curl` and Java 11 or later. On macOS arm64 it fetches a pinned Temurin 21 JRE if no Java is found. TLC is pinned to v1.7.4 by SHA-256. Both are cached in `~/.cache/l1git-formal`. Output goes to `.context/verify-discard-undo/<config>/` (or `$TMPDIR/verify-discard-undo` when `.context/` is not ignored): `tlc.out` per configuration, which holds TLC's counterexample for a violated one.

The configurations (rows of `CONFIGS` in `bin/check`):

| Config | Power cuts | Fixes on | Expected | Shows |
| --- | --- | --- | --- | --- |
| `code-crash` | no | none | violated | finding 1 |
| `code-power` | yes | none | violated | finding 2 |
| `fix1-crash` | no | 1 | holds | fix 1 suffices without power cuts; guards everything else in the crash model |
| `fix1-power` | yes | 1 | violated | fix 1 alone does not survive power cuts |
| `fixes-but-2a` / `-2b` / `-2c` | yes | all but one | violated | each fsync fix is needed |
| `all-fixes` | yes | all | holds | the fixes together keep the promise; guards everything else in the power model |

`check: everything as expected` with exit 0 means: the code still has the shape the model describes, the open findings are still open, and nothing else breaks the promise within the bounds.

## Reading a result

Read every TLC result with `/statechart`, using `model/view.mjs` as its view. It turns a violation into its shortest path in plain words ("you click Redo", "a file changed, so Undo or Redo stops", "you stage or commit something else"), and draws the chart when the model passes. Give it the generated `MC.tla` and `MC.cfg` from `.context/verify-discard-undo/<config>/`. It needs TLC and Java: `bin/check tools` prints the pinned ones. Run it from a new output folder.

**`DIFF <anchor>`.** The code no longer has the shape the model assumes. Read the diff of that function. The anchor's `model:` line names the action it backs, and `if this changed on purpose:` says what to update.
- If the change is intended, update the model action, the anchor regexes and, if it fixes a finding, that finding's knob in the `code-*` rows. Then rerun.
- Never edit an anchor just to make it match without reading the code it guards.

**`DIFF code-crash` or `code-power` now holds.** A finding looks fixed. Confirm it in the code and with `repro/finding1_test.rs` for finding 1. Then set that fix's knob to TRUE in every row (it is now how the code behaves), update the Findings section and the expectations, and move the sync commit.

**`DIFF fix1-crash` or `all-fixes` is now violated.** Something other than the known findings breaks the promise. Read the path with `/statechart`. Then decide whether it is a real bug or a modeling error:
1. Map each step of the path to the code its action names (the comments in `DiscardUndo.tla`).
2. If any step does something the code cannot do, such as an order the code never takes or a state the code rules out, it is a modeling error. Fix the model, not the property.
3. If every step is something the code does, it is a real bug. Reproduce it on the real code as `repro/finding1_test.rs` does: the `discard.rs` test fixture, `editing(..)` to change a file mid-step, `coordinator.write/undo/redo`. Then report it in the code's words.

**`error`.** TLC could not run the model, for example after a syntax error in an edit. Read `tlc.out`.

Do not weaken `WorkIsNeverLost`, shrink the bounds, or flip a knob in a `code-*` row to get a pass. A knob says how the code behaves.

## Updating the verification on purpose

- **New step in a covered function.** Add an action that names the code, add it to `Next`, add an anchor, and add a label to `model/view.mjs`.
- **New fix.** Add a knob, add a `fixes-but-*` row showing it is needed, and keep `all-fixes` holding.
- **Bigger bounds.** Edit `TwoPaths` in `model/MC.tla` and `MaxRequests` in `bin/check`. That is for a one-off deep run, not the everyday check. With three paths and 4 requests, `fix1-crash` holds after about 80 s (4.95 million states), and the power-cut configurations take many minutes or longer.
- **Before finishing**, rerun `bin/check` until it prints `everything as expected`. Then update the sync commit and the Findings section.

## Files

- `model/DiscardUndo.tla`: the model and the property.
- `model/MC.tla`: the two paths.
- `model/view.mjs`: plain-language labels for `/statechart`.
- `anchors.json` and `bin/anchors.mjs`: the code shape the model assumes.
- `bin/check`: tool setup, anchors, every configuration and its expected result.
- `repro/finding1_test.rs`: finding 1 on the real code.
