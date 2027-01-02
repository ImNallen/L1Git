---------------------------- MODULE DiscardUndo ----------------------------
(***************************************************************************)
(* L1 Git's promise for Discard: work you discard can always be brought   *)
(* back with Undo. Once the files are replaced, the copies in the undo     *)
(* entry are the only place that work lives. WorkIsNeverLost says so, and  *)
(* UndoIsNeverBlocked says a power cut leaves no file that stops the Undo. *)
(*                                                                         *)
(* The model follows ONE discard (undo entry E) of the paths in PathList   *)
(* through the steps the code takes, then the Undo, Redo, and later write  *)
(* that can follow it. L1 Git can stop with an error or be killed between  *)
(* any two steps, and, when PowerLoss is TRUE, the machine can lose power, *)
(* which keeps only what the file system had put on disk.                  *)
(*                                                                         *)
(* Every action names the code it stands for. Paths are relative to        *)
(* crates/git-core/src/write/. anchors.json pins each of those claims.     *)
(***************************************************************************)
EXTENDS Naturals, Sequences

CONSTANTS
    PathList,              \* the files one Discard covers, in the order land() visits them
    PowerLoss,             \* can the machine lose power?
    TwoDisks,              \* is the worktree on another disk than the undo store?
    MaxRequests,           \* bound on your Undo / Redo / later-write requests
    \* How the code behaves. The current code is TRUE for all of them; each is
    \* one fix (see SKILL.md, Findings). Never set them to make a run pass.
    RedoSavesLogFirst,     \* finding 1: discard.rs redo() puts E back on the undo side before placing files
    EntryFsyncedFirst,     \* finding 2a: discard.rs land() fsyncs the copies before the record and the log name them
    UndoFsyncsRestored,    \* finding 2b: files.rs place_checked() fsyncs each restored file before its rename
    StoreWritesFsync,      \* finding 2c: store.rs replace_json() fsyncs the new file before the rename
    FoldersFsynced,        \* finding 2d: names reach one disk before the other disk loses the work they keep
    HeadFsynced            \* finding 2e: land() and place_checked() fsync HEAD's version before its rename

Paths == {PathList[i] : i \in 1..Len(PathList)}

(* --- Files the model tracks ------------------------------------------- *)
\* Wt(p):   the worktree file p.     "work" = your uncommitted edit, "head" = HEAD's version
\* Copy(p): entries/<E>/files/<i>.before (store.rs entry_dir)   "work" | "none"
\* Record:  entries/<E>/applied.json + change.json: the set of paths change.json
\*          lists. {} when either file is missing or unreadable.
\* LogF:    log.json, as it concerns E:
\*            "none"    E is not in the log
\*            "pending" log.pending = E           (store.rs Store::pending)
\*            "pushed"  E on the undo side         (store.rs Log::pushed)
\*            "undone"  E on the redo side         (store.rs Log::stepped, Direction::Undo)
\*            "dropped" a later write cut E off    (Log::pushed keeps entries[..len - undone])
\* A file whose name survived a power cut without its data reads "empty".
Wt(p)   == <<"wt", p>>
Copy(p) == <<"copy", p>>
Record  == <<"record", "E">>
LogF    == <<"log", "E">>
Gone(o) == IF o = Record THEN {} ELSE "none"
Objs      == {Wt(p) : p \in Paths} \cup {Copy(p) : p \in Paths} \cup {Record, LogF}

VARIABLES
    mem,       \* each file as running processes see it (the OS page cache)
    disk,      \* each file as a power cut would leave it: [val, synced]
    journal,   \* metadata changes not yet on disk, oldest first: [obj, val, data]. Each disk keeps its own order.
    pc,        \* where the L1 Git request is
    todo,      \* paths left in the current per-path loop
    placed,    \* paths the current loop has placed
    discarded, \* the one Discard has started
    requests,  \* Undo / Redo / later-write requests so far
    losses     \* power cuts so far

vars == <<mem, disk, journal, pc, todo, placed, discarded, requests, losses>>

(* --- File system ------------------------------------------------------------ *)
(* A write or rename is visible at once (mem) and queued as a metadata change   *)
(* (journal). A disk commits metadata in the order it was made, so a power cut  *)
(* keeps a prefix of each disk's journal. A file's data reaches disk only       *)
(* when it is fsynced or written back; a name that survives without its data   *)
(* reads empty. This is kinder than POSIX, which promises no order without     *)
(* fsync, so any loss found here is also possible there.                        *)

\* op.data: the file's data was fsynced before this metadata change.
\* log.json and the entry's .json files are written to "<name>.new" and renamed
\* (store.rs replace_json()), so their data rides on StoreWritesFsync.
Op(o, v, data) == [obj |-> o, val |-> v, data |-> data]

\* Changes in one step, each to a different file.
WriteAll(ops) ==
    /\ mem' = [o \in Objs |->
                 IF \E i \in 1..Len(ops) : ops[i].obj = o
                 THEN ops[CHOOSE i \in 1..Len(ops) : ops[i].obj = o].val
                 ELSE mem[o]]
    /\ journal' = journal \o ops

