import { WorkspaceIcon } from "./WorkspaceIcon";

export function CopyGlyph({ copied, size }: { copied: boolean; size: number }) {
  return (
    <span className="copy-glyph" data-copied={copied} aria-hidden="true">
      <WorkspaceIcon name="Copy" />
      <svg
        className="copy-glyph-check"
        width={size}
        height={size}
        viewBox="0 0 24 24"
        fill="none"
        stroke="currentColor"
        strokeWidth="2"
        strokeLinecap="round"
        strokeLinejoin="round"
      >
        <path d="M4 12l5 5L20 6" pathLength={1} />
      </svg>
    </span>
  );
}
