import { describe, expect, it } from "vitest";
import {
  ACCENTS,
  FLAVORS,
  isAccent,
  isFlavor,
  normalizeAccent,
  normalizeFlavorPreference,
  parseThemeDefaults,
  readStoredTheme,
  resolveFlavor,
  serializeStoredTheme,
} from "./theme";

describe("theme helpers", () => {
  it("lists all four Catppuccin flavors and fourteen accents", () => {
    expect([...FLAVORS]).toEqual(["latte", "frappe", "macchiato", "mocha"]);
    expect(ACCENTS).toHaveLength(14);
    expect(ACCENTS).toContain("mauve");
    expect(ACCENTS).toContain("lavender");
  });

  it("validates flavors and accents", () => {
    expect(isFlavor("latte")).toBe(true);
    expect(isFlavor("mocha")).toBe(true);
    expect(isFlavor("auto")).toBe(false);
    expect(isFlavor("dracula")).toBe(false);
    expect(isAccent("rosewater")).toBe(true);
    expect(isAccent("cyan")).toBe(false);
  });

  it("normalizes env defaults with safe fallbacks", () => {
    expect(normalizeFlavorPreference("auto")).toBe("auto");
    expect(normalizeFlavorPreference(" Mocha ")).toBe("mocha");
    expect(normalizeFlavorPreference("")).toBe("auto");
    expect(normalizeFlavorPreference(undefined)).toBe("auto");
    expect(normalizeFlavorPreference("nonsense")).toBe("auto");
    expect(normalizeAccent("Teal")).toBe("teal");
    expect(normalizeAccent("")).toBe("mauve");
    expect(normalizeAccent("neon")).toBe("mauve");
  });

  it("resolves auto flavor from system light/dark", () => {
    expect(resolveFlavor("auto", true)).toBe("mocha");
    expect(resolveFlavor("auto", false)).toBe("latte");
    expect(resolveFlavor("frappe", true)).toBe("frappe");
    expect(resolveFlavor("latte", true)).toBe("latte");
  });

  it("parses stored theme JSON defensively", () => {
    expect(readStoredTheme(null)).toBeNull();
    expect(readStoredTheme("not json")).toBeNull();
    expect(readStoredTheme("{}")).toBeNull();
    expect(readStoredTheme(JSON.stringify({ flavor: "latte", accent: "sky" }))).toEqual({ flavor: "latte", accent: "sky" });
    expect(readStoredTheme(JSON.stringify({ flavor: "bogus", accent: "pink" }))).toEqual({ accent: "pink" });
  });

  it("round-trips stored theme serialization", () => {
    const raw = serializeStoredTheme({ flavor: "macchiato", accent: "peach" });
    expect(readStoredTheme(raw)).toEqual({ flavor: "macchiato", accent: "peach" });
    expect(serializeStoredTheme({})).toBe("{}");
  });

  it("parses theme defaults into resolved config", () => {
    expect(parseThemeDefaults({ flavorRaw: "auto", accentRaw: "mauve" })).toEqual({
      defaultFlavor: "auto",
      defaultAccent: "mauve",
    });
    expect(parseThemeDefaults({ flavorRaw: "frappe", accentRaw: "unknown" })).toEqual({
      defaultFlavor: "frappe",
      defaultAccent: "mauve",
    });
  });
});