Write(o, v, data) == WriteAll(<<Op(o, v, data)>>)

RECURSIVE Apply(_, _, _)
Apply(d, ops, S) ==
    IF ops = <<>> THEN d
    ELSE LET op == Head(ops)
         IN Apply([d EXCEPT ![op.obj] = [val |-> op.val, synced |-> op.data \/ op.obj \in S]],
                  Tail(ops), S)

OnWorktreeDisk(op) == TwoDisks /\ op.obj \in {Wt(p) : p \in Paths}
OnStoreDisk(op) == ~OnWorktreeDisk(op)

\* fsync of the files in S: their data is on disk, whenever their names follow.
FsyncFiles(S) ==
    /\ disk' = [o \in Objs |-> IF o \in S THEN [disk[o] EXCEPT !.synced = TRUE] ELSE disk[o]]
    /\ journal' = [i \in 1..Len(journal) |->
                     IF journal[i].obj \in S THEN [journal[i] EXCEPT !.data = TRUE] ELSE journal[i]]

\* flush.rs folders(): fsync of folders commits the metadata of their disk. It
\* does not write the data of the files in them.
FsyncFoldersOfStore ==
    /\ disk' = Apply(disk, SelectSeq(journal, OnStoreDisk), {})
    /\ journal' = SelectSeq(journal, OnWorktreeDisk)
FsyncFoldersOfWorktree ==
    IF TwoDisks
    THEN /\ disk' = Apply(disk, SelectSeq(journal, OnWorktreeDisk), {})
         /\ journal' = SelectSeq(journal, OnStoreDisk)
    ELSE FsyncFoldersOfStore

Visible(o, d) == IF d.synced \/ d.val = Gone(o) THEN d.val
                 ELSE IF o = Record THEN {} ELSE "empty"

(* --- Start: your edits are on disk, nothing recorded ---------------------- *)
Init ==
    /\ mem = [o \in Objs |-> IF o \in {Wt(p) : p \in Paths} THEN "work" ELSE Gone(o)]
    /\ disk = [o \in Objs |-> [val |-> mem[o], synced |-> TRUE]]
    /\ journal = <<>>
    /\ pc = "idle"
    /\ todo = {}
    /\ placed = {}
    /\ discarded = FALSE
    /\ requests = 0
    /\ losses = 0

Loop(next, rest, done) ==
    /\ todo' = rest
    /\ placed' = done
    /\ pc' = IF rest = {} THEN next ELSE pc

(* --- Discard: mod.rs Coordinator::write -> discard.rs discard() -> land() --- *)
YouDiscard ==
    /\ pc = "idle" /\ ~discarded
    /\ discarded' = TRUE
    /\ pc' = "d_copy" /\ todo' = Paths /\ placed' = {}
    /\ UNCHANGED <<mem, disk, journal, requests, losses>>

