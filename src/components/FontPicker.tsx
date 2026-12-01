import { useEffect, useId, useLayoutEffect, useRef, useState } from "react";
import type { CSSProperties } from "react";
import { Check, ChevronDown, Search } from "lucide-react";
import {
  builtInFont,
  fontName,
  fontStack,
  sameFont,
  type FontChoice,
  type FontRole,
  type InstalledFont,
} from "../textDensity";

type Option = { choice: FontChoice; name: string; detail?: string };

const WIDTH = 240;
const GAP = 4;
const EDGE = 8;
const MAX_HEIGHT = 320;

function builtIns(role: FontRole): Option[] {
  return (["default", "system"] as const).map((kind) => {
    const { name, detail } = builtInFont(role, kind);
    return { choice: { kind }, name, detail };
  });
}

const matching = (options: Option[], query: string) => {
  const needle = query.trim().toLowerCase();
  return needle
    ? options.filter((option) => option.name.toLowerCase().includes(needle))
    : options;
};

/** Below the trigger, or above it when the room below is short. */
function placeUnder(trigger: HTMLElement): CSSProperties {
  const box = trigger.getBoundingClientRect();
  const width = Math.max(WIDTH, box.width);
  const left = Math.max(
    EDGE,
    Math.min(box.right - width, window.innerWidth - width - EDGE),
  );
  const below = window.innerHeight - box.bottom - GAP - EDGE;
  const above = box.top - GAP - EDGE;
  return below >= Math.min(MAX_HEIGHT, above)
    ? {
        top: box.bottom + GAP,
        left,
        width,
        maxHeight: Math.min(MAX_HEIGHT, below),
      }
    : {
        bottom: window.innerHeight - box.top + GAP,
        left,
        width,
        maxHeight: Math.min(MAX_HEIGHT, above),
      };
}

