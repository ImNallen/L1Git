import type { ReactNode } from "react";
import type { ListSide } from "../domain/worktree";

export function MetaRow({
  label,
  showLabel = false,
  avatar = false,
  icon,
  children,
}: {
  label: ReactNode;
  showLabel?: boolean;
  avatar?: boolean;
  icon: ReactNode;
  children: ReactNode;
}) {
  return (
    <div className="meta-row">
      <dt className={showLabel ? undefined : "visually-hidden"}>{label}</dt>
      <dd>
        <span
          className={avatar ? "meta-icon avatar" : "meta-icon"}
          aria-hidden="true"
        >
          {icon}
        </span>
        <span className="meta-lines">{children}</span>
      </dd>
    </div>
  );
}

export type OpenedFile = { path: string; side: ListSide | null };
