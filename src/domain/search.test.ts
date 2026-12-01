import { describe, expect, it } from "vitest";
import { oidSchema } from "./repository";
import type { HistoryMatch, Oid } from "./repository";
import { matchCount, nextMatch, normalizeSearch, shownMatches } from "./search";
import type { HistorySearch } from "./search";

const themes = oidSchema.parse("3de65dea1c4b7e0f9a2d8c6b5e4f3a2b1c0d9e8f");
const selection = oidSchema.parse("7729f2901ab3c4d5e6f708192a3b4c5d6e7f8091");
const editor = oidSchema.parse("2c5082310fedcba98765432100112233445566ff");
const cafe = oidSchema.parse("9a0b1c2d3e4f5a6b7c8d9e0f1a2b3c4d5e6f7a8b");

const at = (oid: Oid, position: number): HistoryMatch => ({ oid, position });
const found = (matches: HistoryMatch[], more = false): HistorySearch => ({
  kind: "found",
  matches,
  more,
});

describe("search text", () => {
  it("folds case and composes accents", () => {
    expect(normalizeSearch("Café")).toBe("café");
    expect(normalizeSearch("RENÉE")).toBe("renée");
  });
});

describe("history search count", () => {
  const two = found([at(themes, 0), at(editor, 2)]);

  it("reads n of m when the selected commit is a match", () => {
    expect(matchCount(two, themes)).toBe("1 of 2");
    expect(matchCount(two, editor)).toBe("2 of 2");
  });

  it("reads the total when the selected commit is not a match", () => {
    expect(matchCount(two, selection)).toBe("2 matches");
    expect(matchCount(two, null)).toBe("2 matches");
    expect(matchCount(found([at(selection, 1)]), cafe)).toBe("1 match");
  });

  it("says no matches, searching, and nothing without a query", () => {
    expect(matchCount(found([]), themes)).toBe("No matches");
    expect(matchCount({ kind: "searching" }, themes)).toBe("Searching…");
    expect(matchCount({ kind: "idle" }, themes)).toBe("");
  });

  it("marks a count the search cut off", () => {
    const many = Array.from({ length: 10_000 }, (_, index) =>
      at(oidSchema.parse(index.toString(16).padStart(40, "0")), index),
    );
    expect(matchCount(found(many, true), null)).toBe(
      `${(10_000).toLocaleString()}+ matches`,
    );
    expect(matchCount(found(many, true), many[999]!.oid)).toBe(
      `${(1000).toLocaleString()} of ${(10_000).toLocaleString()}+`,
    );
    expect(matchCount(found(many.slice(0, 1), true), null)).toBe("1+ matches");
  });
});

describe("history search steps", () => {
  const matches = [at(themes, 0), at(editor, 2), at(cafe, 5_000)];

  it("starts from the top or the bottom with no selection", () => {
    expect(nextMatch(matches, null, 1)).toBe(matches[0]);
    expect(nextMatch(matches, null, -1)).toBe(matches[2]);
  });

  it("steps from a selected match to the next and previous, wrapping", () => {
    expect(nextMatch(matches, 0, 1)).toBe(matches[1]);
    expect(nextMatch(matches, 2, 1)).toBe(matches[2]);
    expect(nextMatch(matches, 5_000, 1)).toBe(matches[0]);
    expect(nextMatch(matches, 0, -1)).toBe(matches[2]);
  });

  it("steps from where a selected commit that is not a match sits", () => {
    expect(nextMatch(matches, 1, 1)).toBe(matches[1]);
    expect(nextMatch(matches, 1, -1)).toBe(matches[0]);
    expect(nextMatch(matches, 9_000, 1)).toBe(matches[0]);
  });

  it("returns the only match again, and nothing without matches", () => {
    expect(nextMatch([at(editor, 2)], 2, 1)).toEqual(at(editor, 2));
    expect(nextMatch([], 2, 1)).toBeNull();
  });
});

describe("shown matches", () => {
  it("drops loaded matches the branch filter hides and keeps unloaded ones", () => {
    const loaded = new Map([
      [themes, 0],
      [selection, 1],
      [editor, 2],
    ]);
    const visible = new Set([themes, selection]);
    expect(
      shownMatches(
        [at(themes, 0), at(editor, 2), at(cafe, 5_000)],
        loaded,
        visible,
      ),
    ).toEqual([at(themes, 0), at(cafe, 5_000)]);
  });
});