\* land(): store.record_with(.., |entry| capture(root, path, &files, "<i>.before"))
\* files.rs capture() -> copy_private(): a new file, written, not fsynced.
DiscardCopiesAFile ==
    /\ pc = "d_copy"
    /\ \E p \in todo :
         /\ Write(Copy(p), mem[Wt(p)], FALSE)
         /\ Loop(IF EntryFsyncedFirst THEN "d_sync" ELSE "d_record", todo \ {p}, {})
    /\ UNCHANGED <<disk, discarded, requests, losses>>

\* land(): sync_copies(&files), still inside record_with()'s fill.
DiscardFsyncsCopies ==
    /\ pc = "d_sync"
    /\ FsyncFiles({Copy(p) : p \in Paths})
    /\ pc' = "d_record"
    /\ UNCHANGED <<mem, todo, placed, discarded, requests, losses>>

\* store.rs record_with(): self.write(id, "applied.json") ; self.write(id, "change.json")
DiscardWritesRecord ==
    /\ pc = "d_record"
    /\ Write(Record, Paths, StoreWritesFsync)
    /\ pc' = "d_pending"
    /\ UNCHANGED <<disk, todo, placed, discarded, requests, losses>>

\* store.rs record_with() -> pending(): self.save(&log.with_pending(id))
DiscardSavesPending ==
    /\ pc = "d_pending"
    /\ Write(LogF, "pending", StoreWritesFsync)
    /\ pc' = IF FoldersFsynced THEN "d_names" ELSE "d_place"
    /\ todo' = Paths
    /\ UNCHANGED <<disk, placed, discarded, requests, losses>>

\* land(): store.keep_names(&store.entry(applied.id))
DiscardFsyncsFolders ==
    /\ pc = "d_names"
    /\ FsyncFoldersOfStore
    /\ pc' = "d_place"
    /\ UNCHANGED <<mem, todo, placed, discarded, requests, losses>>

\* land(): unchanged(root, path, stat) ; files.rs place(): fs::rename(prepared, file).
\* The prepared file is git checkout-index output in a scratch folder. land()
\* calls flush::file() on each one before the first rename.
DiscardPlacesAFile ==
    /\ pc = "d_place"
    /\ \E p \in todo :
         /\ Write(Wt(p), "head", HeadFsynced)
         /\ Loop("d_confirm", todo \ {p}, placed \cup {p})
    /\ UNCHANGED <<disk, discarded, requests, losses>>

\* land(): txn.commit_recorded(recorded, ..) -> publish() ; Recorded::confirm()
\* -> save(&log.pushed(id)) ; forget() keeps E, which the log lists.
DiscardConfirms ==
    /\ pc = "d_confirm"
    /\ Write(LogF, "pushed", StoreWritesFsync)
    /\ pc' = "idle" /\ todo' = {} /\ placed' = {}
    /\ UNCHANGED <<disk, discarded, requests, losses>>

\* land(): keep_names() fails, a path changed since it was read (unchanged()
\* fails), or place() fails.
\* With nothing placed: Err; Recorded's drop saves log.without_pending() and
\* NewEntry's drop removes entries/<E>. With some placed: recorded.replace(..)
\* keeps the placed paths and commit_recorded() confirms E.
DiscardRefusesAFile ==
    /\ pc \in {"d_names", "d_place"}
    /\ IF placed = {}
       THEN WriteAll(<<Op(LogF, "none", StoreWritesFsync), Op(Record, {}, FALSE)>>
                     \o [i \in 1..Len(PathList) |-> Op(Copy(PathList[i]), "none", FALSE)])
       ELSE WriteAll(<<Op(Record, placed, StoreWritesFsync), Op(LogF, "pushed", StoreWritesFsync)>>)
    /\ pc' = "idle" /\ todo' = {} /\ placed' = {}
    /\ UNCHANGED <<disk, discarded, requests, losses>>

