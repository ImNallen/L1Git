import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useLayoutEffect,
  useMemo,
  useState,
} from "react";
import { invoke, isTauri } from "@tauri-apps/api/core";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { z } from "zod";
import { browserStorage, readStored, writeStored } from "./persisted";

export type FontChoice =
  | { kind: "default" }
  | { kind: "system" }
  | { kind: "installed"; family: string };
export const TEXT_SIZES = [12, 13, 14, 15] as const;
export type TextSize = (typeof TEXT_SIZES)[number];
export const DENSITIES = ["compact", "default", "comfortable"] as const;
export type Density = (typeof DENSITIES)[number];
export type TextDensity = {
  interfaceFont: FontChoice;
  codeFont: FontChoice;
  textSize: TextSize;
  density: Density;
};
export type FontRole = "interface" | "code";
export type InstalledFont = { family: string; monospaced: boolean };

const storageKey = "l1git.textDensity";
const firstPaintKey = "l1git.textDensity.firstPaint";
/** The size the stylesheet is drawn at; other sizes zoom the webview. */
const BASE_SIZE = 13;

export const DEFAULT_TEXT_DENSITY: TextDensity = {
  interfaceFont: { kind: "default" },
  codeFont: { kind: "default" },
  textSize: BASE_SIZE,
  density: "default",
};

/** History rows are 838/22px, quantized to a browser layout unit. */
export const ROW_HEIGHTS: Record<
  Density,
  { branch: number; commit: number; file: number }
> = {
  compact: { branch: 26, commit: 32, file: 28 },
  default: { branch: 30, commit: Math.round((838 / 22) * 64) / 64, file: 34 },
  comfortable: { branch: 34, commit: 44, file: 40 },
};
export type RowHeights = (typeof ROW_HEIGHTS)[Density];

export const FONT_FIELD = {
  interface: "interfaceFont",
  code: "codeFont",
} as const satisfies Record<FontRole, keyof TextDensity>;

const FONTS: Record<
  FontRole,
  Record<"default" | "system", { name: string; detail: string; stack: string }>
> = {
  interface: {
    default: {
      name: "Inter",
      detail: "Default",
      stack: '"InterVariable", Inter, sans-serif',
    },
    system: {
      name: "System font",
      detail: "SF Pro",
      stack: "system-ui, -apple-system, sans-serif",
    },
  },
  code: {
    default: {
      name: "IBM Plex Mono",
      detail: "Default",
      stack: '"IBM Plex Mono", monospace',
    },
    system: {
      name: "System monospace",
      detail: "SF Mono",
      stack: 'ui-monospace, "SF Mono", Menlo, monospace',
    },
  },
};

export const builtInFont = (role: FontRole, kind: "default" | "system") =>
  FONTS[role][kind];

const quoted = (family: string) =>
  `"${family.replace(/[\\"]/g, (character) => `\\${character}`)}"`;

/** An installed family falls back to the default, so a missing font needs no special case. */
export function fontStack(role: FontRole, choice: FontChoice): string {
  const fallback = FONTS[role].default.stack;
  return choice.kind === "installed"
    ? `${quoted(choice.family)}, ${fallback}`
    : FONTS[role][choice.kind].stack;
}

export const fontName = (role: FontRole, choice: FontChoice) =>
  choice.kind === "installed" ? choice.family : FONTS[role][choice.kind].name;

export const sameFont = (a: FontChoice, b: FontChoice) =>
  a.kind === b.kind &&
  (a.kind !== "installed" || (b.kind === "installed" && a.family === b.family));

export function rootProperties(settings: TextDensity): Record<string, string> {
  const rows = ROW_HEIGHTS[settings.density];
  return {
    "--font-ui": fontStack("interface", settings.interfaceFont),
    "--mono": fontStack("code", settings.codeFont),
    "--row-branch": `${rows.branch}px`,
    "--row-commit": `${rows.commit}px`,
    "--row-file": `${rows.file}px`,
  };
}

const fontSchema = z
  .discriminatedUnion("kind", [
    z.object({ kind: z.literal("default") }),
    z.object({ kind: z.literal("system") }),
    z.object({
      kind: z.literal("installed"),
      family: z.string().trim().min(1),
    }),
  ])
  .catch({ kind: "default" });

const settingsSchema = z.object({
  interfaceFont: fontSchema,
  codeFont: fontSchema,
  textSize: z.literal(TEXT_SIZES).catch(DEFAULT_TEXT_DENSITY.textSize),
  density: z.enum(DENSITIES).catch(DEFAULT_TEXT_DENSITY.density),
}) satisfies z.ZodType<TextDensity>;

