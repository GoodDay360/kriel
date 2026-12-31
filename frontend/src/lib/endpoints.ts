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
  EasyHorizonVersionsResponse,
  EnvItemInput,
  EnvVar,
  FsListing,
  GameBackupsResponse,
  GameCreate,
  GameFileActionResponse,
  GameFileListing,
  GameFileRead,
  GameMeta,
  GameModInfo,
  GameServerDetail,
  GameServerSummary,
  GameUpdate,
  Health,
  HostMetricsResponse,
  LoaderVersionsResponse,
  LogLine,
  McVersionsResponse,
  Meta,
  MetricRange,
  ModSearchResponse,
  ModsUpdateResponse,
  Release,
  SettingsEnv,
  StateEvent,
  UpdateInfo,
  UpdateInstallResponse,
  UploadInfo,
  UserAccount,
  UserPermissions,
  UserUpdate,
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

// ---- Sub-users ----
export const getUsers = () => api.get<UserAccount[]>("/api/users");
export const createUser = (username: string, password: string, permissions: UserPermissions) =>
  api.post<UserAccount>("/api/users", { username, password, ...permissions });
export const updateUser = (username: string, body: UserUpdate) =>
  api.patch<UserAccount>(`/api/users/${encodeURIComponent(username)}`, body);
export const deleteUser = (username: string) =>
  api.del<Record<string, never>>(`/api/users/${encodeURIComponent(username)}`);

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
export const getUpdateInfo = () => api.get<UpdateInfo>("/api/update");
export const checkUpdate = () => api.post<UpdateInfo>("/api/update/check", {});
export const installUpdate = () => api.post<UpdateInstallResponse>("/api/update/install", {});
export const listFs = (path?: string) =>
  api.get<FsListing>(`/api/fs/list${path ? `?path=${encodeURIComponent(path)}` : ""}`);
export const checkExecutable = (path: string) =>
  api.post<CheckExecutableResponse>("/api/fs/check-executable", { path });


// ---- Game services ----
export const getGameMeta = () => api.get<GameMeta>("/api/games/meta");
export const getMcVersions = () => api.get<McVersionsResponse>("/api/games/minecraft/versions");
export const getMcLoaders = (version: string) =>
  api.get<LoaderVersionsResponse>(`/api/games/minecraft/versions/${encodeURIComponent(version)}/loaders`);
export const getEasyHorizonVersions = (refresh = false) =>
  api.get<EasyHorizonVersionsResponse>(`/api/games/easy-horizon/versions${refresh ? "?refresh=1" : ""}`);
export const getGames = () => api.get<GameServerSummary[]>("/api/games");
export const getGame = (id: string) => api.get<GameServerDetail>(`/api/games/${encodeURIComponent(id)}`);
export const createGame = (body: GameCreate) => api.post<GameServerDetail>("/api/games", body);
export const updateGame = (id: string, body: GameUpdate) => api.patch<GameServerDetail>(`/api/games/${encodeURIComponent(id)}`, body);
export const deleteGame = (id: string) => api.del<Record<string, never>>(`/api/games/${encodeURIComponent(id)}`);
export const startGame = (id: string) => api.post<GameServerDetail>(`/api/games/${encodeURIComponent(id)}/start`, {});
export const stopGame = (id: string) => api.post<GameServerDetail>(`/api/games/${encodeURIComponent(id)}/stop`, {});
export const restartGame = (id: string) => api.post<GameServerDetail>(`/api/games/${encodeURIComponent(id)}/restart`, {});
export const killGame = (id: string) => api.post<GameServerDetail>(`/api/games/${encodeURIComponent(id)}/kill`, {});
export const updateHorizonServer = (id: string, version?: string, release?: string) =>
  api.post<GameServerDetail>(`/api/games/${encodeURIComponent(id)}/update-horizon`, {
    ...(version ? { version } : {}),
    ...(release ? { release } : {}),
  });
export const sendGameConsole = (id: string, command: string) =>
  api.post<Record<string, never>>(`/api/games/${encodeURIComponent(id)}/console`, { command });

