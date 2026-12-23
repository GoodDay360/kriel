import { createSignal } from "solid-js";
import { type Route, parseRoute } from "./router";

export interface LocationState {
  pathname: string;
  search: string;
  hash: string;
  route: Route;
}

function currentLocation(): LocationState {
  const { pathname, search, hash } = window.location;
  return { pathname, search, hash, route: parseRoute(pathname, search) };
}

const [location, setLocation] = createSignal<LocationState>(currentLocation());

export { location };

export function syncLocation(): void {
  setLocation(currentLocation());
}

export function navigate(to: string, opts: { replace?: boolean } = {}): void {
  const url = new URL(to, window.location.origin);
  const target = url.pathname + url.search + url.hash;
  const current = window.location.pathname + window.location.search + window.location.hash;
  if (target !== current) {
    if (opts.replace) window.history.replaceState(null, "", target);
    else window.history.pushState(null, "", target);
  }
  syncLocation();
}

export function navigateToApp(id: string, tab?: string, opts?: { replace?: boolean }): void {
  const base = `/apps/${encodeURIComponent(id)}`;
  navigate(tab && tab !== "overview" ? `${base}?tab=${encodeURIComponent(tab)}` : base, opts);
}

export function listenPopState(): () => void {
  const handler = () => syncLocation();
  window.addEventListener("popstate", handler);
  return () => window.removeEventListener("popstate", handler);
}

/** Intercept plain left-clicks on same-origin anchor links for SPA navigation. */
export function handleLinkClick(event: MouseEvent, href: string): void {
  if (event.defaultPrevented) return;
  if (event.button !== 0 || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
  event.preventDefault();
  navigate(href);
}