export function restoreTextDensity(
  storage: Pick<Storage, "getItem"> | null,
): TextDensity {
  return (
    readStored(storage, storageKey, settingsSchema) ?? DEFAULT_TEXT_DENSITY
  );
}

export const isDefaultTextDensity = (settings: TextDensity) =>
  sameFont(settings.interfaceFont, DEFAULT_TEXT_DENSITY.interfaceFont) &&
  sameFont(settings.codeFont, DEFAULT_TEXT_DENSITY.codeFont) &&
  settings.textSize === DEFAULT_TEXT_DENSITY.textSize &&
  settings.density === DEFAULT_TEXT_DENSITY.density;

function paintRoot(settings: TextDensity) {
  const root = document.documentElement;
  for (const [name, value] of Object.entries(rootProperties(settings)))
    root.style.setProperty(name, value);
}

/** For public/first-paint.js, so a saved font or density is there before the app loads. */
function rememberFirstPaint(settings: TextDensity) {
  try {
    localStorage.setItem(
      firstPaintKey,
      JSON.stringify(rootProperties(settings)),
    );
  } catch {}
}

/** Text size zooms the native webview: hundreds of rules set pixel sizes. */
async function zoom(size: TextSize) {
  if (isTauri()) await getCurrentWebview().setZoom(size / BASE_SIZE);
}

export function initializeTextDensity(): TextDensity {
  const settings = restoreTextDensity(browserStorage());
  rememberFirstPaint(settings);
  paintRoot(settings);
  return settings;
}

const installedFontSchema = z.array(
  z.object({ family: z.string(), monospaced: z.boolean() }),
);
let installedFonts: Promise<InstalledFont[]> | null = null;

function listInstalledFonts(): Promise<InstalledFont[]> {
  if (!isTauri()) return Promise.resolve([]);
  installedFonts ??= invoke("installed_fonts")
    .then((fonts) => installedFontSchema.parse(fonts))
    .catch((error: unknown) => {
      installedFonts = null;
      throw error;
    });
  return installedFonts;
}

export type FontPreview = { role: FontRole; choice: FontChoice } | null;

export function useTextDensity(
  initial: TextDensity,
  loadFonts: () => Promise<InstalledFont[]> = listInstalledFonts,
) {
  const [settings, setSettings] = useState(initial);
  const [preview, setPreview] = useState<FontPreview>(null);
  const [installed, setInstalled] = useState<InstalledFont[] | null>(null);
  const [fontsError, setFontsError] = useState<string | null>(null);
  const [persistenceError, setPersistenceError] = useState<string | null>(null);
  const [nativeError, setNativeError] = useState<string | null>(null);
  const shown = useMemo(
    () =>
      preview
        ? { ...settings, [FONT_FIELD[preview.role]]: preview.choice }
        : settings,
    [settings, preview],
  );
  const { textSize } = settings;

  useLayoutEffect(() => paintRoot(shown), [shown]);

  useEffect(() => {
    let active = true;
    zoom(textSize).then(
      () => active && setNativeError(null),
      () => active && setNativeError("Could not change the text size."),
    );
    return () => {
      active = false;
    };
  }, [textSize]);

  const loadInstalled = useCallback(() => {
    loadFonts().then(
      (fonts) => {
        setInstalled(fonts);
        setFontsError(null);
      },
      () => setFontsError("Could not list the installed fonts."),
    );
  }, [loadFonts]);

  function save(next: TextDensity) {
    setSettings(next);
    setPreview(null);
    rememberFirstPaint(next);
    setPersistenceError(
      writeStored(
        browserStorage(),
        storageKey,
        next,
        "Text and density changed for this session. Could not save them.",
      ),
    );
  }

  return {
    settings,
    rows: ROW_HEIGHTS[shown.density],
    setFont: (role: FontRole, choice: FontChoice) =>
      save({ ...settings, [FONT_FIELD[role]]: choice }),
    setTextSize: (textSize: TextSize) => save({ ...settings, textSize }),
    setDensity: (density: Density) => save({ ...settings, density }),
    restoreDefaults: () => save(DEFAULT_TEXT_DENSITY),
    preview: setPreview,
    installed,
    loadInstalled,
    fontsError,
    persistenceError,
    nativeError,
  };
}

export type TextDensityState = ReturnType<typeof useTextDensity>;

export const RowHeightsContext = createContext<RowHeights>(ROW_HEIGHTS.default);

export const useRowHeights = () => useContext(RowHeightsContext);