(* --- The next locked request settles a pending entry ----------------------- *)
\* store.rs settled_log(): log.pending = E ; landed(): keeps_overwritten_files()
\* is true for a discard, so it writes change.json again and saves log.pushed(E).
\* With change.json missing or unreadable it answers history_changed instead.
L1GitSettlesPending ==
    /\ pc = "idle"
    /\ mem[LogF] = "pending" /\ mem[Record] # {}
    /\ WriteAll(<<Op(Record, mem[Record], StoreWritesFsync), Op(LogF, "pushed", StoreWritesFsync)>>)
    /\ UNCHANGED <<disk, pc, todo, placed, discarded, requests, losses>>

(* --- Undo and Redo: mod.rs Coordinator::step -> change.rs Change::step ->  *)
(*     discard.rs put_back() / redo() -> files.rs check_files(),                *)
(*     place_checked(), prepare(), place()                                    *)
HoldsBefore(p) == mem[Wt(p)] = "work" /\ mem[Copy(p)] = "work"   \* files.rs holds(before): same bytes as the copy
HoldsAfter(p)  == mem[Wt(p)] = "head"                             \* files.rs holds(after)

UndoPlaced == IF FoldersFsynced THEN "u_names" ELSE "u_save"

\* Log::position(E, Undo) is Next only while E is on the undo side.
\* check_files() skips a path already at its target and refuses the whole
\* step if any path holds neither side; prepare() needs each copy. Only the
\* paths change.json lists take part, and Coordinator::step reads it first.
YouUndo ==
    /\ pc = "idle" /\ requests < MaxRequests
    /\ mem[LogF] = "pushed" /\ mem[Record] # {}
    /\ \A p \in mem[Record] : HoldsBefore(p) \/ HoldsAfter(p)
    /\ \A p \in mem[Record] : ~HoldsBefore(p) => mem[Copy(p)] = "work"
    /\ LET need == {p \in mem[Record] : ~HoldsBefore(p)}
       IN /\ todo' = need
          /\ pc' = IF need = {} THEN UndoPlaced ELSE "u_place"
    /\ placed' = {}
    /\ requests' = requests + 1
    /\ UNCHANGED <<mem, disk, journal, discarded, losses>>

\* place_checked(): prepare() and flush::file() for every file, then place() for
\* each: fs::rename(temporary, file)
UndoPlacesAFile ==
    /\ pc = "u_place"
    /\ \E p \in todo :
         /\ Write(Wt(p), "work", UndoFsyncsRestored)
         /\ Loop(UndoPlaced, todo \ {p}, placed \cup {p})
    /\ UNCHANGED <<disk, discarded, requests, losses>>

\* put_back(): flush::folders() of every file the entry restores, placed or not
UndoFsyncsFolders ==
    /\ pc = "u_names"
    /\ FsyncFoldersOfWorktree
    /\ pc' = "u_save"
    /\ UNCHANGED <<mem, todo, placed, discarded, requests, losses>>

\* change.rs Change::step (Discard arm, Undo): store.save(step.log())
UndoSaves ==
    /\ pc = "u_save"
    /\ Write(LogF, "undone", StoreWritesFsync)
    /\ pc' = "idle" /\ placed' = {}
    /\ UNCHANGED <<disk, todo, discarded, requests, losses>>

\* Log::position(E, Redo) is Next only while E is on the redo side.
YouRedo ==
    /\ pc = "idle" /\ requests < MaxRequests
    /\ mem[LogF] = "undone" /\ mem[Record] # {}
    /\ \A p \in mem[Record] : HoldsBefore(p) \/ HoldsAfter(p)
    /\ LET need == {p \in mem[Record] : ~HoldsAfter(p)}
       IN /\ todo' = need
          /\ pc' = IF RedoSavesLogFirst THEN "r_first"
                   ELSE IF need = {} THEN "r_save" ELSE "r_place"
    /\ placed' = {}
    /\ requests' = requests + 1
    /\ UNCHANGED <<mem, disk, journal, discarded, losses>>

