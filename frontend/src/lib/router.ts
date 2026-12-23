export type MetricRange = "15m" | "1h" | "24h" | "7d";

export const APP_TABS = ["overview", "metrics", "logs", "deploys", "settings", "events"] as const;
export type AppTab = (typeof APP_TABS)[number];

export interface OverviewRoute {
  name: "overview";
  path: "/";
  search: string;
}
export interface NewAppRoute {
  name: "new-app";
  path: "/apps/new";
  search: string;
}
export interface SettingsRoute {
  name: "settings";
  path: "/settings";
  search: string;
}
export interface AppRoute {
  name: "app";
  path: string;
  id: string;
  tab: AppTab;
  search: string;
}
export interface NotFoundRoute {
  name: "not-found";
  path: string;
  search: string;
}
export type Route = OverviewRoute | NewAppRoute | SettingsRoute | AppRoute | NotFoundRoute;

export function isAppTab(value: string | null | undefined): value is AppTab {
  return !!value && (APP_TABS as readonly string[]).includes(value);
}

export function parseRoute(pathname: string, search = ""): Route {
  const clean = pathname.replace(/\/+$/, "") || "/";
  const params = new URLSearchParams(search);
  if (clean === "/") return { name: "overview", path: clean, search };
  if (clean === "/apps/new") return { name: "new-app", path: clean, search };
  if (clean === "/settings") return { name: "settings", path: clean, search };
  const m = /^\/apps\/([^/]+)$/.exec(clean);
  if (m) {
    const id = decodeURIComponent(m[1]);
    const tabParam = params.get("tab");
    const tab: AppTab = isAppTab(tabParam) ? tabParam : "overview";
    return { name: "app", path: `/apps/${encodeURIComponent(id)}`, id, tab, search };
  }
  return { name: "not-found", path: clean, search };
}

export function appPath(id: string, tab: AppTab = "overview"): string {
  const base = `/apps/${encodeURIComponent(id)}`;
  return tab === "overview" ? base : `${base}?tab=${tab}`;
}

export const ROUTES = {
  overview: "/",
  newApp: "/apps/new",
  settings: "/settings",
  app: appPath,
} as const;
