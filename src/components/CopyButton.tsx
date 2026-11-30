import { useCopy } from "./useCopy";
import { CopyGlyph } from "./CopyGlyph";

/** `what` is copied, such as a branch name. */
export function CopyButton({ text, what }: { text: string; what: string }) {
  const { copy, copyText } = useCopy();
  return (
    <>
      <button
        type="button"
        className={`icon-button copy-button ${copy}`}
        aria-label={`Copy ${what} ${text}`}
        title={
          copy === "copied"
            ? "Copied"
            : copy === "failed"
              ? "Could not copy"
              : `Copy ${text}`
        }
        onClick={() => void copyText(text)}
      >
        <CopyGlyph copied={copy === "copied"} size={14} />
      </button>
      <span className="visually-hidden" role="status">
        {copy === "copied"
          ? `Copied ${what}`
          : copy === "failed"
            ? "Could not copy"
            : ""}
      </span>
    </>
  );
}
