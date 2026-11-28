import assert from "node:assert/strict";
import { existsSync, readdirSync, readFileSync } from "node:fs";
import test from "node:test";

const workflows = new URL("../.github/workflows/", import.meta.url);

// Release tooling checks out only scripts/, so the workflows are absent there.
test(
  "every external action is pinned to a commit with its release tag",
  { skip: !existsSync(workflows) },
  () => {
    const unpinned = readdirSync(workflows)
      .filter((name) => name.endsWith(".yml"))
      .flatMap((name) =>
        readFileSync(new URL(name, workflows), "utf8")
          .split("\n")
          .map((line, index) => ({ name, line: index + 1, text: line.trim() }))
          .filter(({ text }) => /^(- )?uses: (?!\.\/)/.test(text))
          .filter(({ text }) => !/@[0-9a-f]{40} # \S+$/.test(text)),
      );
    assert.deepEqual(unpinned, []);
  },
);
