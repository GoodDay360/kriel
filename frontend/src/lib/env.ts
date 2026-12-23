// The ONLY module allowed to read import.meta.env.
// All app code must go through the typed `env` object exported here.

export interface RawFrontendEnv {
  VITE_API_BASE_URL?: string;
  VITE_DEFAULT_FLAVOR?: string;
  VITE_DEFAULT_ACCENT?: string;
  VITE_DEV_PROXY_TARGET?: string;
}

export interface FrontendEnv {
  /** Backend API base URL; empty string means same origin as the page. */
  apiBaseUrl: string;
  /** Raw VITE_DEFAULT_FLAVOR ("auto" or a flavor name). Validated by theme.ts. */
  defaultFlavor: string;
  /** Raw VITE_DEFAULT_ACCENT. Validated by theme.ts. */
  defaultAccent: string;
}

/** Pure parser: trims values and strips trailing slashes from the API base URL. */
export function parseFrontendEnv(raw: RawFrontendEnv): FrontendEnv {
  const apiBaseUrl = (raw.VITE_API_BASE_URL ?? "").trim().replace(/\/+$/, "");
  return {
    apiBaseUrl,
    defaultFlavor: (raw.VITE_DEFAULT_FLAVOR ?? "auto").trim() || "auto",
    defaultAccent: (raw.VITE_DEFAULT_ACCENT ?? "mauve").trim() || "mauve",
  };
}

/** Pure URL join for API paths. Keeps protocol-relative and absolute URLs intact. */
export function joinApiUrl(baseUrl: string, path: string): string {
  const base = baseUrl.trim().replace(/\/+$/, "");
  const suffix = path.startsWith("/") ? path : `/${path}`;
  if (!base) return suffix;
  return `${base}${suffix}`;
}

/** Returns true for absolute http(s) URLs or protocol-relative URLs. */
export function isAbsoluteUrl(url: string): boolean {
  return /^https?:\/\//i.test(url) || url.startsWith("//");
}

export const env: FrontendEnv = parseFrontendEnv({
  VITE_API_BASE_URL: import.meta.env.VITE_API_BASE_URL,
  VITE_DEFAULT_FLAVOR: import.meta.env.VITE_DEFAULT_FLAVOR,
  VITE_DEFAULT_ACCENT: import.meta.env.VITE_DEFAULT_ACCENT,
});

/** Join a path onto the configured API base URL. */
export function apiUrl(path: string): string {
  return joinApiUrl(env.apiBaseUrl, path);
}
