import { useId, useRef, useState } from "react";
import { LoaderCircle, Server } from "lucide-react";
import { DialogHeader, useModalDialog } from "./Dialog";

/** Asks Rust to add a GitHub Enterprise Server, and shows why it refused. */
export function AddServerDialog({
  onAdd,
  onClose,
}: {
  /** Null once the server is in Hosts, else why it isn't. */
  onAdd: (url: string, clientId: string | null) => Promise<string | null>;
  onClose: () => void;
}) {
  const titleId = useId();
  const errorId = useId();
  const urlInput = useRef<HTMLInputElement>(null);
  const { ref, close, onCancel } = useModalDialog(onClose, () =>
    urlInput.current?.focus(),
  );
  const [url, setUrl] = useState("");
  const [clientId, setClientId] = useState("");
  const [adding, setAdding] = useState(false);
  const [problem, setProblem] = useState<string | null>(null);

  async function add() {
    if (adding || url.trim() === "") return;
    setAdding(true);
    const refused = await onAdd(url.trim(), clientId.trim() || null);
    setAdding(false);
    if (refused === null) close();
    else setProblem(refused);
  }

  return (
    <dialog
      ref={ref}
      className="add-dialog server-dialog"
      aria-labelledby={titleId}
      onCancel={onCancel}
      onClick={(event) => {
        if (event.target === event.currentTarget) close();
      }}
    >
      <form
        onSubmit={(event) => {
          event.preventDefault();
          void add();
        }}
      >
        <DialogHeader
          icon={<Server size={20} />}
          titleId={titleId}
          title="Add GitHub Enterprise Server"
          closeLabel="Close add server"
          onClose={close}
        />
        <p>
          L1 Git reads and writes pull requests on the server as it does on
          github.com. Each server keeps its own sign-in.
        </p>
        <label htmlFor={`${titleId}-url`}>Server address</label>
        <input
          id={`${titleId}-url`}
          ref={urlInput}
          className="server-field"
          placeholder="https://github.example.com"
          autoComplete="off"
          autoCapitalize="off"
          spellCheck={false}
          value={url}
          aria-invalid={problem !== null}
          aria-describedby={problem ? errorId : undefined}
          onChange={(event) => {
            setUrl(event.target.value);
            setProblem(null);
          }}
        />
        <label htmlFor={`${titleId}-client`} className="server-label">
          OAuth app client ID (optional)
        </label>
        <input
          id={`${titleId}-client`}
          className="server-field"
          autoComplete="off"
          autoCapitalize="off"
          spellCheck={false}
          value={clientId}
          onChange={(event) => {
            setClientId(event.target.value);
            setProblem(null);
          }}
        />
        <p className="field-hint">
          With a client ID from your server's administrator, you can sign in
          through a browser. Without one, sign in with the GitHub CLI.
        </p>
        {problem && (
          <p id={errorId} className="error-message" role="alert">
            {problem}
          </p>
        )}
        <div className="dialog-actions">
          <button type="button" className="button secondary" onClick={close}>
            Cancel
          </button>
          <button
            type="submit"
            className="button primary"
            aria-disabled={adding || url.trim() === ""}
          >
            {adding && <LoaderCircle size={14} className="spin" />}
            Add server
          </button>
        </div>
      </form>
    </dialog>
  );
}
