import { CloudUpload, TriangleAlert } from "lucide-react";
import { leaseConfirmation } from "../domain/push";
import type { LeaseIntent } from "../domain/push";
import { shortOid } from "../domain/shortOid";
import { ConfirmDialog } from "./ConfirmDialog";

type Props = {
  intent: LeaseIntent;
  onConfirm: () => void;
  onClose: () => void;
};

export function ForcePushDialog({ intent, onConfirm, onClose }: Props) {
  const { title, replaces, dropped } = leaseConfirmation(intent);
  return (
    <ConfirmDialog
      icon={CloudUpload}
      title={title}
      closeLabel="Close force push"
      confirm="Force push"
      onConfirm={onConfirm}
      onClose={onClose}
    >
      <p>{replaces}</p>
      {dropped && (
        <>
          <p className="dialog-warning" role="note">
            <TriangleAlert size={14} aria-hidden="true" />
            {dropped}
          </p>
          <ul className="dialog-paths" aria-label="Commits the push removes">
            {intent.mode.dropped.map((commit) => (
              <li key={commit.oid}>
                {shortOid(commit.oid)} {commit.subject}
              </li>
            ))}
          </ul>
        </>
      )}
    </ConfirmDialog>
  );
}
