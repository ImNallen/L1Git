---
name: verify-discard-undo
description: Formal check (TLA+ model, TLC) that L1 Git never loses work you discard, across Discard, Undo, Redo, later writes, kills, errors, and power cuts. Use before and after any change to the undo store or to how Discard, Undo, or Redo place files - crates/git-core/src/write/{store.rs, discard.rs, files.rs, flush.rs, change.rs, txn.rs, mod.rs} - and when a bug report mentions lost discarded changes or a broken undo history.
---

# Verify that discarded work can always come back

**The promise.** When you discard changes in L1 Git, Undo can always bring them back.

**The harm if it breaks.** Your uncommitted work is gone for good: once Discard replaces a file, the copy in the undo entry is the only place that work lives.

Tests check the orders someone thought to write. This check explores every order of the steps below, with L1 Git killed or stopped by an error between any two of them and, in some configurations, the power going out at any point.

## What is verified, and what is not

`model/DiscardUndo.tla` is a TLA+ model of one discard (undo entry `E`) of two files, `a` and `b`, and of what can follow it:

- **The discard**, `discard.rs land()`. It copies each file into `entries/<E>/files`, writes `applied.json` and `change.json`, saves `log.json` with `E` pending, replaces each file with HEAD's version, and confirms. It can also stop after replacing some or none of the files.
- **Recovery after a kill**, `store.rs settled_log()`, which keeps a pending discard.
- **Undo and Redo**, `mod.rs Coordinator::step` → `change.rs Change::step` → `discard.rs put_back()` or `redo()` → `files.rs check_files/place_checked/prepare/place`, including a step that stops partway. A stopped Redo drops the files it did not replace from `change.json`.
- **Your next write**: `store.rs Log::pushed()` drops the redo side, and `forget()` deletes the dropped entry's folder.
- **Kills**: L1 Git is force-quit at any point.
- **Power cuts**, in the `code-power*` and `fixes-but-*` configurations. Each disk commits its metadata (creates, renames, deletes) in order, and a file's data reaches disk only when it is fsynced or written back. A file whose name survives a cut without its data reads empty. With `TwoDisks`, the worktree is on another disk than the undo store, and neither disk waits for the other. One disk is kinder than POSIX, so any loss found here can also happen there.

The property is `WorkIsNeverLost`: for each file, the worktree still holds your edit, or a readable undo entry (`log.json` lists it, its readable record lists the file, and its copy holds the edit) can bring it back.

**Bounds:** two files, one discard, at most 3 of your Undo, Redo or later-write requests, and at most one power cut. TLC explores every order within these bounds: 102 to 3,744 distinct states per configuration, about 6 s in total.

