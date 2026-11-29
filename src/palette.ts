import {
  availableActions,
  onRepository,
  shortcutLabel,
  titleOf,
} from "./actions";
import type { ActionContext, Commands } from "./actions";
import { distinctNames } from "./domain/repositoryNames";
import { normalizeSearch } from "./domain/search";
import type { FullRef, RepositoryRoot, Stash } from "./domain/repository";

type PaletteKind = "action" | "repository" | "branch" | "tag" | "stash";

export type PaletteItem = {
  id: string;
  kind: PaletteKind;
  title: string;
  detail?: string;
  /** Other names the search matches, ranked after the title. */
  aliases?: readonly string[];
  shortcut?: string;
  disabled?: boolean;
  run: () => void;
};

type NamedRef = { reference: FullRef; name: string };

export function paletteItems(
  context: ActionContext,
  commands: Commands,
  mac: boolean,
  repositories: readonly { root: RepositoryRoot; name: string }[],
  refs: {
    branches: readonly NamedRef[];
    tags: readonly NamedRef[];
    stashes: readonly Stash[];
  } | null,
): PaletteItem[] {
  const listed: PaletteItem[] = availableActions(context).map((action) => ({
    id: `action:${action.id}`,
    kind: "action",
    title: titleOf(action, context),
    detail: action.detail?.(context),
    shortcut: action.shortcut && shortcutLabel(action.shortcut, mac),
    run: () => action.run(commands),
  }));
  if (!onRepository(context)) return listed;
  if (context.push?.kind === "disabled")
    listed.push({
      id: "action:push",
      kind: "action",
      title: context.push.label,
      detail: context.push.title,
      disabled: true,
      run: () => {},
    });
  const suffixes = distinctNames(repositories);
  return [
    ...listed,
    ...repositories.map(
      (repository): PaletteItem => ({
        id: `repository:${repository.root}`,
        kind: "repository",
        title: suffixes.has(repository.root)
          ? `${repository.name} (${suffixes.get(repository.root)})`
          : repository.name,
        detail: repository.root,
        run: () => commands.openRepository(repository.root),
      }),
    ),
    ...(refs?.branches ?? []).map(
      (branch): PaletteItem => ({
        id: `branch:${branch.reference}`,
        kind: "branch",
        title: branch.name,
        run: () => commands.jumpToRef(branch.reference),
      }),
    ),
    ...(refs?.tags ?? []).map(
      (tag): PaletteItem => ({
        id: `tag:${tag.reference}`,
        kind: "tag",
        title: tag.name,
        run: () => commands.jumpToRef(tag.reference),
      }),
    ),
    ...(refs?.stashes ?? []).map(
      (stash): PaletteItem => ({
        id: `stash:${stash.name}`,
        kind: "stash",
        title: stash.message,
        detail: stash.name,
        aliases: [stash.name],
        run: () => commands.showStash(stash),
      }),
    ),
  ];
}

const WORD = /[\p{L}\p{N}]/u;
const PREFIX = 0;
const WORD_START = 1;
const SUBSTRING = 2;
const IN_ORDER = 3;

function rank(title: string, query: string): number | null {
  const text = normalizeSearch(title);
  let at = text.indexOf(query);
  if (at === 0) return PREFIX;
  if (at > 0) {
    for (; at > 0; at = text.indexOf(query, at + 1))
      if (!WORD.test(text.charAt(at - 1))) return WORD_START;
    return SUBSTRING;
  }
  let first = -1;
  let next = 0;
  for (const char of query) {
    const found = text.indexOf(char, next);
    if (found < 0) return null;
    if (first < 0) first = found;
    next = found + char.length;
  }
  return IN_ORDER + (next - first) / (text.length + 1);
}

const KIND_ORDER: Record<PaletteKind, number> = {
  action: 0,
  repository: 1,
  branch: 2,
  tag: 3,
  stash: 4,
};

export function filterPalette(
  items: readonly PaletteItem[],
  query: string,
): readonly PaletteItem[] {
  const needle = normalizeSearch(query.trim());
  if (needle === "") return items;
  const ranked: { item: PaletteItem; score: number; index: number }[] = [];
  items.forEach((item, index) => {
    const scores = [item.title, ...(item.aliases ?? [])].flatMap(
      (name, position) => {
        const score = rank(name, needle);
        return score === null ? [] : [score + position * 0.5];
      },
    );
    if (scores.length > 0)
      ranked.push({ item, score: Math.min(...scores), index });
  });
  ranked.sort(
    (left, right) =>
      left.score - right.score ||
      KIND_ORDER[left.item.kind] - KIND_ORDER[right.item.kind] ||
      left.index - right.index,
  );
  return ranked.map(({ item }) => item);
}
