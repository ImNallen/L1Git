try {
  const root = document.documentElement;
  const dark = matchMedia("(prefers-color-scheme: dark)").matches;
  const saved = JSON.parse(localStorage.getItem("l1git.firstPaint") ?? "null");
  const paint = saved?.[dark ? "dark" : "light"] ?? {
    appearance: dark ? "dark" : "light",
    properties: {},
  };
  root.dataset.theme = paint.appearance;
  root.style.colorScheme = paint.appearance;
  const properties = Object.entries(paint.properties);
  for (const [name, value] of properties)
    if (name.startsWith("--")) root.style.setProperty(name, value);
  root.toggleAttribute("data-palette", properties.length > 0);
} catch {}
try {
  const text = JSON.parse(
    localStorage.getItem("l1git.textDensity.firstPaint") ?? "null",
  );
  for (const [name, value] of Object.entries(text ?? {}))
    if (name.startsWith("--") && typeof value === "string")
      document.documentElement.style.setProperty(name, value);
} catch {}
