import { useEffect } from "react";
import { GitBranch, TriangleAlert } from "lucide-react";
import { settingsDestinations } from "../settingsSearch";
import {
  builtInFont,
  DEFAULT_TEXT_DENSITY,
  DENSITIES,
  FONT_FIELD,
  ROW_HEIGHTS,
  sameFont,
  TEXT_SIZES,
  type Density,
  type FontRole,
  type TextDensityState,
} from "../textDensity";
import { FontPicker } from "./FontPicker";
import { WorkspaceIcon } from "./WorkspaceIcon";

const FONT_ROWS: {
  role: FontRole;
  label: string;
  help: string;
  destination: { targetId: string };
}[] = [
  {
    role: "interface",
    label: "Interface font",
    help: "Menus, labels, branch names and commit messages.",
    destination: settingsDestinations.interfaceFont,
  },
  {
    role: "code",
    label: "Code font",
    help: "Diffs, commit hashes and other fixed-width text.",
    destination: settingsDestinations.codeFont,
  },
];

const DENSITY_LABEL: Record<Density, string> = {
  compact: "Compact",
  default: "Default",
  comfortable: "Comfortable",
};

const PREVIEW_BRANCHES = [
  "main",
  "feat/density",
  "fix/code-font",
  "release/0.2",
];

function RestoreSmall({
  label,
  onRestore,
}: {
  label: string;
  onRestore: () => void;
}) {
  return (
    <button
      type="button"
      className="settings-reset-small"
      aria-label={`Restore ${label} default`}
      onClick={onRestore}
    >
      <WorkspaceIcon name="SettingsResetSmall" />
    </button>
  );
}

export function TextSettings({ text }: { text: TextDensityState }) {
  const { settings, installed, loadInstalled } = text;
  const hasInstalledChoice =
    settings.interfaceFont.kind === "installed" ||
    settings.codeFont.kind === "installed";
  useEffect(() => {
    if (hasInstalledChoice) loadInstalled();
  }, [hasInstalledChoice, loadInstalled]);

  return (
    <section
      className="settings-group general-settings-group"
      aria-labelledby="text-heading"
    >
      <h2 id="text-heading" className="settings-section-title">
        Text
      </h2>
      <div className="settings-row-group">
        {FONT_ROWS.map(({ role, label, help, destination }) => {
          const value = settings[FONT_FIELD[role]];
          const missing =
            value.kind === "installed" &&
            installed !== null &&
            !installed.some((font) => font.family === value.family);
          const labelId = `${role}-font-label`;
          const helpId = `${role}-font-description`;
          return (
            <div
              key={role}
              className="settings-row settings-font-row"
              id={destination.targetId}
              tabIndex={-1}
            >
              <div>
                <h3 id={labelId}>
                  {label}
                  {!sameFont(value, DEFAULT_TEXT_DENSITY[FONT_FIELD[role]]) && (
                    <RestoreSmall
                      label={label}
                      onRestore={() => text.setFont(role, { kind: "default" })}
                    />
                  )}
                </h3>
                {missing ? (
                  <p id={helpId} className="settings-warning">
                    <TriangleAlert size={13} aria-hidden="true" />
                    <span>
                      {value.family} is not installed, so L1 Git uses{" "}
                      {builtInFont(role, "default").name} for now.
                    </span>
                  </p>
                ) : (
                  <p id={helpId}>{help}</p>
                )}
              </div>
              <FontPicker
                role={role}
                value={value}
                missing={missing}
                installed={installed}
                installedError={text.fontsError}
                labelledBy={labelId}
                describedBy={helpId}
                onOpen={loadInstalled}
                onPreview={(choice) =>
                  text.preview(choice ? { role, choice } : null)
                }
                onChoose={(choice) => text.setFont(role, choice)}
              />
            </div>
          );
        })}
        <div
          className="settings-row"
          id={settingsDestinations.textSize.targetId}
          tabIndex={-1}
        >
          <div>
            <h3 id="text-size-label">
              Text size
              {settings.textSize !== DEFAULT_TEXT_DENSITY.textSize && (
                <RestoreSmall
                  label="Text size"
                  onRestore={() =>
                    text.setTextSize(DEFAULT_TEXT_DENSITY.textSize)
                  }
                />
              )}
            </h3>
            <p id="text-size-description">
              Scales all text. Rows grow with it, so nothing clips.
            </p>
          </div>
          <div
            className="settings-options settings-text-size"
            role="radiogroup"
            aria-labelledby="text-size-label"
            aria-describedby="text-size-description"
          >
            {TEXT_SIZES.map((size) => (
              <label key={size}>
                <input
                  type="radio"
                  name="text-size"
                  value={size}
                  checked={settings.textSize === size}
                  onChange={() => text.setTextSize(size)}
                />
                <span>{size}</span>
              </label>
            ))}
          </div>
        </div>
      </div>
      {text.nativeError && (
        <p className="settings-error" role="alert">
          {text.nativeError}
        </p>
      )}
    </section>
  );
}

function DensityPreview({ density }: { density: Density }) {
  const height = ROW_HEIGHTS[density].branch;
  return (
    <span className="density-preview" aria-hidden="true">
      {PREVIEW_BRANCHES.map((branch, index) => (
        <span
          key={branch}
          className={index === 1 ? "density-row selected" : "density-row"}
          style={{ height }}
        >
          <GitBranch size={12} />
          {branch}
        </span>
      ))}
    </span>
  );
}

export function DensitySettings({ text }: { text: TextDensityState }) {
  return (
    <fieldset
      className="settings-group"
      id={settingsDestinations.density.targetId}
      tabIndex={-1}
    >
      <legend className="settings-section-title">Density</legend>
      <p className="settings-group-description">
        How much room rows get in the sidebar, history and file lists. Text size
        stays the same.
      </p>
      <div className="theme-schemes">
        {DENSITIES.map((density) => (
          <label key={density} className="theme-scheme density-option">
            <input
              type="radio"
              name="density"
              value={density}
              checked={text.settings.density === density}
              onChange={() => text.setDensity(density)}
            />
            <DensityPreview density={density} />
            <span className="theme-scheme-label">
              {DENSITY_LABEL[density]}{" "}
              <span className="density-size">
                {ROW_HEIGHTS[density].branch}px rows
              </span>
            </span>
          </label>
        ))}
      </div>
      {text.persistenceError && (
        <p className="settings-error" role="alert">
          {text.persistenceError}
        </p>
      )}
    </fieldset>
  );
}
