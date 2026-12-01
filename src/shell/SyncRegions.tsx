import { ForcePushDialog } from "../components/ForcePushDialog";
import { PublishDialog } from "../components/PublishDialog";
import type { SyncControls } from "./sync";
import type { Focus } from "./useFocus";
import type { WriteLoop } from "./useWriteLoop";

export function PublishHost({
  sync,
  loop,
  focus,
}: {
  sync: SyncControls;
  loop: Pick<WriteLoop, "rereadRefs">;
  focus: Pick<Focus, "fallback">;
}) {
  const root = sync.publishingRoot;
  if (!root) return null;
  return (
    <PublishDialog
      key={root}
      root={root}
      onRemoteAdded={() => loop.rereadRefs(root)}
      onPublish={(intent) => sync.publish(root, intent)}
      onClose={() => {
        sync.closePublish();
        focus.fallback();
      }}
    />
  );
}

export function ForcePushHost({
  sync,
  focus,
}: {
  sync: SyncControls;
  focus: Pick<Focus, "fallback">;
}) {
  const { leasing } = sync;
  if (!leasing) return null;
  return (
    <ForcePushDialog
      key={leasing.intent.fingerprint}
      intent={leasing.intent}
      onConfirm={() => sync.publish(leasing.root, leasing.intent)}
      onClose={() => {
        sync.closeLease();
        focus.fallback();
      }}
    />
  );
}
