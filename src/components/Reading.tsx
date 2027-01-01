import { useState } from "react";
import type { ReactNode } from "react";
import { useSlow } from "../slow";

export function WhenSlow({ children }: { children: ReactNode }) {
  const [wait, setWait] = useState<"loading" | "slow">("loading");
  useSlow(wait === "loading" ? wait : null, setWait, (): "slow" => "slow");
  return wait === "slow" && children;
}

export function Reading({ what }: { what: string }) {
  return (
    <div className="reading">
      <p role="status">Reading {what}…</p>
      <div className="reading-rows" aria-hidden="true">
        {[46, 62, 38, 55, 70, 42, 58, 35].map((width, index) => (
          <span key={index} style={{ width: `${width}%` }} />
        ))}
      </div>
    </div>
  );
}
