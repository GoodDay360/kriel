import { createSignal } from "solid-js";
import { env } from "./env";
import { initTheme, type Accent, type Flavor, type ResolvedThemeConfig, type ThemeController } from "./theme";

export interface ThemeState {
  flavor: Flavor;
  accent: Accent;
  followsSystem: boolean;
  defaults: ResolvedThemeConfig;
}

const [themeState, setThemeState] = createSignal<ThemeState>({
  flavor: "mocha",
  accent: "mauve",
  followsSystem: true,
  defaults: { defaultFlavor: "auto", defaultAccent: "mauve" },
});

export { themeState };

let controller: ThemeController | null = null;

function refresh(): void {
  if (controller) setThemeState(controller.current());
}

export function initThemeRuntime(): void {
  if (controller) return;
  controller = initTheme({ flavorRaw: env.defaultFlavor, accentRaw: env.defaultAccent });
  refresh();
  // React to system changes reflected by the controller (no saved flavor).
  window.matchMedia?.("(prefers-color-scheme: dark)").addEventListener?.("change", () => queueMicrotask(refresh));
}

export function setThemeFlavor(flavor: Flavor): void {
  controller?.setFlavor(flavor);
  refresh();
}

export function setThemeAccent(accent: Accent): void {
  controller?.setAccent(accent);
  refresh();
}

export function useSystemFlavor(): void {
  controller?.useSystemFlavor();
  refresh();
}

export function resetTheme(): void {
  controller?.reset();
  refresh();
}
