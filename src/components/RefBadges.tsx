import { useEffect, useState } from "react";
import type { CSSProperties } from "react";
import { createPortal } from "react-dom";
import {
  CircleCheck,
  Cloud,
  FolderGit2,
  GitBranch,
  GitCommitHorizontal,
  Tag,
} from "lucide-react";
import type { LucideIcon } from "lucide-react";
import type { RefLabel } from "../domain/refs";
import { color } from "./HistoryGraph";

function labelName(label: RefLabel): string {
  return label.kind === "head" ? "HEAD" : label.name;
}

function badge(label: RefLabel): { Icon: LucideIcon; title: string } {
  switch (label.kind) {
    case "local":
      return {
        Icon: label.head ? CircleCheck : GitBranch,
        title: label.reference,
      };
    case "remote":
      return { Icon: Cloud, title: label.reference };
    case "tag":
      return { Icon: Tag, title: label.reference };
    case "worktree":
      return { Icon: FolderGit2, title: `Detached worktree at ${label.root}` };
    case "head":
      return { Icon: GitCommitHorizontal, title: "Detached HEAD" };
    default: {
      const exhaustive: never = label;
      return exhaustive;
    }
  }
}

export function RefBadge({
  label,
  lane,
}: {
  label: RefLabel;
  lane: number | null;
}) {
  const { Icon, title } = badge(label);
  return (
    <span
      className={`ref-badge ${label.kind}${lane === null ? " off-graph" : ""}`}
      style={
        lane === null
          ? undefined
          : ({
              color: color(lane),
              "--badge-lane": color(lane),
            } as CSSProperties)
      }
      title={title}
    >
      <Icon size={11} />
      <span className="ref-name">{labelName(label)}</span>
      {label.kind === "local" && label.worktree !== null && (
        <span
          className="ref-worktree"
          title={`Checked out in ${label.worktree}`}
        >
          <FolderGit2 size={10} />
        </span>
      )}
    </span>
  );
}

export function MoreRefs({
  labels,
  lane,
}: {
  labels: RefLabel[];
  lane: number;
}) {
  const [anchor, setAnchor] = useState<DOMRect | null>(null);
  useEffect(() => {
    if (!anchor) return;
    const close = () => setAnchor(null);
    window.addEventListener("scroll", close, { capture: true, once: true });
    return () => window.removeEventListener("scroll", close, { capture: true });
  }, [anchor]);
  const open = (event: { currentTarget: HTMLElement }) =>
    setAnchor(event.currentTarget.getBoundingClientRect());
  return (
    <>
      <span
        className="ref-badge more-refs"
        style={
          { color: color(lane), "--badge-lane": color(lane) } as CSSProperties
        }
        aria-label={`${labels.length} more: ${labels.map(labelName).join(", ")}`}
        onMouseEnter={open}
        onMouseLeave={() => setAnchor(null)}
      >
        +{labels.length}
      </span>
      {anchor &&
        createPortal(
          <div
            className="more-refs-popover"
            role="tooltip"
            style={{ top: anchor.bottom + 4, left: anchor.left }}
          >
            {labels.map((label, index) => (
              <RefBadge key={index} label={label} lane={lane} />
            ))}
          </div>,
          document.body,
        )}
    </>
  );
}
