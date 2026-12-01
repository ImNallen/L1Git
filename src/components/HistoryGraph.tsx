import type { ReactNode } from "react";
import type { GraphRow } from "../domain/graph";
import type { RowHighlight } from "../domain/highlight";
import type { Commit, Oid } from "../domain/repository";
import { useRowHeights } from "../textDensity";

export const color = (lane: number) => `var(--graph-lane-${(lane % 6) + 1})`;
const x = (lane: number) => 24 + lane * 24;
// Rows are separate SVGs at fractional offsets, so lane ends overlap the row edge to avoid antialiased seams.
const SEAM = 0.5;
const continuation = (height: number, from: number, to: number) => {
  const center = height / 2;
  return `M ${x(from)} ${-SEAM} V 0 C ${x(from)} ${center}, ${x(to)} ${center}, ${x(to)} ${height} V ${height + SEAM}`;
};
const QUARTER_CIRCLE = 0.5523;
// A cubic, not an arc: history motion interpolates every number in a path, and arc flags are discrete.
const parent = (height: number, from: number, to: number) => {
  const center = height / 2;
  const turn = Math.sign(to - from) * center;
  const handle = QUARTER_CIRCLE * center;
  return `M ${x(from)} ${center} H ${x(to) - turn} C ${x(to) - turn + Math.sign(turn) * handle} ${center}, ${x(to)} ${height - handle}, ${x(to)} ${height} V ${height + SEAM}`;
};
const useRowCenter = () => useRowHeights().commit / 2;
export const WORKTREE_DASH = "2 3";
export const NO_EDGES: RowHighlight = {
  incoming: false,
  parents: [],
  continuations: [],
};

export function GraphCell({
  row,
  width,
  known,
  lit,
  parentDash,
  children,
}: {
  row: GraphRow;
  width: number;
  known: ReadonlySet<Oid>;
  lit: RowHighlight | undefined;
  parentDash?: string;
  children: ReactNode;
}) {
  const height = useRowHeights().commit;
  const dim = (on: boolean | undefined) => (lit && !on ? "dim" : undefined);
  return (
    <svg
      className="graph-cell"
      width={width}
      height={height}
      aria-hidden="true"
    >
      {row.continuations.map((edge, index) => (
        <path
          key={`continue-${edge.from}`}
          data-graph-key={`continue:${edge.oid}`}
          data-graph-lane={edge.from}
          className={dim(lit?.continuations[index])}
          d={continuation(height, edge.from, edge.to)}
          color={color(edge.from)}
          stroke="currentColor"
        />
      ))}
      {row.incoming && (
        <path
          data-graph-key="incoming"
          data-graph-lane={row.lane}
          className={dim(lit?.incoming)}
          d={`M ${x(row.lane)} ${-SEAM} V ${height / 2}`}
          color={color(row.lane)}
          stroke="currentColor"
        />
      )}
      {row.parents.map((edge, index) => (
        <path
          key={edge.oid}
          data-graph-key={`parent:${edge.oid}`}
          data-graph-lane={edge.to}
          className={dim(lit?.parents[index])}
          d={parent(height, edge.from, edge.to)}
          color={color(edge.to)}
          stroke="currentColor"
          strokeDasharray={
            parentDash ?? (known.has(edge.oid) ? undefined : "3 3")
          }
        />
      ))}
      {children}
    </svg>
  );
}

export type Ring = "selected" | "compared" | null;

function RowRing({
  lane,
  radius,
  ring,
}: {
  lane: number;
  radius: number;
  ring: Ring;
}) {
  const center = useRowCenter();
  if (ring === null) return null;
  return (
    <circle
      data-graph-key="ring"
      className="graph-selection-ring"
      cx={x(lane)}
      cy={center}
      r={radius + 4}
      fill="none"
      stroke={color(lane)}
      strokeWidth={2}
      strokeDasharray={ring === "compared" ? "3 2" : undefined}
    />
  );
}

export function WorktreeNode({ lane, ring }: { lane: number; ring: Ring }) {
  const center = useRowCenter();
  return (
    <g className="graph-node">
      <RowRing lane={lane} radius={5} ring={ring} />
      <circle
        data-graph-key="node"
        cx={x(lane)}
        cy={center}
        r={5}
        fill="var(--canvas)"
        stroke={color(lane)}
        strokeWidth={2}
        strokeDasharray={WORKTREE_DASH}
      />
    </g>
  );
}

export function CommitNode({
  commit,
  lane,
  ring,
}: {
  commit: Commit;
  lane: number;
  ring: Ring;
}) {
  const center = useRowCenter();
  const merge = commit.parents.length > 1;
  const radius = merge ? 4 : 3;
  return (
    <g className="graph-node">
      <title>{`${commit.author} <${commit.email}>`}</title>
      <RowRing lane={lane} radius={radius} ring={ring} />
      <circle
        data-graph-key="node"
        cx={x(lane)}
        cy={center}
        r={radius}
        fill="var(--canvas)"
        stroke={color(lane)}
        strokeWidth={merge ? 2 : 1.5}
      />
    </g>
  );
}
