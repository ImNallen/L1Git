import { paletteItems } from "../palette";
import type { AppearanceState } from "../appearance";
import { isDefaultTextDensity } from "../textDensity";
import type { TextDensityState } from "../textDensity";
import { AppearanceSettings } from "../components/AppearanceSettings";
import { AddRepositoryPalette } from "../components/AddRepositoryPalette";
import { CommandPalette } from "../components/CommandPalette";
import { DiscardDialog, DiscardPartDialog } from "../components/DiscardDialog";
import { GeneralSettings } from "../components/GeneralSettings";
import { HostsSettings } from "../components/HostsSettings";
import { SettingsDialog } from "../components/SettingsDialog";
import { StashDialog } from "../components/StashDialog";
import type { UpdateRestart } from "../components/UpdateRestart";
import { InstallingBlocker } from "../components/UpdatesSettings";
import type { RecentRepository } from "../domain/recents";
import type { RepositorySnapshot } from "../domain/repository";
import { mac } from "../repositories";
import type { useFetchSettings } from "../fetchSettings";
import type { Host } from "../host";
import type { Updates } from "../updates";
import type { WritesView } from "../useWrites";
import type { ComposedActions } from "./actionSlices";
import type { DiffPane } from "./useDiffPane";
import type { Navigation } from "./useNavigation";
import type { Palette } from "./usePalette";
import type { ScreenState } from "./useScreen";
import type { Staging } from "./useStaging";

export function StashHost({
  staging,
  writes,
}: {
  staging: Pick<Staging, "stashing" | "closeStash">;
  writes: Pick<WritesView, "write" | "dismiss">;
}) {
  const { stashing } = staging;
  if (!stashing) return null;
  return (
    <StashDialog
      paths={stashing.paths}
      includeUntracked={stashing.untracked}
      head={stashing.head}
      onWrite={async (write) => {
        const outcome = await writes.write(stashing.root, write);
        if (outcome.kind === "failed") writes.dismiss();
        return outcome;
      }}
      onClose={staging.closeStash}
    />
  );
}

export function DiscardHost({
  staging,
  writes,
}: {
  staging: Pick<Staging, "discarding" | "closeDiscard">;
  writes: Pick<WritesView, "write">;
}) {
  const { discarding } = staging;
  if (!discarding) return null;
  return (
    <DiscardDialog
      paths={discarding.paths}
      untracked={discarding.untracked}
      skipped={discarding.skipped}
      onDiscard={() => void writes.write(discarding.root, discarding.write)}
      onClose={() => {
        staging.closeDiscard();
        discarding.returnFocus?.();
      }}
    />
  );
}

export function DiscardPartHost({ diff }: { diff: Pick<DiffPane, "parts"> }) {
  const { parts } = diff;
  if (!parts.discarding) return null;
  return (
    <DiscardPartDialog
      path={parts.discarding.path}
      choice={parts.discarding.choice}
      effect={parts.discarding.effect}
      onDiscard={parts.confirmDiscard}
      onClose={parts.closeDiscard}
    />
  );
}

export function PaletteHost({
  palette,
  actions,
  entries,
  snapshot,
}: {
  palette: Pick<Palette, "open" | "close" | "run">;
  actions: ComposedActions;
  entries: RecentRepository[];
  snapshot: RepositorySnapshot | null;
}) {
  if (!palette.open) return null;
  return (
    <CommandPalette
      items={paletteItems(
        actions.context,
        actions.commands,
        mac,
        entries,
        snapshot,
      )}
      onClose={palette.close}
      onRun={palette.run}
    />
  );
}

export function AddRepositoryHost({
  nav,
}: {
  nav: Pick<Navigation, "adding" | "closeAdd" | "finishAdd" | "addRepository">;
}) {
  if (!nav.adding) return null;
  return (
    <AddRepositoryPalette
      onAdd={nav.addRepository}
      onAdded={nav.finishAdd}
      onClose={nav.closeAdd}
    />
  );
}

/** Settings, then the update restart consent and the installing blocker. */
export function SettingsHost({
  settings,
  appearance,
  text,
  fetching,
  updates,
  restart,
  host,
}: {
  settings: Pick<ScreenState, "screen" | "section" | "setSection" | "leave">;
  appearance: AppearanceState;
  text: TextDensityState;
  fetching: ReturnType<typeof useFetchSettings>;
  updates: Updates;
  restart: UpdateRestart;
  host: Host;
}) {
  return (
    <>
      {settings.screen === "settings" && (
        <SettingsDialog
          section={settings.section}
          onSectionChange={settings.setSection}
          onClose={settings.leave}
          restore={
            settings.section === "general"
              ? {
                  disabled:
                    fetching.intervalMinutes === 15 &&
                    (updates.snapshot.track === "stable" ||
                      updates.snapshot.state.kind === "unavailable" ||
                      updates.snapshot.state.kind === "installing"),
                  run: () => {
                    fetching.setIntervalMinutes(15);
                    if (
                      updates.snapshot.track !== "stable" &&
                      updates.snapshot.state.kind !== "unavailable" &&
                      updates.snapshot.state.kind !== "installing"
                    ) {
                      restart.cancel();
                      void updates.selectTrack("stable");
                    }
                  },
                }
              : settings.section === "appearance"
                ? {
                    disabled: isDefaultTextDensity(text.settings),
                    run: text.restoreDefaults,
                  }
                : undefined
          }
        >
          {
            {
              general: (
                <GeneralSettings
                  fetching={{
                    intervalMinutes: fetching.intervalMinutes,
                    onIntervalChange: fetching.setIntervalMinutes,
                    persistenceError: fetching.persistenceError,
                  }}
                  updates={updates}
                  restart={restart}
                />
              ),
              appearance: (
                <AppearanceSettings appearance={appearance} text={text} />
              ),
              hosts: <HostsSettings host={host} />,
            }[settings.section]
          }
        </SettingsDialog>
      )}
      {restart.dialog}
      <InstallingBlocker state={updates.snapshot.state} />
    </>
  );
}
