import { useEffect, useId, useRef, useState } from "react";
import { GitBranch, X } from "lucide-react";
import { inProgress } from "../domain/inProgress";
import type { MergeState, RebaseProgress, RebaseReview } from "../domain/merge";
import { shortBranch, shortRef } from "../domain/refs";
import { problemFrom } from "../domain/repository";
import type {
  FullRef,
  Head,
  Problem,
  RebaseOf,
  RepositoryRoot,
} from "../domain/repository";
import type { Write } from "../domain/operations";
import { useDraftImpact } from "../draftProtection";
import * as repositories from "../repositories";
import { useRead } from "../useRead";
import type { Read } from "../useRead";
import type { Outcome, ReplayAbortOutcome } from "../useWrites";
import { commitOutput } from "./CommitBox";
import { OperationStrip } from "./OperationStrip";

type Notice = { message: string; error: boolean };

/** What Git printed when it stopped on a step, keyed by the step it stopped on. */
type Stop = { step: string; message: string; output: string };

const ofProgress = ({
  branch,
  onto,
  origHead,
  step,
}: RebaseProgress): RebaseOf => ({ branch, onto, origHead, step });

/**
 * A rebase Git holds stopped on a step: Continue rebase, Skip commit when the
 * result matches HEAD, and Abort rebase. Only the request that ends the rebase
 * lands in Undo, as one entry for all of it. `review` opens the review of a
 * rebase onto that branch, which starts one.
 */
export function RebasePanel({
  root,
  read,
  busy,
  write,
  abort,
  dismiss,
  review,
  onCloseReview,
  onInspect,
}: {
  root: RepositoryRoot;
  read: Read<MergeState>;
  busy: boolean;
  write: (worktree: RepositoryRoot, write: Write) => Promise<Outcome>;
  abort: (
    worktree: RepositoryRoot,
    of: RebaseOf,
    head: Head,
  ) => Promise<ReplayAbortOutcome>;
  /** Clears the write notice for a failure the review dialog answers itself. */
  dismiss: () => void;
  review: FullRef | null;
  onCloseReview: () => void;
  onInspect: () => void;
}) {
  const [notice, setNotice] = useState<Notice | null>(null);
  const [stop, setStop] = useState<Stop | null>(null);
  const [refusal, setRefusal] = useState<Problem | null>(null);
  const progress =
    read.kind === "ready" && read.value.kind === "rebase"
      ? read.value.progress
      : null;
  const shown =
    progress && read.kind === "ready" ? inProgress(read.value) : null;
  async function proceed(progress: RebaseProgress, request: Write) {
    setNotice(null);
    setStop(null);
    setRefusal(null);
    const outcome = await write(root, request);
    if (outcome.kind === "failed" && outcome.problem.kind === "rebaseStopped") {
      setStop({
        step: progress.step,
        message: outcome.problem.message,
        output: outcome.problem.output,
      });
    } else if (
      outcome.kind === "failed" &&
      (outcome.problem.kind === "hookFailed" ||
        outcome.problem.kind === "missingIdentity")
    )
      setRefusal(outcome.problem);
  }
  /** The undo entry's label, which holds the whole rebase. */
  const label =
    shown?.kind === "running" && shown.rebase
      ? `Rebase ${shown.rebase.branch} onto ${shown.rebase.onto}`
      : undefined;
  return (
    <>
      {progress && shown?.kind === "running" && (
        <OperationStrip
          key={shown.key}
          shown={shown}
          busy={busy}
          onInspect={onInspect}
          onFinish={async () => {
            if (progress.tree === null) return;
            await proceed(progress, {
              operation: {
                kind: "continueRebase",
                of: ofProgress(progress),
                staged: progress.staged,
                tree: progress.tree,
              },
              expect: { head: progress.head },
              label,
            });
          }}
          onSkip={() =>
            proceed(progress, {
              operation: {
                kind: "skipRebase",
                of: ofProgress(progress),
                staged: progress.staged,
              },
              expect: { head: progress.head },
              label,
            })
          }
          onAbort={async () => {
            setNotice(null);
            setStop(null);
            setRefusal(null);
            let result: ReplayAbortOutcome;
            try {
              result = await abort(root, ofProgress(progress), progress.head);
            } catch (error) {
              result = { kind: "failed", problem: problemFrom(error) };
            }
            setNotice(
              result.kind === "aborted"
                ? {
                    message:
                      "Rebase aborted. The branch is back where it was, its resolution Undo is closed, and earlier history is available again.",
                    error: false,
                  }
                : {
                    message:
                      result.kind === "failed"
                        ? result.problem.message
                        : "Wait for the current operation to finish.",
                    error: true,
                  },
            );
            return result.kind === "aborted";
          }}
        >
          {((stop && stop.step === progress.step && stop.output !== "") ||
            refusal) && (
            <div className="operation-detail">
              {stop && stop.step === progress.step && stop.output !== "" && (
                <div className="error-message commit-problem" role="alert">
                  <p>{stop.message}</p>
                  <pre className="problem-detail">{stop.output}</pre>
                </div>
              )}
              {refusal && commitOutput(refusal)}
            </div>
          )}
        </OperationStrip>
      )}
      {review && (
        <RebaseReviewDialog
          key={JSON.stringify([root, review])}
          root={root}
          onto={review}
          busy={busy}
          write={(request) => {
            setNotice(null);
            setStop(null);
            setRefusal(null);
            return write(root, request);
          }}
          dismiss={dismiss}
          onClose={onCloseReview}
        />
      )}
      {notice && (notice.error || !progress) && (
        <section className="merge-controls" aria-label="Rebase">
          <div
            role={notice.error ? "alert" : "status"}
            className={notice.error ? "error-message" : "muted"}
          >
            {notice.message}
          </div>
        </section>
      )}
    </>
  );
}