export const getGameMods = (id: string, check = false) =>
  api.get<GameModInfo[]>(`/api/games/${encodeURIComponent(id)}/mods${check ? "?check=1" : ""}`);
export const searchGameMods = (id: string, q: string, limit = 20, includeAll = false) =>
  api.get<ModSearchResponse>(
    `/api/games/${encodeURIComponent(id)}/mods/search?q=${encodeURIComponent(q)}&limit=${limit}${includeAll ? "&all=1" : ""}`,
  );
export const installGameMod = (id: string, project_id: string) =>
  api.post<GameModInfo>(`/api/games/${encodeURIComponent(id)}/mods`, { project_id });
export const uploadGameMod = (id: string, file: File) =>
  api.post<GameModInfo>(
    `/api/games/${encodeURIComponent(id)}/mods/upload?name=${encodeURIComponent(file.name)}`,
    file,
  );
export const updateGameMods = (id: string, project_ids?: string[]) =>
  api.post<ModsUpdateResponse>(`/api/games/${encodeURIComponent(id)}/mods/update`, project_ids ? { project_ids } : {});
export const deleteGameMod = (id: string, project_id: string) =>
  api.del<Record<string, never>>(`/api/games/${encodeURIComponent(id)}/mods/${encodeURIComponent(project_id)}`);
export const patchGameMod = (id: string, project_id: string, auto_update: boolean) =>
  api.patch<GameModInfo>(`/api/games/${encodeURIComponent(id)}/mods/${encodeURIComponent(project_id)}`, { auto_update });

export const listGameFiles = (id: string, path = "") =>
  api.get<GameFileListing>(`/api/games/${encodeURIComponent(id)}/files?path=${encodeURIComponent(path)}`);
export const readGameFile = (id: string, path: string) =>
  api.get<GameFileRead>(`/api/games/${encodeURIComponent(id)}/files/read?path=${encodeURIComponent(path)}`);
export const writeGameFile = (id: string, path: string, content: string) =>
  api.put<GameFileActionResponse>(`/api/games/${encodeURIComponent(id)}/files/write`, { path, content });
export const makeGameDir = (id: string, path: string) =>
  api.post<GameFileActionResponse>(`/api/games/${encodeURIComponent(id)}/files/mkdir`, { path });
export const renameGameFile = (id: string, from: string, to: string) =>
  api.post<GameFileActionResponse>(`/api/games/${encodeURIComponent(id)}/files/rename`, { from, to });
export const removeGameFile = (id: string, path: string) =>
  api.del<GameFileActionResponse>(`/api/games/${encodeURIComponent(id)}/files?path=${encodeURIComponent(path)}`);
export const extractGameFile = (id: string, path: string, target?: string) =>
  api.post<GameFileActionResponse>(`/api/games/${encodeURIComponent(id)}/files/extract`, { path, target: target ?? null });
export const uploadGameFile = (id: string, dir: string, file: File) =>
  api.post<GameFileActionResponse>(
    `/api/games/${encodeURIComponent(id)}/files/upload?path=${encodeURIComponent(dir)}&filename=${encodeURIComponent(file.name)}`,
    file,
  );
export const gameFileDownloadPath = (id: string, path: string) =>
  `/api/games/${encodeURIComponent(id)}/files/download?path=${encodeURIComponent(path)}`;
export const uploadGameWorld = (id: string, file: File, name = "world") =>
  api.post<GameFileActionResponse>(
    `/api/games/${encodeURIComponent(id)}/world?name=${encodeURIComponent(name)}`,
    file,
  );


// ---- Game backups ----
export const getGameBackups = (id: string) =>
  api.get<GameBackupsResponse>(`/api/games/${encodeURIComponent(id)}/backups`);
export const runGameBackup = (id: string) =>
  api.post<GameBackupsResponse>(`/api/games/${encodeURIComponent(id)}/backups`, {});
export const deleteGameBackup = (id: string, filename: string) =>
  api.del<Record<string, never>>(`/api/games/${encodeURIComponent(id)}/backups/${encodeURIComponent(filename)}`);
export const gameBackupDownloadPath = (id: string, filename: string) =>
  `/api/games/${encodeURIComponent(id)}/backups/${encodeURIComponent(filename)}/download`;
