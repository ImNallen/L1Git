import { useState } from "react";
import type { ReactNode } from "react";
import { columnLayout } from "../historyColumns";
import type { ColumnId } from "../historyColumns";
import { useSlow } from "../slow";
import { WorkspaceIcon } from "./WorkspaceIcon";

export function WhenSlow({ children }: { children: ReactNode }) {
  const [wait, setWait] = useState<"loading" | "slow">("loading");
  useSlow(wait === "loading" ? wait : null, setWait, (): "slow" => "slow");
  return wait === "slow" && children;
}

/** The bars tell it to the eye; this tells it to a screen reader. */
export function ReadingStatus({ what }: { what: string }) {
  return (
    <p className="visually-hidden" role="status">
      Reading {what}…
    </p>
  );
}

/** What a row is about, like its subject or file name, is `strong`. */
function Bar({ width, strong }: { width: number; strong?: boolean }) {
  return <i className={strong ? "bar strong" : "bar"} style={{ width }} />;
}

const SUBJECTS = [
  250, 396, 290, 340, 228, 290, 396, 172, 340, 290, 228, 340, 396, 290, 172,
  340, 228, 290,
];
const COLUMN_BARS: Record<ColumnId, number[]> = {
  author: [70],
  date: [16],
  sha: [52],
  changes: [14, 14],
};

export function HistoryHeadings({
  columns,
}: {
  columns: ReturnType<typeof columnLayout>["columns"];
}) {
  return (
    <>
      <th role="columnheader" scope="col">
        Graph
      </th>
      <th role="columnheader" scope="col">
        Commit
      </th>
      {columns.map((column) => (
        <th
          key={column.id}
          role="columnheader"
          scope="col"
          className={column.id === "changes" ? "changes-header" : undefined}
        >
          {column.label}
        </th>
      ))}
    </>
  );
}

export function HistorySkeleton({
  name,
  columns: visible,
}: {
  name: string;
  columns: ReadonlySet<ColumnId>;
}) {
  const { columns, template, minWidth } = columnLayout(80, visible, 7);
  const style = { gridTemplateColumns: template };
  return (
    <div className="history-skeleton skeleton">
      <div className="history-title">
        <h2 className="history-heading">{name} commits</h2>
        <ReadingStatus what="history" />
      </div>
      <div className="history-scroll">
        <table
          className="history-table"
          style={{ minWidth: minWidth + 48 }}
          aria-hidden="true"
        >
          <thead>
            <tr style={style}>
              <HistoryHeadings columns={columns} />
            </tr>
          </thead>
          <tbody className="bars fading">
            {SUBJECTS.map((subject, row) => (
              <tr key={row} style={style}>
                <td className="graph-column" />
                <td className="message-cell">
                  {row === 0 && <i className="bar ref" />}
                  <Bar width={subject} strong />
                </td>
                {columns.map(({ id }) => (
                  <td key={id}>
                    {COLUMN_BARS[id].map((width, index) => (
                      <Bar key={index} width={width} />
                    ))}
                  </td>
                ))}
              </tr>
            ))}
          </tbody>
        </table>
      </div>
    </div>
  );
}

export function MessageSkeleton() {
  return (
    <div className="message-skeleton bars" aria-hidden="true">
      {["97%", "89%", "51%"].map((width) => (
        <i key={width} className="bar" style={{ width }} />
      ))}
    </div>
  );
}

const FILES = [96, 126, 72, 96, 126, 96];

export function FileRowsSkeleton() {
  return (
    <div className="file-rows-skeleton bars fading" aria-hidden="true">
      <div>
        <i className="bar disclosure" />
        <i className="bar icon" />
        <Bar width={70} />
        <Bar width={6} />
      </div>
      {FILES.map((width, row) => (
        <div key={row} className="file">
          <i className="bar icon" />
          <Bar width={width} strong />
          <Bar width={10} />
        </div>
      ))}
    </div>
  );
}

export function ChangedFilesSkeleton() {
  return (
    <>
      <div className="changed-files-filter" aria-hidden="true">
        <WorkspaceIcon name="Search" />
        <input disabled placeholder="Filter changed files…" />
      </div>
      <FileRowsSkeleton />
    </>
  );
}