\* discard.rs redo(): store.save(step.log()) puts E back on the undo side just
\* before the first file is replaced. If it fails, the Redo stops (L1GitIsKilled).
RedoSavesFirst ==
    /\ pc = "r_first"
    /\ Write(LogF, "pushed", StoreWritesFsync)
    /\ pc' = IF todo = {} THEN "idle" ELSE IF FoldersFsynced THEN "r_names" ELSE "r_place"
    /\ UNCHANGED <<disk, todo, placed, discarded, requests, losses>>

\* redo(): store.keep_names(entry)
RedoFsyncsFolders ==
    /\ pc = "r_names"
    /\ FsyncFoldersOfStore
    /\ pc' = "r_place"
    /\ UNCHANGED <<mem, todo, placed, discarded, requests, losses>>

\* Places HEAD's version again from the "<i>.after" copy, which place_checked()
\* prepares and syncs as for an Undo.
RedoPlacesAFile ==
    /\ pc = "r_place"
    /\ \E p \in todo :
         /\ Write(Wt(p), "head", HeadFsynced)
         /\ Loop(IF RedoSavesLogFirst THEN "idle" ELSE "r_save", todo \ {p}, placed \cup {p})
    /\ UNCHANGED <<disk, discarded, requests, losses>>

\* Before the fix for finding 1: the log was saved only after every file was placed.
RedoSaves ==
    /\ pc = "r_save"
    /\ Write(LogF, "pushed", StoreWritesFsync)
    /\ pc' = "idle" /\ placed' = {}
    /\ UNCHANGED <<disk, todo, discarded, requests, losses>>

\* place_checked(): a path changed since check_files() read it (unchanged()
\* fails, e.g. your editor saved it) or place() fails. The error carries
\* words.undone / words.redone. Undo returns before saving the log.
UndoStops ==
    /\ pc \in {"u_place", "u_names"}
    /\ pc' = "idle" /\ todo' = {} /\ placed' = {}
    /\ UNCHANGED <<mem, disk, journal, discarded, requests, losses>>

\* discard.rs redo(), inspect_err. With nothing placed, E goes back to the redo
\* side. With some placed, change.json drops the paths Redo did not place, so
\* Undo does not need them to match. If either write fails, E stays as
\* RedoSavesFirst left it, as after L1GitIsKilled.
RedoStops ==
    /\ pc \in {"r_names", "r_place"}
    /\ IF ~RedoSavesLogFirst THEN UNCHANGED <<mem, journal>>
       ELSE IF placed = {} THEN Write(LogF, "undone", StoreWritesFsync)
       ELSE Write(Record, mem[Record] \ todo, StoreWritesFsync)
    /\ pc' = "idle" /\ todo' = {} /\ placed' = {}
    /\ UNCHANGED <<disk, discarded, requests, losses>>

(* --- A later write while E is on the redo side ----------------------------- *)
\* Any write you make next (stage, commit, checkout, ...). On confirm,
\* Log::pushed() keeps entries[..len - undone], so E falls off, and forget()
\* runs fs::remove_dir_all on entries/<E>: its copies and record go.
YouWriteSomethingElse ==
    /\ pc = "idle" /\ requests < MaxRequests
    /\ mem[LogF] = "undone"
    /\ WriteAll(<<Op(LogF, "dropped", StoreWritesFsync), Op(Record, {}, FALSE)>>
                \o [i \in 1..Len(PathList) |-> Op(Copy(PathList[i]), "none", FALSE)])
    /\ requests' = requests + 1
    /\ UNCHANGED <<disk, pc, todo, placed, discarded, losses>>

