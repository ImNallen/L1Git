import type { Ref } from "react";
import { actions as actionRegistry, titleOf } from "../actions";
import type { ActionId } from "../actions";
import type { ComposedActions } from "./actionSlices";
import { ContextMenu } from "../components/ContextMenu";
import type { RepositorySnapshot } from "../domain/repository";
import type { Layout, ToolbarMenuKind } from "./useLayout";
import type { WorkspaceView } from "./workspaceView";

const menus: { kind: ToolbarMenuKind; label: string; actions: ActionId[] }[] = [
  { kind: "fetch", label: "Fetch", actions: ["fetch", "fetchAll"] },
  {
    kind: "pull",
    label: "Pull",
    actions: ["pullFastForwardIfPossible", "pullFastForwardOnly", "pullRebase"],
  },
  { kind: "push", label: "Push", actions: ["push"] },
  {
    kind: "branch",
    label: "Branch",
    actions: [
      "newBranch",
      "checkout",
      "mergeBranch",
      "rebaseBranch",
      "mergeUpstream",
      "createTag",
    ],
  },
  { kind: "stash", label: "Stash", actions: ["stashChanges"] },
  {
    kind: "more",
    label: "More",
    actions: [
      "undo",
      "redo",
      "fileHistory",
      "blame",
      "toggleSidebar",
      "openSettings",
    ],
  },
];

type GlyphKind = "fetch" | "pull" | "push";

const glyphs: Record<GlyphKind, { arrow: string; clip: number } | null> = {
  fetch: null,
  pull: { arrow: "M8 2V10M11 7L8 10L5 7", clip: 11 },
  push: { arrow: "M8 11V3M11 6L8 3L5 6", clip: 11.6 },
};

const isGlyph = (kind: ToolbarMenuKind): kind is GlyphKind => kind in glyphs;

function ToolbarGlyph({ kind }: { kind: GlyphKind }) {
  const glyph = glyphs[kind];
  return (
    <svg
      className={`toolbar-glyph ${kind}`}
      width="16"
      height="16"
      viewBox="0 0 16 16"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.3"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      {glyph ? (
        <>
          <svg width="16" height={glyph.clip} overflow="hidden">
            <path className="toolbar-glyph-arrow" d={glyph.arrow} />
          </svg>
          <path d="M3 12V14H13V12" />
        </>
      ) : (
        <path d="M13 5C12.6439 4.21635 12.0916 3.53789 11.3965 3.03028C10.7013 2.52268 9.8869 2.20313 9.03205 2.10255C8.1772 2.00198 7.31086 2.1238 6.51689 2.45621C5.72292 2.78863 5.02821 3.32038 4.5 4L2 6M6 6H2V2M3 11C3.35606 11.7837 3.90839 12.4621 4.60354 12.9697C5.29868 13.4773 6.11309 13.7969 6.96795 13.8974C7.8228 13.998 8.68914 13.8762 9.48311 13.5438C10.2771 13.2114 10.9718 12.6796 11.5 12L14 10M10 10H14V14" />
      )}
    </svg>
  );
}

export function Toolbar({
  actions,
  searchSlot,
  layout,
  shown,
  snapshot,
  running,
}: {
  actions: ComposedActions;
  searchSlot: Ref<HTMLDivElement>;
  layout: Pick<Layout, "toolbarMenu" | "setToolbarMenu">;
  shown: WorkspaceView["shown"];
  snapshot: RepositorySnapshot | null;
  running: ToolbarMenuKind | null;
}) {
  const { toolbarMenu: menu, setToolbarMenu: setMenu } = layout;
  const anchor = menu?.anchor.getBoundingClientRect();
  const opened = menus.find((each) => each.kind === menu?.kind);
  const close = (returnFocus: boolean) => {
    setMenu(null);
    if (returnFocus) menu?.anchor.focus();
  };
  return (
    <header
      aria-label={
        shown ? `${shown.name} repository actions` : "Workspace actions"
      }
      className="toolbar"
      data-tauri-drag-region
    >
      <div className="toolbar-actions">
        {shown &&
          menus.map(({ kind, label }) => (
            <div className="toolbar-action-group" key={kind}>
              {kind === "branch" && <span className="toolbar-separator" />}
              <button
                className={`button toolbar-action ${kind}`}
                disabled={!snapshot}
                aria-haspopup="menu"
                aria-expanded={menu?.kind === kind}
                aria-busy={running === kind || undefined}
                onClick={(event) =>
                  setMenu({ kind, anchor: event.currentTarget })
                }
              >
                {isGlyph(kind) ? (
                  <ToolbarGlyph kind={kind} />
                ) : (
                  <span
                    className={`workspace-action-icon ${kind}`}
                    aria-hidden="true"
                  />
                )}
                <span>{label}</span>
                <span className="workspace-disclosure" aria-hidden="true" />
              </button>
            </div>
          ))}
      </div>
      <div className="toolbar-search-slot" ref={searchSlot} />
      {menu && anchor && (
        <ContextMenu
          closeOnPointerLeave
          className="toolbar-menu"
          x={anchor.left}
          y={anchor.bottom + 6}
          label={`${opened?.label} actions`}
          onClose={({ returnFocus }) => close(returnFocus)}
        >
          {opened?.actions
            .map((id) => actionRegistry.find((action) => action.id === id))
            .map((action) => {
              if (!action) return null;
              const available = action.available(actions.context);
              const title = titleOf(action, actions.context);
              return (
                <button
                  key={action.id}
                  role="menuitem"
                  title={action.detail?.(actions.context) ?? title}
                  aria-disabled={!available}
                  onClick={() => {
                    if (!available) return;
                    close(true);
                    action.run(actions.commands);
                  }}
                >
                  <span className="toolbar-menu-label">{title}</span>
                </button>
              );
            })}
        </ContextMenu>
      )}
    </header>
  );
}
