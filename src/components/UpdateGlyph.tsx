import { useLayoutEffect, useRef } from "react";
import { animate } from "../motion";

type UpdateGlyphKind =
  | "available"
  | "downloading"
  | "downloaded"
  | "installing";

const ring =
  "M16.6 0.75H26A5.25 5.25 0 0 1 31.25 6V26A5.25 5.25 0 0 1 26 31.25H6A5.25 5.25 0 0 1 0.75 26V6A5.25 5.25 0 0 1 6 0.75H16";

export function UpdateGlyph({
  kind,
  progress,
}: {
  kind: UpdateGlyphKind;
  progress: number | null;
}) {
  const dot = useRef<SVGCircleElement>(null);
  const mountedAs = useRef(kind);
  useLayoutEffect(() => {
    if (mountedAs.current !== "available" || !dot.current) return;
    animate(
      dot.current,
      [{ transform: "scale(0)" }, { transform: "scale(1)" }],
      240,
      {
        easing: "cubic-bezier(0.34,1.56,0.64,1)",
      },
    );
  }, []);
  return (
    <svg
      className="update-glyph"
      data-state={kind}
      width="32"
      height="32"
      viewBox="0 0 32 32"
      fill="none"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      <rect className="update-glyph-tile" width="32" height="32" rx="6" />
      <g className="update-glyph-download" strokeWidth="1.40625">
        <svg
          y="6"
          width="32"
          height="12.3"
          viewBox="0 6 32 12.3"
          overflow="hidden"
        >
          <path
            className="update-glyph-arrow"
            data-loop={kind === "downloading" && progress === null}
            d="M16 9.8125V17.6875M19.15 14.65L16 17.6875L12.85 14.65"
          />
        </svg>
        <path d="M10.375 18.25V21.0625H21.625V18.25" />
      </g>
      <g className="update-glyph-install" strokeWidth="1.40625">
        <path
          className="update-glyph-arc"
          d="M10.6 14.0875C11.0956 13.0032 11.9229 12.1044 12.9625 11.5209C14.0021 10.9373 15.2002 10.6991 16.384 10.8407C17.5677 10.9823 18.6759 11.4963 19.5485 12.3086C20.4211 13.1209 21.0131 14.1894 21.239 15.36C21.4649 16.5306 21.3131 17.7427 20.8053 18.8214C20.2976 19.9 19.4603 20.7895 18.4143 21.3614C17.3682 21.9333 16.1675 22.1581 14.9854 22.0032C13.8033 21.8484 12.701 21.322 11.8375 20.5M14.3125 14.0875H10.6V10.375"
        />
        <path
          className="update-glyph-check"
          pathLength={1}
          d="M13.975 17.2375L15.55 18.8125L18.5875 15.4375"
        />
      </g>
      {kind === "downloading" && progress !== null && (
        <g className="update-glyph-ring" strokeWidth="1.5">
          <path className="update-glyph-ring-track" d={ring} />
          <path
            className="update-glyph-ring-fill"
            pathLength={1}
            style={{ strokeDashoffset: 1 - progress }}
            d={ring}
          />
        </g>
      )}
      <circle ref={dot} className="update-glyph-dot" cx="26" cy="8" r="3.5" />
    </svg>
  );
}
