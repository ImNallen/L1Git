#!/usr/bin/env node
// Checks that each function the model stands for still has the statements, in
// the order, that the model assumes. Usage: node anchors.mjs <repo root> <anchors.json>
import { readFileSync } from "node:fs";
import { join } from "node:path";

const [root, file] = process.argv.slice(2);
const anchors = JSON.parse(readFileSync(file, "utf8")).anchors;

// The body of `fn <name>` (first `{` after the signature to its matching `}`).
// Braces inside strings and chars are skipped so format!("{at}") does not count.
function body(source, name) {
  const found = [...source.matchAll(new RegExp(`\\bfn ${name}\\s*[<(]`, "g"))];
  if (found.length !== 1) return { error: `fn ${name} found ${found.length} times` };
  let at = source.indexOf("{", found[0].index);
  // Skip a where-clause or return type that has no brace; the first `{` opens the body.
  let depth = 0;
  for (let i = at; i < source.length; i++) {
    const c = source[i];
    if (c === '"') {
      for (i++; i < source.length && source[i] !== '"'; i++) if (source[i] === "\\") i++;
      continue;
    }
    if (c === "'" && source[i + 2] === "'") { i += 2; continue; }
    if (c === "/" && source[i + 1] === "/") { i = source.indexOf("\n", i); continue; }
    if (c === "{") depth++;
    if (c === "}" && --depth === 0) return { text: source.slice(at, i + 1) };
  }
  return { error: `fn ${name} has no closing brace` };
}

let bad = 0;
for (const anchor of anchors) {
  const source = readFileSync(join(root, anchor.file), "utf8");
  const found = body(source, anchor.fn);
  const where = `${anchor.file} fn ${anchor.fn}`;
  const problems = [];
  if (found.error) problems.push(found.error);
  else {
    let from = 0;
    for (const pattern of anchor.inOrder ?? []) {
      const match = new RegExp(pattern, "s").exec(found.text.slice(from));
      if (!match) {
        problems.push(`missing, or out of order: /${pattern}/`);
        break;
      }
      from += match.index + match[0].length;
    }
    for (const pattern of anchor.absent ?? [])
      if (new RegExp(pattern, "s").test(found.text)) problems.push(`now present: /${pattern}/`);
  }
  if (problems.length === 0) {
    console.log(`ok    ${anchor.id}`);
    continue;
  }
  bad = 1;
  console.log(`DIFF  ${anchor.id}: ${where}`);
  for (const problem of problems) console.log(`      ${problem}`);
  console.log(`      model: ${anchor.model}`);
  if (anchor.ifChanged) console.log(`      if this changed on purpose: ${anchor.ifChanged}`);
}
process.exit(bad);
