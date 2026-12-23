export const FLAVORS = ["latte", "frappe", "macchiato", "mocha"] as const;
export type Flavor = (typeof FLAVORS)[number];

export const ACCENTS = [
  "rosewater",
  "flamingo",
  "pink",
  "mauve",
  "red",
  "maroon",
  "peach",
  "yellow",
  "green",
  "teal",
  "sky",
  "sapphire",
  "blue",
  "lavender",
] as const;
export type Accent = (typeof ACCENTS)[number];

export type FlavorPreference = Flavor | "auto";

export const STORAGE_KEY = "kriel.theme";
export const DEFAULT_ACCENT: Accent = "mauve";

export function isFlavor(value: unknown): value is Flavor {
  return typeof value === "string" && (FLAVORS as readonly string[]).includes(value);
}

export function isAccent(value: unknown): value is Accent {
  return typeof value === "string" && (ACCENTS as readonly string[]).includes(value);
}

/** Normalize the VITE_DEFAULT_FLAVOR value. Unknown values fall back to "auto". */
export function normalizeFlavorPreference(raw: string | undefined | null): FlavorPreference {
  const v = (raw ?? "").trim().toLowerCase();
  if (isFlavor(v)) return v;
  return "auto";
}

/** Normalize the VITE_DEFAULT_ACCENT value. Unknown values fall back to mauve. */
export function normalizeAccent(raw: string | undefined | null): Accent {
  const v = (raw ?? "").trim().toLowerCase();
  if (isAccent(v)) return v;
  return DEFAULT_ACCENT;
}

/** Resolve a flavor preference against the system color scheme. */
export function resolveFlavor(pref: FlavorPreference, prefersDark: boolean): Flavor {
  if (pref !== "auto") return pref;
  return prefersDark ? "mocha" : "latte";
}

export interface StoredTheme {
  flavor?: Flavor;
  accent?: Accent;
}

export interface ThemeDefaults {
  /** Raw VITE_DEFAULT_FLAVOR ("auto" or a flavor name). */
  flavorRaw: string;
  /** Raw VITE_DEFAULT_ACCENT. */
  accentRaw: string;
}

export interface ResolvedThemeConfig {
  defaultFlavor: FlavorPreference;
  defaultAccent: Accent;
}

export function parseThemeDefaults(defaults: ThemeDefaults): ResolvedThemeConfig {
  return {
    defaultFlavor: normalizeFlavorPreference(defaults.flavorRaw),
    defaultAccent: normalizeAccent(defaults.accentRaw),
  };
}

/** Parse the localStorage JSON value; never throws. */
export function readStoredTheme(raw: string | null | undefined): StoredTheme | null {
  if (!raw) return null;
  try {
    const parsed: unknown = JSON.parse(raw);
    if (!parsed || typeof parsed !== "object") return null;
    const obj = parsed as Record<string, unknown>;
    const out: StoredTheme = {};
    if (isFlavor(obj.flavor)) out.flavor = obj.flavor;
    if (isAccent(obj.accent)) out.accent = obj.accent;
    return out.flavor || out.accent ? out : null;
  } catch {
    return null;
  }
}

export function serializeStoredTheme(theme: StoredTheme): string {
  const out: StoredTheme = {};
  if (theme.flavor) out.flavor = theme.flavor;
  if (theme.accent) out.accent = theme.accent;
  return JSON.stringify(out);
}

function readStorage(): StoredTheme | null {
  try {
    return readStoredTheme(window.localStorage.getItem(STORAGE_KEY));
  } catch {
    return null;
  }
}

function writeStorage(theme: StoredTheme | null): void {
  try {
    if (theme) window.localStorage.setItem(STORAGE_KEY, serializeStoredTheme(theme));
    else window.localStorage.removeItem(STORAGE_KEY);
  } catch {
    /* storage disabled: theme still applies for this page view */
  }
}