function RebaseReviewDialog({
  root,
  onto,
  busy,
  write,
  dismiss,
  onClose,
}: {
  root: RepositoryRoot;
  onto: FullRef;
  busy: boolean;
  write: (write: Write) => Promise<Outcome>;
  dismiss: () => void;
  onClose: () => void;
}) {
  const [review, refresh] = useRead(JSON.stringify([root, onto]), () =>
    repositories.rebaseReview(root, onto),
  );
  const [refusal, setRefusal] = useState<string | null>(null);
  const { frozen } = useDraftImpact();
  const dialog = useRef<HTMLDialogElement>(null);
  const cancel = useRef<HTMLButtonElement>(null);
  const title = useId();
  const shown = review.kind === "ready" ? review.value : null;
  useEffect(() => {
    dialog.current?.showModal();
    cancel.current?.focus();
  }, []);
  function leave() {
    dialog.current?.close();
    onClose();
  }
  function close() {
    if (!busy) leave();
  }
  async function confirm() {
    if (!shown || busy || frozen) return;
    setRefusal(null);
    const outcome = await write({
      operation: {
        kind: "rebase",
        branch: shown.branch.reference,
        onto: { kind: "branch", ...shown.onto },
      },
      expect: { head: { kind: "attached", ...shown.branch } },
    });
    if (outcome.kind === "busy")
      setRefusal("Wait for the current operation to finish.");
    // A stop opens the rebase panel, and a clean rebase the notice with Undo.
    else if (
      outcome.kind === "applied" ||
      outcome.problem.kind === "rebaseStopped" ||
      outcome.problem.kind === "raced" ||
      outcome.problem.kind === "afterHookFailed"
    )
      leave();
    else {
      dismiss();
      setRefusal(outcome.problem.message);
      refresh();
    }
  }
  return (
    <dialog
      ref={dialog}
      className="add-dialog merge-dialog"
      aria-labelledby={title}
      onCancel={(event) => {
        event.preventDefault();
        close();
      }}
    >
      <div className="dialog-title">
        <GitBranch size={20} />
        <button
          type="button"
          className="icon-button"
          aria-label="Close rebase review"
          disabled={busy}
          onClick={close}
        >
          <X size={17} />
        </button>
      </div>
      <h1 id={title}>Rebase onto {shortRef(onto)}</h1>
      {review.kind === "loading" && <p>Reading both branches…</p>}
      {review.kind === "error" && <p role="alert">{review.error.message}</p>}
      {refusal &&
        refusal !== (review.kind === "error" && review.error.message) && (
          <p role="alert">{refusal}</p>
        )}
      {shown && (
        <>
          <dl className="merge-pair">
            <dt>Branch</dt>
            <dd>
              {shown.branch.reference}
              <code>{shown.branch.oid}</code>
            </dd>
            <dt>Onto</dt>
            <dd>
              {shown.onto.reference}
              <code>{shown.onto.oid}</code>
            </dd>
          </dl>
          <p>{replayed(shown)}</p>
          <p>{predicted(shown)}</p>
          {shown.published && (
            <p>
              {shortBranch(shown.branch.reference)} is already pushed. After the
              rebase, pushing it replaces those commits on its upstream.
            </p>
          )}
        </>
      )}
      <div className="dialog-actions">
        <button
          ref={cancel}
          type="button"
          className="button secondary"
          disabled={busy}
          onClick={close}
        >
          Cancel
        </button>
        <button
          type="button"
          className="button primary"
          disabled={busy || frozen || !shown}
          onClick={() => void confirm()}
        >
          Rebase
        </button>
      </div>
    </dialog>
  );
}

function replayed({ branch, onto, commits }: RebaseReview): string {
  const name = shortBranch(branch.reference);
  const target = shortRef(onto.reference);
  return commits === 0
    ? `${name} has no commits of its own, so it moves to ${target}.`
    : `Replays ${commits === 1 ? "1 commit" : `${commits.toLocaleString()} commits`} of ${name} onto ${target}, one at a time.`;
}

function predicted({ branch, prediction }: RebaseReview): string {
  if (prediction === null)
    return "L1 Git cannot predict which paths will conflict.";
  switch (prediction.kind) {
    case "clean":
      return `Applies cleanly. Undo puts ${shortBranch(branch.reference)} back where it was.`;
    case "conflict":
      return `Will conflict in: ${prediction.paths.join(", ")}. Git stops on each conflicting commit, and you resolve it in the app, then continue or abort.`;
  }
}
