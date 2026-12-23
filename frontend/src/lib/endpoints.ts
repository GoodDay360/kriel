import { api } from "./api";
import { apiUrl } from "./env";
import type {
  ApiToken,
  ApiTokenCreated,
  AppCreate,
  AppDetail,
  AppMetricsResponse,
  AppSummary,
  AppUpdate,
  AuditEntry,
  AuthResponse,
  CheckExecutableResponse,
  Deploy,
  EnvItemInput,
  EnvVar,
  FsListing,
  Health,
  HostMetricsResponse,
  LogLine,
  Meta,
  MetricRange,
  Release,
  SettingsEnv,
  StateEvent,
  UploadInfo,
} from "./types";

// ---- Auth / meta ----
export const getHealth = () => api.get<Health>("/api/health");
export const getMeta = () => api.get<Meta>("/api/meta");
export const getMe = () => api.get<AuthResponse>("/api/auth/me", { skipAuthHandler: true });
export const postSetup = (username: string, password: string) =>
  api.post<AuthResponse>("/api/auth/setup", { username, password }, { skipAuthHandler: true });
export const postLogin = (username: string, password: string) =>
  api.post<AuthResponse>("/api/auth/login", { username, password }, { skipAuthHandler: true });
export const postLogout = () => api.post<Record<string, never>>("/api/auth/logout", {});
export const postPassword = (current_password: string, new_password: string) =>
  api.post<Record<string, never>>("/api/auth/password", { current_password, new_password });

// ---- Apps ----
export const getApps = () => api.get<AppSummary[]>("/api/apps");
export const getApp = (id: string) => api.get<AppDetail>(`/api/apps/${encodeURIComponent(id)}`);
export const createApp = (body: AppCreate) => api.post<AppDetail>("/api/apps", body);
export const patchApp = (id: string, body: AppUpdate) => api.patch<AppDetail>(`/api/apps/${encodeURIComponent(id)}`, body);
export const deleteApp = (id: string) => api.del<Record<string, never>>(`/api/apps/${encodeURIComponent(id)}`);
export const startApp = (id: string) => api.post<AppDetail>(`/api/apps/${encodeURIComponent(id)}/start`, {});
export const stopApp = (id: string) => api.post<AppDetail>(`/api/apps/${encodeURIComponent(id)}/stop`, {});
export const restartApp = (id: string) => api.post<AppDetail>(`/api/apps/${encodeURIComponent(id)}/restart`, {});
export const getEvents = (id: string, limit = 100) =>
  api.get<StateEvent[]>(`/api/apps/${encodeURIComponent(id)}/events?limit=${limit}`);

// ---- Env vars ----
export const getEnv = (id: string, reveal = false) =>
  api.get<EnvVar[]>(`/api/apps/${encodeURIComponent(id)}/env${reveal ? "?reveal=true" : ""}`);
export const putEnv = (id: string, items: EnvItemInput[]) =>
  api.put<EnvVar[]>(`/api/apps/${encodeURIComponent(id)}/env`, { items });
export const importEnv = (id: string, content: string, replace: boolean) =>
  api.post<EnvVar[]>(`/api/apps/${encodeURIComponent(id)}/env/import`, { content, replace, secrets: false });
export const envExportPath = (id: string) => `/api/apps/${encodeURIComponent(id)}/env/export`;

// ---- Logs / metrics ----
export const getLogs = (id: string, params: { stream?: string; search?: string; limit?: number } = {}) => {
  const q = new URLSearchParams();
  if (params.stream) q.set("stream", params.stream);
  if (params.search) q.set("search", params.search);
  if (params.limit != null) q.set("limit", String(params.limit));
  const qs = q.toString();
  return api.get<LogLine[]>(`/api/apps/${encodeURIComponent(id)}/logs${qs ? `?${qs}` : ""}`);
};
export const logsDownloadPath = (id: string, params: { stream?: string; search?: string } = {}) => {
  const q = new URLSearchParams();
  if (params.stream) q.set("stream", params.stream);
  if (params.search) q.set("search", params.search);
  const qs = q.toString();
  return `/api/apps/${encodeURIComponent(id)}/logs/download${qs ? `?${qs}` : ""}`;
};
export const logsStreamUrl = (id: string, params: { stream?: string; search?: string } = {}) => {
  const q = new URLSearchParams();
  if (params.stream) q.set("stream", params.stream);
  if (params.search) q.set("search", params.search);
  const qs = q.toString();
  return apiUrl(`/api/apps/${encodeURIComponent(id)}/logs/stream${qs ? `?${qs}` : ""}`);
};
export const streamUrl = () => apiUrl("/api/stream");

export const getMetrics = (id: string, range: MetricRange) =>
  api.get<AppMetricsResponse>(`/api/apps/${encodeURIComponent(id)}/metrics?range=${range}`);
export const getHostMetrics = (range: MetricRange) =>
  api.get<HostMetricsResponse>(`/api/host/metrics?range=${range}`);

// ---- Deploys / releases ----
export const fetchDeployUrl = (
  url: string,
  kind: "executable" | "archive" = "executable",
  filename?: string,
  signal?: AbortSignal,
) => api.post<UploadInfo>("/api/deploys/fetch-url", { url, kind, ...(filename ? { filename } : {}) }, { signal });
export const startDeploy = (id: string, body: { upload_id: string; entrypoint?: string; note?: string }) =>
  api.post<Deploy>(`/api/apps/${encodeURIComponent(id)}/deploys`, body);
export const startPathDeploy = (id: string, body: { path: string; note?: string }) =>
  api.post<Deploy>(`/api/apps/${encodeURIComponent(id)}/deploys/path`, body);
export const rollbackApp = (id: string, releaseId: string) =>
  api.post<Deploy>(`/api/apps/${encodeURIComponent(id)}/rollback/${encodeURIComponent(releaseId)}`, {});
export const getDeploys = (id: string, limit = 50) =>
  api.get<Deploy[]>(`/api/apps/${encodeURIComponent(id)}/deploys?limit=${limit}`);
export const getDeploy = (id: string, deployId: string) =>
  api.get<Deploy>(`/api/apps/${encodeURIComponent(id)}/deploys/${encodeURIComponent(deployId)}`);
export const getReleases = (id: string) => api.get<Release[]>(`/api/apps/${encodeURIComponent(id)}/releases`);

// ---- Settings, tokens, audit, fs, systemd ----
export const getTokens = () => api.get<ApiToken[]>("/api/tokens");
export const createToken = (name: string, scopes: string[] = ["deploy"]) =>
  api.post<ApiTokenCreated>("/api/tokens", { name, scopes });
export const revokeToken = (id: string) => api.del<Record<string, never>>(`/api/tokens/${encodeURIComponent(id)}`);
export const getAudit = (limit = 100) => api.get<AuditEntry[]>(`/api/audit?limit=${limit}`);
export const getSettingsEnv = () => api.get<SettingsEnv>("/api/settings/env");
export const listFs = (path?: string) =>
  api.get<FsListing>(`/api/fs/list${path ? `?path=${encodeURIComponent(path)}` : ""}`);
export const checkExecutable = (path: string) =>
  api.post<CheckExecutableResponse>("/api/fs/check-executable", { path });
