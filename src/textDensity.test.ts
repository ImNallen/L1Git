import { readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";
import {
  DEFAULT_TEXT_DENSITY,
  fontStack,
  restoreTextDensity,
  rootProperties,
} from "./textDensity";

const restore = (stored: string | null) =>
  restoreTextDensity({ getItem: () => stored });

describe("stored text and density", () => {
  it.each([null, "", "not json", "5", "[]", "null", '"compact"'])(
    "reads %j as the defaults",
    (stored) => {
      expect(restore(stored)).toEqual(DEFAULT_TEXT_DENSITY);
    },
  );

  it("keeps the valid fields and defaults the rest", () => {
    expect(
      restore(
        JSON.stringify({
          interfaceFont: { kind: "installed", family: "Geist" },
          codeFont: { kind: "installed", family: "  " },
          textSize: 16,
          density: "comfortable",
        }),
      ),
    ).toEqual({
      ...DEFAULT_TEXT_DENSITY,
      interfaceFont: { kind: "installed", family: "Geist" },
      density: "comfortable",
    });
  });

  it("reads an unreadable storage as the defaults", () => {
    expect(
      restoreTextDensity({
        getItem() {
          throw new Error("denied");
        },
      }),
    ).toEqual(DEFAULT_TEXT_DENSITY);
  });
});

it("the stylesheet's defaults are the default settings", () => {
  const theme = readFileSync(join(process.cwd(), "src/theme.css"), "utf8");
  for (const [name, value] of Object.entries(
    rootProperties(DEFAULT_TEXT_DENSITY),
  ))
    expect(theme).toContain(`${name}: ${value};`);
});

it("quotes an installed family and falls back to the default", () => {
  expect(
    fontStack("code", { kind: "installed", family: 'Odd "Mono" \\ Font' }),
  ).toBe('"Odd \\"Mono\\" \\\\ Font", "IBM Plex Mono", monospace');
});
