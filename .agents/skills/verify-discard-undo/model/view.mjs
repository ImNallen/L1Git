// Plain-language labels for reading DiscardUndo results with /statechart.
// If /statechart's view interface has changed, rewrite this file to match it;
// the words below are the part worth keeping.

const key = (kind, name) => JSON.stringify({ 1: kind, 2: name });
const file = (value) =>
  ({ work: "your edit", head: "HEAD's version", empty: "empty (data lost)" })[value] ?? value;
const entry = (value) =>
  ({
    none: "no undo entry",
    pending: "entry recorded, discard in progress",
    pushed: "Undo can bring it back",
    undone: "entry on the Redo side",
    dropped: "entry deleted",
    empty: "undo history unreadable",
  })[value] ?? value;

export const state = (v) => {
  const m = v.mem;
  return `a: ${file(m[key("wt", "a")])}, b: ${file(m[key("wt", "b")])}; ${entry(m[key("log", "E")])}`;
};

const words = {
  YouDiscard: "you click Discard on a and b",
  DiscardCopiesAFile: "L1 Git copies a file into the entry",
  DiscardWritesRecord: "L1 Git writes the entry's record",
  DiscardSavesPending: "L1 Git marks the entry pending",
  DiscardFsyncsCopies: "L1 Git flushes the copies to disk",
  DiscardFsyncsFolders: "L1 Git flushes the entry's folders to disk",
  DiscardPlacesAFile: "L1 Git replaces a file with HEAD's version",
  DiscardConfirms: "the discard finishes",
  DiscardRefusesAFile: "a file changed, so the discard stops",
  L1GitSettlesPending: "L1 Git starts again and keeps the pending entry",
  YouUndo: "you click Undo",
  UndoPlacesAFile: "Undo puts a file back",
  UndoFsyncsFolders: "Undo flushes the worktree's folders to disk",
  UndoSaves: "Undo finishes",
  YouRedo: "you click Redo",
  RedoSavesFirst: "Redo puts the entry back on the Undo side",
  RedoFsyncsFolders: "Redo flushes the entry's folders to disk",
  RedoPlacesAFile: "Redo replaces a file with HEAD's version again",
  RedoSaves: "Redo finishes",
  UndoStops: "a file changed, so Undo stops",
  RedoStops: "a file changed, so Redo stops",
  YouWriteSomethingElse: "you stage or commit something else",
  L1GitIsKilled: "L1 Git is killed",
  OsWritesBack: "the OS writes a change to disk",
  OsWritesBackData: "the OS writes a file's data to disk",
  PowerGoesOut: "the power goes out",
};

export const step = (action) => words[action] ?? action;

export const title = "Discard, Undo and Redo of files a and b";