(* --- Failures -------------------------------------------------------------- *)
\* L1 Git is killed (force quit, crash, SIGKILL). The OS keeps every file.
L1GitIsKilled ==
    /\ pc # "idle"
    /\ pc' = "idle" /\ todo' = {} /\ placed' = {}
    /\ UNCHANGED <<mem, disk, journal, discarded, requests, losses>>

\* The OS writes back the oldest metadata change of a disk, with its data.
OsWritesBack ==
    /\ \E i \in 1..Len(journal) :
         /\ \A k \in 1..(i - 1) : OnWorktreeDisk(journal[k]) # OnWorktreeDisk(journal[i])
         /\ disk' = [disk EXCEPT ![journal[i].obj] = [val |-> journal[i].val, synced |-> TRUE]]
         /\ journal' = SubSeq(journal, 1, i - 1) \o SubSeq(journal, i + 1, Len(journal))
    /\ UNCHANGED <<mem, pc, todo, placed, discarded, requests, losses>>

\* The OS writes back the data of a file whose name is already on disk.
OsWritesBackData ==
    /\ \E o \in Objs :
         /\ ~disk[o].synced
         /\ \A i \in 1..Len(journal) : journal[i].obj # o
         /\ disk' = [disk EXCEPT ![o].synced = TRUE]
    /\ UNCHANGED <<mem, journal, pc, todo, placed, discarded, requests, losses>>

\* The power goes out: a prefix of each disk's journal made it. L1 Git starts again.
PowerGoesOut ==
    /\ PowerLoss /\ losses = 0
    /\ LET onStore == SelectSeq(journal, OnStoreDisk)
           onWorktree == SelectSeq(journal, OnWorktreeDisk)
       IN \E s \in 0..Len(onStore), w \in 0..Len(onWorktree) :
         LET d == Apply(disk, SubSeq(onStore, 1, s) \o SubSeq(onWorktree, 1, w), {})
         IN /\ mem' = [o \in Objs |-> Visible(o, d[o])]
            /\ disk' = [o \in Objs |-> [val |-> Visible(o, d[o]), synced |-> TRUE]]
    /\ journal' = <<>>
    /\ pc' = "idle" /\ todo' = {} /\ placed' = {}
    /\ losses' = 1
    /\ UNCHANGED <<discarded, requests>>

Next ==
    \/ YouDiscard \/ DiscardCopiesAFile \/ DiscardFsyncsCopies \/ DiscardWritesRecord
    \/ DiscardSavesPending \/ DiscardFsyncsFolders \/ DiscardPlacesAFile \/ DiscardConfirms \/ DiscardRefusesAFile
    \/ L1GitSettlesPending
    \/ YouUndo \/ UndoPlacesAFile \/ UndoFsyncsFolders \/ UndoSaves
    \/ YouRedo \/ RedoSavesFirst \/ RedoFsyncsFolders \/ RedoPlacesAFile \/ RedoSaves
    \/ UndoStops \/ RedoStops
    \/ YouWriteSomethingElse
    \/ L1GitIsKilled \/ OsWritesBack \/ OsWritesBackData \/ PowerGoesOut

Spec == Init /\ [][Next]_vars

(* --- The properties ------------------------------------------------------------ *)
\* Your discarded work is never gone: for each path, the worktree still holds
\* your edit, or an undo entry L1 Git can read lists it and holds a copy of it.
UndoCanBringBack(p) ==
    /\ mem[Copy(p)] = "work"
    /\ p \in mem[Record]
    /\ mem[LogF] \in {"pending", "pushed", "undone"}

WorkIsNeverLost == \A p \in Paths : mem[Wt(p)] = "work" \/ UndoCanBringBack(p)

\* No file L1 Git placed reads empty while an entry lists it. check_files() takes
\* such a file for your newer edit and refuses the whole Undo, though the copies
\* are there.
UndoIsNeverBlocked ==
    mem[LogF] \in {"pending", "pushed", "undone"} =>
        \A p \in mem[Record] : mem[Wt(p)] # "empty"

=============================================================================
