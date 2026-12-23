/**
 * Global accent-colored ripple for every clickable component.
 *
 * A single delegated listener pair on `document` finds the nearest clickable host
 * (native buttons/links, Kobalte tabs/triggers/switches, role=button rows, clickable
 * cards marked with `data-ripple="host"`, ...) and spawns an expanding ink circle at
 * the pointer position. Keyboard activation (detail === 0) ripples from the center.
 *
 * Hosts are marked with the `data-ripple-host` attribute instead of a class so Solid's
 * reactive `class` bindings cannot overwrite the host styling. `prefers-reduced-motion`
 * is respected in JS and in CSS.
 */

export const RIPPLE_HOST_ATTR = "data-ripple-host";

const CLICKABLE_SELECTOR = [
  "button",
  "a[href]",
  "summary",
  '[role="button"]',
  '[role="tab"]',
  '[role="switch"]',
  '[role="menuitem"]',
  '[role="menuitemradio"]',
  '[role="option"]',
  '[role="checkbox"]',
  '[role="radio"]',
  '[data-ripple="host"]',
  ".switch-root",
  'label:has(> input[type="checkbox"])',
  'label:has(> input[type="radio"])',
].join(", ");

function prefersReducedMotion(): boolean {
  if (typeof window === "undefined") return true;
  return window.matchMedia?.("(prefers-reduced-motion: reduce)").matches ?? false;
}

function findRippleHost(target: EventTarget | null): HTMLElement | null {
  if (!(target instanceof Element)) return null;
  const candidate = target.closest(CLICKABLE_SELECTOR);
  if (!(candidate instanceof HTMLElement)) return null;
  if (candidate.getAttribute("data-ripple") === "off") return null;
  if ((candidate as HTMLButtonElement).disabled) return null;
  if (candidate.getAttribute("aria-disabled") === "true") return null;
  if (candidate.hasAttribute("data-disabled")) return null;
  const labelControl = candidate.matches("label") ? candidate.querySelector("input, select, textarea") : null;
  if (labelControl instanceof HTMLInputElement || labelControl instanceof HTMLButtonElement || labelControl instanceof HTMLSelectElement || labelControl instanceof HTMLTextAreaElement) {
    if (labelControl.disabled) return null;
  }
  return candidate;
}

export interface RipplePoint {
  clientX: number;
  clientY: number;
}

/** Spawn one ink circle on `el` at the given viewport point (0,0 falls back to center). */
export function spawnRipple(el: HTMLElement, event: RipplePoint): void {
  if (typeof document === "undefined" || prefersReducedMotion()) return;
  el.setAttribute(RIPPLE_HOST_ATTR, "");
  const rect = el.getBoundingClientRect();
  const size = Math.max(rect.width, rect.height) * 2.2;
  const hasPoint = event.clientX !== 0 || event.clientY !== 0;
  const clientX = hasPoint ? event.clientX : rect.left + rect.width / 2;
  const clientY = hasPoint ? event.clientY : rect.top + rect.height / 2;
  const ink = document.createElement("span");
  ink.className = "ripple-ink";
  ink.setAttribute("aria-hidden", "true");
  ink.style.width = `${size}px`;
  ink.style.height = `${size}px`;
  ink.style.left = `${clientX - rect.left - size / 2}px`;
  ink.style.top = `${clientY - rect.top - size / 2}px`;
  el.appendChild(ink);
  let removed = false;
  const remove = () => {
    if (removed) return;
    removed = true;
    ink.remove();
  };
  ink.addEventListener("animationend", remove, { once: true });
  window.setTimeout(remove, 900);
}

let installed = false;

/** Install the delegated pointer/keyboard listeners once (call from the app entry). */
export function installGlobalRipple(): void {
  if (installed || typeof document === "undefined") return;
  installed = true;

  document.addEventListener(
    "pointerdown",
    (event) => {
      if (event.pointerType === "mouse" && event.button !== 0) return;
      const host = findRippleHost(event.target);
      if (host) spawnRipple(host, event);
    },
    { capture: true, passive: true },
  );

  // Keyboard activation (Enter/Space) produces a click with detail === 0 and no pointerdown.
  document.addEventListener(
    "click",
    (event) => {
      if (event.detail !== 0) return;
      const host = findRippleHost(event.target);
      if (host) spawnRipple(host, event);
    },
    { capture: true, passive: true },
  );
}
