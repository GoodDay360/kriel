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
export interface NewServiceRoute {
  name: "new-service";
  path: "/services/new";
  search: string;
}
export interface GameNewRoute {
  name: "game-new";
  path: "/games/new";
  search: string;
}
export interface GameLoaderRoute {
  name: "game-loader";
  path: string;
  game: string;
  search: string;
}
export interface GameInstallRoute {
  name: "game-install";
  path: string;
  game: string;
  loader: string;
  search: string;
}
export interface GameRoute {
  name: "game";
  path: string;
  id: string;
  tab: "console" | "files" | "mods" | "backups" | "settings";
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
export type Route =
  | OverviewRoute
  | NewAppRoute
  | NewServiceRoute
  | GameNewRoute
  | GameLoaderRoute
  | GameInstallRoute
  | GameRoute
  | SettingsRoute
  | AppRoute
  | NotFoundRoute;

export function isAppTab(value: string | null | undefined): value is AppTab {
  return !!value && (APP_TABS as readonly string[]).includes(value);
}

function safeDecode(segment: string): string {
  try {
    return decodeURIComponent(segment);
  } catch {
    return segment;
  }
}

export function parseRoute(pathname: string, search = ""): Route {
  const clean = pathname.replace(/\/+$/, "") || "/";
  const params = new URLSearchParams(search);
  if (clean === "/") return { name: "overview", path: clean, search };
  if (clean === "/apps/new") return { name: "new-app", path: clean, search };
  if (clean === "/services/new") return { name: "new-service", path: clean, search };
  if (clean === "/games/new") return { name: "game-new", path: clean, search };
  const gil = /^\/games\/new\/([^/]+)\/([^/]+)$/.exec(clean);
  if (gil) return { name: "game-install", path: clean, game: safeDecode(gil[1]), loader: safeDecode(gil[2]), search };
  const gl = /^\/games\/new\/([^/]+)$/.exec(clean);
  if (gl) return { name: "game-loader", path: clean, game: safeDecode(gl[1]), search };
  const gm = /^\/games\/([^/]+)$/.exec(clean);
  if (gm) {
    const id = safeDecode(gm[1]);
    const tabParam = params.get("tab");
    const tab = tabParam === "files" || tabParam === "mods" || tabParam === "backups" || tabParam === "settings" ? tabParam : "console";
    return { name: "game", path: `/games/${encodeURIComponent(id)}`, id, tab, search };
  }
  if (clean === "/settings") return { name: "settings", path: clean, search };
  const m = /^\/apps\/([^/]+)$/.exec(clean);
  if (m) {
    const id = safeDecode(m[1]);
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

export function gamePath(id: string, tab: GameRoute["tab"] = "console"): string {
  const base = `/games/${encodeURIComponent(id)}`;
  return tab === "console" ? base : `${base}?tab=${tab}`;
}

export const ROUTES = {
  overview: "/",
  newService: "/services/new",
  newApp: "/apps/new",
  gameNew: "/games/new",
  settings: "/settings",
  app: appPath,
  game: gamePath,
} as const;
