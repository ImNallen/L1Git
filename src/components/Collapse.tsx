import { useEffect, useState } from "react";
import { motionAllowed } from "../motion";
import type { CSSProperties, ReactNode } from "react";

export function Collapse({
  open,
  children,
  className = "",
  style,
}: {
  open: boolean;
  children: ReactNode;
  className?: string;
  style?: CSSProperties;
}) {
  const [retained, setRetained] = useState(open);
  useEffect(() => {
    if (open) {
      setRetained(true);
      return;
    }
    const timer = window.setTimeout(
      () => setRetained(false),
      motionAllowed() ? 220 : 0,
    );
    return () => window.clearTimeout(timer);
  }, [open]);
  return (
    <div
      className={`motion-collapse ${className}`}
      style={style}
      data-open={open}
      inert={!open}
      aria-hidden={!open}
    >
      <div>{(open || retained) && children}</div>
    </div>
  );
}