function applyAttributes(flavor: Flavor, accent: Accent): void {
  const root = document.documentElement;
  root.dataset.flavor = flavor;
  root.dataset.accent = accent;
  const meta = document.querySelector('meta[name="theme-color"]');
  if (meta) {
    meta.setAttribute("content", flavor === "latte" ? "#eff1f5" : flavor === "frappe" ? "#303446" : flavor === "macchiato" ? "#24273a" : "#1e1e2e");
  }
}

export interface ThemeController {
  current(): { flavor: Flavor; accent: Accent; followsSystem: boolean; defaults: ResolvedThemeConfig };
  setFlavor(flavor: Flavor): void;
  setAccent(accent: Accent): void;
  useSystemFlavor(): void;
  reset(): void;
  dispose(): void;
}

/**
 * Apply the theme to <html> and persist choices in localStorage.
 * When no flavor has been saved, follows the system color scheme (and reacts to changes).
 */
export function initTheme(defaults: ThemeDefaults): ThemeController {
  const resolvedDefaults = parseThemeDefaults(defaults);
  let stored = readStorage();
  let media: MediaQueryList | null = typeof window !== "undefined" ? window.matchMedia?.("(prefers-color-scheme: dark)") ?? null : null;

  const currentFlavor = (): { flavor: Flavor; followsSystem: boolean } => {
    if (stored?.flavor) return { flavor: stored.flavor, followsSystem: false };
    const pref = resolvedDefaults.defaultFlavor;
    return {
      flavor: resolveFlavor(pref, !!media?.matches),
      followsSystem: pref === "auto",
    };
  };

  const accent = (): Accent => stored?.accent ?? resolvedDefaults.defaultAccent;

  const apply = () => {
    applyAttributes(currentFlavor().flavor, accent());
  };

  const onSystemChange = () => {
    // Only react when there is no explicit saved flavor and the default follows the system.
    if (!stored?.flavor && resolvedDefaults.defaultFlavor === "auto") apply();
  };

  media?.addEventListener?.("change", onSystemChange);
  apply();

  const controller: ThemeController = {
    current() {
      const f = currentFlavor();
      return { flavor: f.flavor, accent: accent(), followsSystem: f.followsSystem, defaults: resolvedDefaults };
    },
    setFlavor(flavor) {
      stored = { ...(stored ?? {}), flavor };
      writeStorage(stored);
      apply();
    },
    setAccent(accentName) {
      stored = { ...(stored ?? {}), accent: accentName };
      writeStorage(stored);
      apply();
    },
    useSystemFlavor() {
      const next: StoredTheme = { ...(stored ?? {}) };
      delete next.flavor;
      stored = next.flavor || next.accent ? next : null;
      writeStorage(stored);
      apply();
    },
    reset() {
      stored = null;
      writeStorage(null);
      apply();
    },
    dispose() {
      media?.removeEventListener?.("change", onSystemChange);
    },
  };
  return controller;
}

/** Flavor preview swatches (base + accent) for pickers. */
export const FLAVOR_META: Record<Flavor, { label: string; dark: boolean; base: string; mantle: string; accent: string; text: string }> = {
  latte: { label: "Latte", dark: false, base: "#eff1f5", mantle: "#e6e9ef", accent: "#8839ef", text: "#4c4f69" },
  frappe: { label: "Frappé", dark: true, base: "#303446", mantle: "#292c3c", accent: "#ca9ee6", text: "#c6d0f5" },
  macchiato: { label: "Macchiato", dark: true, base: "#24273a", mantle: "#1e2030", accent: "#c6a0f6", text: "#cad3f5" },
  mocha: { label: "Mocha", dark: true, base: "#1e1e2e", mantle: "#181825", accent: "#cba6f7", text: "#cdd6f4" },
};

export const ACCENT_LABELS: Record<Accent, string> = {
  rosewater: "Rosewater",
  flamingo: "Flamingo",
  pink: "Pink",
  mauve: "Mauve",
  red: "Red",
  maroon: "Maroon",
  peach: "Peach",
  yellow: "Yellow",
  green: "Green",
  teal: "Teal",
  sky: "Sky",
  sapphire: "Sapphire",
  blue: "Blue",
  lavender: "Lavender",
};