export function FontPicker({
  role,
  value,
  missing,
  installed,
  installedError,
  labelledBy,
  describedBy,
  onOpen,
  onPreview,
  onChoose,
}: {
  role: FontRole;
  value: FontChoice;
  missing: boolean;
  /** Null until the list has loaded. */
  installed: readonly InstalledFont[] | null;
  installedError: string | null;
  labelledBy: string;
  describedBy: string;
  onOpen: () => void;
  onPreview: (choice: FontChoice | null) => void;
  onChoose: (choice: FontChoice) => void;
}) {
  const id = useId();
  const trigger = useRef<HTMLButtonElement>(null);
  const popover = useRef<HTMLDivElement>(null);
  const [open, setOpen] = useState(false);
  const [query, setQuery] = useState("");
  const [active, setActive] = useState<FontChoice | null>(null);
  const [place, setPlace] = useState<CSSProperties | undefined>(undefined);

  const listed = (installed ?? [])
    .filter((font) => role === "interface" || font.monospaced)
    .map(
      (font): Option => ({
        choice: { kind: "installed", family: font.family },
        name: font.family,
      }),
    );
  const groups = [
    { label: "Built in", options: matching(builtIns(role), query) },
    { label: "Installed", options: matching(listed, query) },
  ];
  const options = groups.flatMap((group) => group.options);
  const activeIndex = active
    ? options.findIndex((option) => sameFont(option.choice, active))
    : -1;
  const optionId = (index: number) => `${id}-option-${index}`;

  const close = (choice: FontChoice | null) => {
    setOpen(false);
    setQuery("");
    setActive(null);
    if (choice) onChoose(choice);
    else onPreview(null);
    trigger.current?.focus();
  };
  const closeRef = useRef(close);
  useEffect(() => {
    closeRef.current = close;
  });

  const focusOn = (choice: FontChoice) => {
    setActive(choice);
    onPreview(choice);
  };

  useLayoutEffect(() => {
    if (!open || !trigger.current) return;
    setPlace(placeUnder(trigger.current));
  }, [open]);

  useLayoutEffect(() => {
    if (!open) return;
    document
      .getElementById(optionId(activeIndex))
      ?.scrollIntoView?.({ block: "nearest" });
  });

  useEffect(() => {
    if (!open) return;
    const outside = (event: PointerEvent) => {
      const target = event.target as Node;
      if (
        !popover.current?.contains(target) &&
        !trigger.current?.contains(target)
      )
        closeRef.current(null);
    };
    const moved = (event: Event) => {
      if (
        !(event.target instanceof Node) ||
        !popover.current?.contains(event.target)
      )
        closeRef.current(null);
    };
    const resized = () => closeRef.current(null);
    window.addEventListener("pointerdown", outside, true);
    window.addEventListener("scroll", moved, true);
    window.addEventListener("resize", resized);
    return () => {
      window.removeEventListener("pointerdown", outside, true);
      window.removeEventListener("scroll", moved, true);
      window.removeEventListener("resize", resized);
    };
  }, [open]);

  function show() {
    onOpen();
    setActive(value);
    setOpen(true);
  }

  function step(by: number) {
    if (options.length === 0) return;
    const from = activeIndex < 0 ? (by > 0 ? -1 : 0) : activeIndex;
    const next = options[(from + by + options.length) % options.length];
    if (next) focusOn(next.choice);
  }

  const name = fontName(role, value);
  return (
    <div className="font-picker">
      <button
        ref={trigger}
        type="button"
        className="font-picker-trigger"
        aria-haspopup="listbox"
        aria-expanded={open}
        aria-controls={open ? `${id}-popover` : undefined}
        aria-labelledby={`${labelledBy} ${id}-value`}
        aria-describedby={describedBy}
        onClick={() => (open ? close(null) : show())}
        onKeyDown={(event) => {
          if (!open && (event.key === "ArrowDown" || event.key === "ArrowUp")) {
            event.preventDefault();
            show();
          }
        }}
      >
        <span
          id={`${id}-value`}
          className="font-picker-value"
          style={{ fontFamily: fontStack(role, value) }}
        >
          {missing ? <s>{name}</s> : name}
        </span>
        <ChevronDown size={14} aria-hidden="true" />
      </button>
      {open && (
        <div
          ref={popover}
          id={`${id}-popover`}
          className="font-picker-popover"
          style={place}
        >
          <div className="font-picker-search">
            <Search size={13} aria-hidden="true" />
            <input
              autoFocus
              role="combobox"
              aria-label="Search fonts"
              aria-expanded="true"
              aria-controls={`${id}-list`}
              aria-autocomplete="list"
              aria-activedescendant={
                activeIndex >= 0 ? optionId(activeIndex) : undefined
              }
              placeholder="Search fonts"
              spellCheck={false}
              autoComplete="off"
              value={query}
              onChange={(event) => {
                const next = event.target.value;
                setQuery(next);
                const first = groups
                  .flatMap((group) => matching(group.options, next))
                  .at(0);
                if (first) focusOn(first.choice);
              }}
              onKeyDown={(event) => {
                if (event.nativeEvent.isComposing) return;
                if (event.key === "ArrowDown" || event.key === "ArrowUp") {
                  event.preventDefault();
                  step(event.key === "ArrowDown" ? 1 : -1);
                } else if (event.key === "Enter") {
                  event.preventDefault();
                  const chosen = options[activeIndex];
                  if (chosen) close(chosen.choice);
                } else if (event.key === "Escape") {
                  event.preventDefault();
                  event.stopPropagation();
                  close(null);
                } else if (event.key === "Tab") {
                  event.preventDefault();
                  close(null);
                }
              }}
            />
          </div>
          <div
            id={`${id}-list`}
            className="font-picker-list"
            role="listbox"
            aria-labelledby={labelledBy}
          >
            {options.length === 0 && (
              <p className="font-picker-note" role="status">
                No fonts match “{query.trim()}”.
              </p>
            )}
            {groups.map(
              (group) =>
                group.options.length > 0 && (
                  <div
                    key={group.label}
                    role="group"
                    aria-labelledby={`${id}-${group.label}`}
                  >
                    <div
                      id={`${id}-${group.label}`}
                      className="font-picker-heading"
                      role="presentation"
                    >
                      {group.label}
                    </div>
                    {group.options.map((option) => {
                      const index = options.indexOf(option);
                      const current = sameFont(option.choice, value);
                      return (
                        <div
                          key={option.name}
                          id={optionId(index)}
                          role="option"
                          aria-selected={current}
                          className={
                            index === activeIndex
                              ? "font-picker-option active"
                              : "font-picker-option"
                          }
                          onMouseMove={() => {
                            if (index !== activeIndex) focusOn(option.choice);
                          }}
                          onMouseDown={(event) => event.preventDefault()}
                          onClick={() => close(option.choice)}
                        >
                          <span className="font-picker-check">
                            {current && <Check size={13} aria-hidden="true" />}
                          </span>
                          <span
                            className="font-picker-name"
                            style={{
                              fontFamily: fontStack(role, option.choice),
                            }}
                          >
                            {option.name}
                          </span>
                          {option.detail && (
                            <span className="font-picker-detail">
                              {option.detail}
                            </span>
                          )}
                        </div>
                      );
                    })}
                  </div>
                ),
            )}
            {installed === null && !query.trim() && (
              <p className="font-picker-note" role="status">
                {installedError ?? "Loading installed fonts…"}
              </p>
            )}
          </div>
          {role === "code" && (
            <p className="font-picker-note font-picker-footer">
              Only fixed-width fonts are listed, so diff columns stay aligned.
            </p>
          )}
        </div>
      )}
    </div>
  );
}