/** A commit of which not even the subject is known. */
export function CommitSkeleton() {
  return (
    <div className="inspector-content commit-details commit-skeleton skeleton">
      <ReadingStatus what="commit" />
      <div className="commit-information" aria-hidden="true">
        <div className="sha-chip bars">
          <Bar width={52} />
        </div>
        <div className="commit-message-section">
          <h2 className="bars">
            <i className="bar strong" style={{ width: "95%" }} />
            <i className="bar strong" style={{ width: "59%" }} />
          </h2>
          <MessageSkeleton />
        </div>
        <div className="inspector-refs bars">
          {[56, 84].map((width) => (
            <span key={width} className="ref-badge">
              <i className="bar icon strong" />
              <Bar width={width} strong />
            </span>
          ))}
        </div>
        <dl className="commit-metadata">
          <div className="meta-row">
            <dd className="bars">
              <i className="bar avatar strong" />
              <span className="meta-lines">
                <Bar width={86} strong />
                <Bar width={124} />
              </span>
            </dd>
          </div>
          <div className="meta-row">
            <dt>Committed</dt>
            <dd className="bars">
              <Bar width={104} />
            </dd>
          </div>
          <div className="meta-row">
            <dt>Parent</dt>
            <dd className="bars">
              <Bar width={48} />
            </dd>
          </div>
        </dl>
      </div>
      <section className="changed-files-section" aria-hidden="true">
        <div className="changed-files-heading">
          <span className="changed-files-title">Changed files</span>
        </div>
        <div className="changed-files">
          <ChangedFilesSkeleton />
        </div>
      </section>
    </div>
  );
}

type CodeLine = { indent: number; width: number };
const CODE: CodeLine[] = [
  { indent: 0, width: 188 },
  { indent: 1, width: 372 },
  { indent: 1, width: 236 },
  { indent: 2, width: 318 },
  { indent: 2, width: 128 },
  { indent: 1, width: 236 },
  { indent: 0, width: 0 },
  { indent: 1, width: 372 },
  { indent: 2, width: 318 },
  { indent: 2, width: 128 },
  { indent: 1, width: 236 },
  { indent: 0, width: 188 },
  { indent: 0, width: 0 },
];
const LINES = Array.from({ length: 26 }, (_, line) => CODE[line % CODE.length]);

function CodeSkeleton({ lines }: { lines: typeof LINES }) {
  return lines.map((line, index) => (
    <div key={index} className="code-line">
      <Bar width={20} />
      {line && line.width > 0 && (
        <i
          className="bar strong"
          style={{ width: line.width, marginLeft: `${line.indent * 2}ch` }}
        />
      )}
    </div>
  ));
}

export function DiffSkeleton({ what }: { what: string }) {
  return (
    <div className="code-skeleton skeleton">
      <ReadingStatus what={what} />
      <div className="bars fading" aria-hidden="true">
        <div className="code-hunk">
          <Bar width={132} />
        </div>
        <CodeSkeleton lines={LINES} />
      </div>
    </div>
  );
}

const REVISIONS = [
  { subject: 330, author: 70 },
  { subject: 388, author: 58 },
  { subject: 330, author: 70 },
  { subject: 246, author: 48 },
];

export function FileHistorySkeleton() {
  return (
    <div className="file-history skeleton">
      <div className="file-history-list bars" aria-hidden="true">
        {Array.from({ length: 5 }, () => REVISIONS)
          .flat()
          .map(({ subject, author }, row) => (
            <div key={row} className="file-revision">
              <Bar width={46} />
              <span className="file-revision-subject">
                <Bar width={subject} strong />
              </span>
              <Bar width={author} />
              <Bar width={68} />
            </div>
          ))}
      </div>
      <DiffSkeleton what="this file's history" />
    </div>
  );
}

/** How many lines each commit in the blame has. */
const BLAMED = [4, 3, 6, 2, 5, 4];

export function BlameSkeleton() {
  return (
    <div className="code-skeleton blame-skeleton skeleton">
      <ReadingStatus what="this file's blame" />
      <div className="bars fading" aria-hidden="true">
        {BLAMED.map((count, entry) => {
          const from = BLAMED.slice(0, entry).reduce((sum, n) => sum + n, 0);
          return (
            <div key={entry}>
              <div className="blame-entry">
                <Bar width={72} strong />
                <Bar width={54} />
                <Bar width={46} />
                <Bar width={entry % 2 === 0 ? 260 : 170} />
              </div>
              <CodeSkeleton lines={LINES.slice(from, from + count)} />
            </div>
          );
        })}
      </div>
    </div>
  );
}