**Left out:**
- Other writes' own undo entries. Stage, commit, stash and rebase appear only as "a later write" that drops the redo side.
- More than 100 entries (`MAX_ENTRIES`), when `E` falls off the undo side by design.
- Two L1 Git processes. The store's file lock serializes them, and the model treats each request as holding it.
- An editor saving a file in the instant between `unchanged()` and `rename()`. That window is not closable with plain file APIs.
- Damaged files other than by a power cut.
- Whether Undo agrees to run at once. If you edit a file after its entry was recorded, Undo refuses the whole entry until that file matches again, so that it never overwrites your new edit. The entry and its copies stay. This includes a file you edit after L1 Git was killed partway through a Redo.
- Untracked files (placed as "absent" rather than HEAD's version).
- Windows file semantics. See finding 2 for what each fix does there.
- Another disk mounted inside the worktree. On macOS the folder sync waits for one disk only.
- Disks that lack a sync call, such as network disks. Discard and Undo work there without the promise about power cuts.

A pass covers this model under these bounds, not the whole of L1 Git.

## Findings

**Finding 1, without any crash: fixed.** A Redo that stopped partway left `E` on the Redo side of `log.json`, and the next stage or commit deleted `entries/<E>` with the only copy of the files it had replaced. An editor save, a kill, a failed rename, and a failed log save all led there.

`discard.rs redo()` now saves the log with `E` back on the Undo side just before it replaces the first file (`RedoSavesLogFirst`). When it stops, it does one of two things:

- If it replaced some files, it rewrites `change.json` without the others. Otherwise a file that your editor changed would make Undo refuse the whole entry.
- If it replaced none, it puts `E` back on the Redo side, so you can try the Redo again.

`code-crash` holds with this fix. With `RedoSavesLogFirst = FALSE`, it is violated. `repro/finding1_test.rs` and the `redo` tests in `discard.rs` cover it on the real code.

**Finding 2, power cuts: fixed.** Nothing on the discard path was fsynced, so a power cut could keep the replaced file and lose the copy. The fix has five parts. Each `fixes-but-*` configuration switches one off and is violated. `repro/finding2_powercut.sh` shows the same on real ext4 disks.

- **2a:** `discard.rs land()` syncs the copies before the record and the log name them (`EntryFsyncedFirst`). A sync after `pending()` would be too late: a kill between the two leaves a pending entry with unsynced copies, and a later Redo relies on them.
- **2b:** `files.rs place_checked()` syncs each file that Undo restores before the first rename (`UndoFsyncsRestored`). `rename_across()` does so for a worktree on another disk than its Git folder. Otherwise a later write's `forget()` can delete the copies while the restored file is still empty on disk.
- **2c:** `store.rs replace_json()` syncs `<name>.new` before its rename (`StoreWritesFsync`). An empty `log.json` or `change.json` makes L1 Git refuse the whole history.
- **2d:** `keep_names()` syncs the entry's folders and the store folder before Discard or Redo replaces the first file. `put_back()` syncs the folders of every file the entry lists, deleted ones included, before Undo saves the log (`FoldersFsynced`). On one disk that commits metadata in order, this part is not needed (`code-power` holds without it). The worktree and the undo store can be on two disks, and then nothing else orders a rename on one against a rename or delete on the other.
- **2e:** `land()` and `place_checked()` sync HEAD's version before Discard or Redo renames it into place (`HeadFsynced`). Git still has that version, so an empty one loses no work by itself. But Undo takes an empty file for your newer edit and refuses the whole entry, so the work would not come back with Undo.

What a sync means on each system (`flush.rs`):

- **macOS.** `fsync` hands data to the drive, which can still write it in any order, so it is not enough. `F_BARRIERFSYNC` keeps it ahead of later writes on that disk, which is all that 2a, 2b, 2c and 2e need. 2d needs `F_FULLFSYNC`, which waits for the disk, because the next step can be on another one. One call covers every file that was fsynced before it, so hundreds of files cost one flush.
- **Linux.** `fsync` waits for the disk. A rename is on disk only once its folder is fsynced, so 2d matters there too.
- **Windows.** 2a, 2b, 2c and 2e use `FlushFileBuffers`, which waits for the disk. Windows cannot flush a folder, so 2d does nothing. NTFS logs metadata in order, which covers one disk. With the worktree and the undo store on two disks, a power cut can still lose work.

## Coverage and sync

Last confirmed that the model describes the code at **commit `c6279528d663357fd5f74409dd967c364c85132d`** ("fix(undo): keep an undone deletion through a power cut"). That commit is on a pull request branch. If your clone lacks it after a squash merge, run `git fetch origin c6279528d663357fd5f74409dd967c364c85132d`.

| File (`crates/git-core/src/write/`) | Functions the model stands for |
| --- | --- |
| `discard.rs` | `land`, `sync_copies`, `redo`, `put_back`, `DiscardChange::without` |
| `store.rs` | `record_with`, `pending`, `save`, `write_file`, `replace_json`, `keep_names`, `settled_log`, `landed`, `Log::pushed`, `Log::position`, `Recorded::confirm_checked`, `forget` |
| `files.rs` | `capture`, `copy_private`, `check_files`, `holds`, `place_checked`, `prepare`, `place`, `rename_across`, `unchanged` |
| `flush.rs` | `file`, `order`, `folders` |
| `change.rs` | `Change::step` (Discard arm), `keeps_overwritten_files` |
| `txn.rs` | `commit_recorded`, `publish` |
| `mod.rs` | `Coordinator::step`, `Coordinator::write` |

`anchors.json` pins the statements and order the model relies on in each of these. Every anchor names the model action it backs.

**Does a change touch the verified code?** Run:

```sh
git diff --stat c6279528d663357fd5f74409dd967c364c85132d -- crates/git-core/src/write/{discard,store,files,change,txn,mod,flush}.rs
```

If it lists changes to the functions above, run the check. Move the sync commit (here and in the command) forward only after you have read those changes and confirmed that the model, anchors and configurations still describe the code at the new commit.

## Run it

From the repo root:

```sh
.agents/skills/verify-discard-undo/bin/check            # anchors, then all 8 configurations (~6 s)
.agents/skills/verify-discard-undo/bin/check anchors    # anchors only, no Java needed
.agents/skills/verify-discard-undo/bin/check code-crash # anchors and one configuration
.agents/skills/verify-discard-undo/bin/check tools      # paths of the pinned java and tla2tools.jar
```

It needs `node`, `curl` and Java 11 or later. On macOS arm64 it fetches a pinned Temurin 21 JRE if no Java is found. TLC is pinned to v1.7.4 by SHA-256. Both are cached in `~/.cache/l1git-formal`. Output goes to `.context/verify-discard-undo/<config>/` (or `$TMPDIR/verify-discard-undo` when `.context/` is not ignored): `tlc.out` per configuration, which holds TLC's counterexample for a violated one.

The configurations (rows of `CONFIGS` in `bin/check`):

| Config | Power cuts | Disks | Fixes on | Expected | Shows |
| --- | --- | --- | --- | --- | --- |
| `code-crash` | no | 1 | all | holds | the code keeps the promise while the power stays on |
| `code-power` | yes | 1 | all | holds | and through a power cut |
| `code-power-two-disks` | yes | 2 | all | holds | and with the worktree and the undo store on two disks |
| `fixes-but-2a` / `-2b` / `-2c` | yes | 1 | all but one | violated | each fsync fix is needed |
| `fixes-but-2d` | yes | 2 | all but one | violated | the folder syncs are needed |
| `fixes-but-2e` | yes | 1 | all but one | violated | the sync of HEAD's version is needed |

The `code-*` rows check both properties. `WorkIsNeverLost` says the work still exists, in the worktree or in an entry. `UndoIsNeverBlocked` says a power cut leaves no empty file that would make Undo refuse. `fixes-but-2e` checks the second one, and the other rows check the first.

`check: everything as expected` with exit 0 means: the code still has the shape the model describes, every fix is still needed, and nothing breaks the promise within the bounds.

## Reading a result

Read every TLC result with `/statechart`, using `model/view.mjs` as its view. It turns a violation into its shortest path in plain words ("you click Redo", "a file changed, so Undo or Redo stops", "you stage or commit something else"), and draws the chart when the model passes. Give it the generated `MC.tla` and `MC.cfg` from `.context/verify-discard-undo/<config>/`. It needs TLC and Java: `bin/check tools` prints the pinned ones. Run it from a new output folder.

**`DIFF <anchor>`.** The code no longer has the shape the model assumes. Read the diff of that function. The anchor's `model:` line names the action it backs, and `if this changed on purpose:` says what to update.
- If the change is intended, update the model action, the anchor regexes and, if it fixes a finding, that finding's knob in the `code-*` rows. Then rerun.
- Never edit an anchor just to make it match without reading the code it guards.

**`DIFF fixes-but-*` now holds.** That fix no longer changes the result within the bounds. Either the model lost the steps that need it, or other code now covers it. Find out which before you remove anything.

**`DIFF code-*` is now violated.** Something breaks the promise. Read the path with `/statechart`. Then decide whether it is a real bug or a modeling error:
1. Map each step of the path to the code its action names (the comments in `DiscardUndo.tla`).
2. If any step does something the code cannot do, such as an order the code never takes or a state the code rules out, it is a modeling error. Fix the model, not the property.
3. If every step is something the code does, it is a real bug. Reproduce it on the real code as `repro/finding1_test.rs` does: the `discard.rs` test fixture, `editing(..)` to change a file mid-step, `coordinator.write/undo/redo`. Then report it in the code's words.

**`error`.** TLC could not run the model, for example after a syntax error in an edit. Read `tlc.out`.

Do not weaken `WorkIsNeverLost` or `UndoIsNeverBlocked`, shrink the bounds, or flip a knob in a `code-*` row to get a pass. A knob says how the code behaves.

## Updating the verification on purpose

- **New step in a covered function.** Add an action that names the code, add it to `Next`, add an anchor, and add a label to `model/view.mjs`.
- **New fix.** Add a knob, add a `fixes-but-*` row showing it is needed, and keep the `code-*` rows holding.
- **Bigger bounds.** Edit `TwoPaths` in `model/MC.tla` and `MaxRequests` in `bin/check`. That is for a one-off deep run, not the everyday check. With three paths and 4 requests, `code-crash` holds (15,019 states), `code-power` holds (30,422) and `code-power-two-disks` holds (45,008), each in under two minutes.
- **Before finishing**, rerun `bin/check` until it prints `everything as expected`. Then update the sync commit and the Findings section.

## Files

- `model/DiscardUndo.tla`: the model and its two properties.
- `model/MC.tla`: the two paths.
- `model/view.mjs`: plain-language labels for `/statechart`.
- `anchors.json` and `bin/anchors.mjs`: the code shape the model assumes.
- `bin/check`: tool setup, anchors, every configuration and its expected result.
- `repro/finding1_test.rs`: finding 1 on the real code.
- `repro/finding2_powercut.sh` and `.rs`: finding 2 on the real code, with power cuts on real ext4 disks. It needs Docker and takes about a minute.
