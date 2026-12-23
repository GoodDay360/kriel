import { createEffect, createMemo, createSignal, For, Show } from "solid-js";
import { createMutation, createQuery, useQueryClient } from "@tanstack/solid-query";
import {
  checkExecutable,
  fetchDeployUrl,
  getDeploy,
  getDeploys,
  getReleases,
  rollbackApp,
  startDeploy,
  startPathDeploy,
} from "../../lib/endpoints";
import { ApiError, errorMessage, uploadDeploy } from "../../lib/api";
import type { AppDetail, Deploy, ExecutableInfo, Release, UploadInfo } from "../../lib/types";
import { confirmDialog } from "../../lib/confirm";
import { toast, toastError } from "../../lib/toast";
import { Badge, Button, Card, CardHeader, ErrorBox, Skeleton } from "../../components/ui";
import { Icon } from "../../components/icons";
import { PathBrowser } from "../../components/PathBrowser";
import { formatBytes, formatDateTime, formatTime, timeAgo, truncateMiddle } from "../../lib/format";
import { meta } from "../../lib/session";

function DeployStatusBadge(props: { status: string }): any {
  return (
    <Badge tone={props.status === "succeeded" ? "green" : props.status === "failed" ? "red" : "blue"}>
      <Show when={props.status === "running"}>
        <span class="spinner" style={{ width: "9px", height: "9px", "border-width": "1.5px" }} />
      </Show>
      {props.status}
    </Badge>
  );
}

function ExecutableBadges(props: { exe: ExecutableInfo }): any {
  return (
    <span class="inline-flex flex-wrap items-center gap-1">
      <Badge>{props.exe.format}{props.exe.arch ? ` / ${props.exe.arch}` : ""}</Badge>
      <Show when={props.exe.compatible}>
        <Badge tone="green">compatible</Badge>
      </Show>
      <Show when={!props.exe.compatible}>
        <Badge tone="red">incompatible</Badge>
      </Show>
      <Show when={props.exe.recommended}>
        <Badge tone="accent">recommended</Badge>
      </Show>
    </span>
  );
}

function DeployLogView(props: { deploy: Deploy | undefined; loading?: boolean }): any {
  let logEl: HTMLDivElement | undefined;
  const lineCount = createMemo(() => props.deploy?.log.length ?? 0);
  createEffect(() => {
    const d = props.deploy;
    lineCount();
    if (d && d.status === "running" && logEl) {
      requestAnimationFrame(() => {
        if (logEl) logEl.scrollTop = logEl.scrollHeight;
      });
    }
  });

  return (
    <Show when={props.deploy} fallback={<Show when={props.loading}><div class="flex flex-col gap-2"><Skeleton style={{ height: "22px", width: "180px" }} /><Skeleton style={{ height: "140px" }} /></div></Show>}>
      {(deploy) => (
        <div class="flex flex-col gap-2.5">
          <div class="flex flex-wrap items-center gap-2">
            <DeployStatusBadge status={deploy().status} />
            <Badge tone={deploy().action === "rollback" ? "peach" : "accent"}>{deploy().action}</Badge>
            <Show when={deploy().release_version != null}>
              <span class="mono text-[12.5px]">v{deploy().release_version}</span>
            </Show>
            <span class="text-[12px] hint">
              started {formatTime(deploy().created_at)} ({timeAgo(deploy().created_at)})
            </span>
            <Show when={deploy().finished_at}>
              <span class="text-[12px] hint">· finished {formatTime(deploy().finished_at)}</span>
            </Show>
            <span class="mono text-[11px] ml-auto" style={{ color: "var(--text-faint)" }}>
              {deploy().id}
            </span>
          </div>
          <Show when={deploy().note}>
            <div class="text-[12.5px]">
              <span class="hint">Note:</span> {deploy().note}
            </div>
          </Show>
          <Show when={deploy().error}>
            <div class="callout callout-danger" role="alert">
              <Icon name="alert" size={15} class="mt-0.5 shrink-0" />
              <span class="mono text-[12px] break-all">{deploy().error}</span>
            </div>
          </Show>
          <Show when={deploy().status === "running"}>
            <div class="flex items-center gap-2 text-[12px] hint">
              <span class="spinner" style={{ width: "12px", height: "12px" }} />
              Deploying and verifying health — refreshing every second…
            </div>
          </Show>
          <div ref={logEl} class="log-view" style={{ "max-height": "260px", "min-height": "64px" }} tabindex="0" role="log" aria-label="Deploy log">
            <Show when={deploy().log.length > 0} fallback={<div class="px-3 py-2 hint text-[12px]">No log output yet.</div>}>
              <For each={deploy().log}>
                {(l) => (
                  <div class="log-line" data-stream="stdout">
                    <span class="log-ts">{formatTime(l.at)}</span>
                    <span
                      class="log-text flex-1 min-w-0"
                      style={{ color: deploy().status === "failed" && /error|fail|fatal/i.test(l.line) ? "var(--ctp-red)" : undefined }}
                    >
                      {l.line}
                    </span>
                  </div>
                )}
              </For>
            </Show>
          </div>
        </div>
      )}
    </Show>
  );
}

function ReleaseRow(props: { release: Release; onRollback: (r: Release) => void; rollingBack: boolean }): any {
  const r = () => props.release;
  // For path releases, a file mtime newer than when the release was recorded
  // means the executable on disk changed after it was deployed.
  const fileChanged = () => r().source_type === "path" && r().mtime != null && r().mtime! > r().created_at + 2000;
  return (
    <tr>
      <td>
        <div class="flex items-center gap-1.5 flex-wrap">
          <span class="mono font-semibold">v{r().version}</span>
          <Show when={r().active}>
            <Badge tone="green">active</Badge>
          </Show>
          <Show when={r().missing}>
            <Badge tone="red" title="The source executable path no longer exists">
              file missing
            </Badge>
          </Show>
          <Show when={fileChanged()}>
            <Badge tone="yellow" title={`File on disk was modified at ${formatDateTime(r().mtime)}, after this release (${formatDateTime(r().created_at)}) was recorded.`}>
              file changed on disk
            </Badge>
          </Show>
        </div>
        <Show when={r().mtime != null}>
          <div class="text-[11.5px] hint mt-1" title={formatDateTime(r().mtime)}>
            file modified {timeAgo(r().mtime)}
            <Show when={fileChanged()}> · differs from deploy time</Show>
          </div>
        </Show>
      </td>
      <td>
        <span class="mono text-[12px] break-all">{r().executable_rel ? `${r().source_type}: ${r().executable_rel}` : `${r().source_type}: ${r().executable_path ?? "—"}`}</span>
      </td>
      <td class="mono text-[12px] whitespace-nowrap">{formatBytes(r().size)}</td>
      <td class="whitespace-nowrap text-[12px]">
        {formatDateTime(r().created_at)}
        <div class="hint">{timeAgo(r().created_at)}</div>
      </td>
      <td>
        <Show when={!r().active}>
          <Button
            size="sm"
            icon="history"
            loading={props.rollingBack}
            disabled={r().missing}
            onClick={() => props.onRollback(r())}
            title={r().missing ? "Cannot roll back: file missing" : "Roll back to this release"}
          >
            Rollback
          </Button>
        </Show>
        <Show when={r().active}>
          <span class="hint text-[12px]">in use</span>
        </Show>
      </td>
    </tr>
  );
}

export function DeploysTab(props: { app: AppDetail }): any {
  const qc = useQueryClient();
  const appId = props.app.id;

  const [mode, setMode] = createSignal<"upload" | "path">("upload");
  const [pendingFile, setPendingFile] = createSignal<File | null>(null);
  const [kind, setKind] = createSignal<"executable" | "archive">("executable");
  const [uploading, setUploading] = createSignal(false);
  const [progress, setProgress] = createSignal<{ loaded: number; total: number } | null>(null);
  const [uploadInfo, setUploadInfo] = createSignal<UploadInfo | null>(null);
  const [uploadError, setUploadError] = createSignal<string | null>(null);
  const [urlInput, setUrlInput] = createSignal("");
  const [entrypoint, setEntrypoint] = createSignal("");
  const [uploadNote, setUploadNote] = createSignal("");
  const [dragging, setDragging] = createSignal(false);
  let fileInput!: HTMLInputElement;
  let abortCtrl: AbortController | null = null;

  const [selectedPath, setSelectedPath] = createSignal<string | null>(null);
  const [pathExe, setPathExe] = createSignal<ExecutableInfo | null>(null);
  const [pathChecking, setPathChecking] = createSignal(false);
  const [pathCheckError, setPathCheckError] = createSignal<string | null>(null);
  const [pathNote, setPathNote] = createSignal("");

  const [activeDeployId, setActiveDeployId] = createSignal<string | null>(null);
  const [selectedDeployId, setSelectedDeployId] = createSignal<string | null>(null);
  let handledTerminal = new Set<string>();
  const [rollingBackId, setRollingBackId] = createSignal<string | null>(null);

  const releasesQ = createQuery(() => ({
    queryKey: ["releases", appId],
    queryFn: () => getReleases(appId),
    refetchInterval: 15000,
  }));
  const deploysQ = createQuery(() => ({
    queryKey: ["deploys", appId],
    queryFn: () => getDeploys(appId, 50),
    refetchInterval: 15000,
  }));
  const activeQ = createQuery(() => ({
    queryKey: ["deploy", appId, activeDeployId()],
    queryFn: () => getDeploy(appId, activeDeployId()!),
    enabled: !!activeDeployId(),
    refetchInterval: (query) => (query.state.data?.status === "running" ? 1000 : false),
  }));
  const selectedQ = createQuery(() => ({
    queryKey: ["deploy", appId, selectedDeployId()],
    queryFn: () => getDeploy(appId, selectedDeployId()!),
    enabled: !!selectedDeployId(),
    refetchInterval: (query) => (query.state.data?.status === "running" ? 1000 : false),
  }));

  // Watch active deploy finishing.
  createEffect(() => {
    const d = activeQ.data;
    if (!d || d.status === "running" || handledTerminal.has(d.id)) return;
    handledTerminal.add(d.id);
    void qc.invalidateQueries({ queryKey: ["deploys", appId] });
    void qc.invalidateQueries({ queryKey: ["releases", appId] });
    void qc.invalidateQueries({ queryKey: ["app", appId] });
    void qc.invalidateQueries({ queryKey: ["apps"] });
    if (d.status === "succeeded") {
      toast.success(`Deploy succeeded${d.release_version != null ? ` — v${d.release_version}` : ""}`, d.action === "rollback" ? "Rollback complete." : undefined);
    } else {
      toast.error("Deploy failed", d.error ?? "Check the deploy log for details.");
    }
  });

  // Also refresh lists when a historical deploy finishes.
  createEffect(() => {
    const d = selectedQ.data;
    if (!d || d.status === "running" || handledTerminal.has(`sel:${d.id}`)) return;
    handledTerminal.add(`sel:${d.id}`);
    void qc.invalidateQueries({ queryKey: ["deploys", appId] });
    void qc.invalidateQueries({ queryKey: ["releases", appId] });
  });

  // ---- Upload flow ----
  const chooseFile = (file: File | null) => {
    if (!file) return;
    const max = meta()?.defaults.max_upload_size;
    if (max && file.size > max) {
      setUploadError(`File is ${formatBytes(file.size)}; the server limit is ${formatBytes(max)}.`);
      return;
    }
    setPendingFile(file);
    setKind(detectKind(file.name));
    setUploadInfo(null);
    setUploadError(null);
    setEntrypoint("");
    setProgress(null);
    abortCtrl?.abort();
  };

  const detectKind = (name: string): "executable" | "archive" => {
    // Local pure helper duplicated check via format module.
    const lower = name.toLowerCase();
    return [".zip", ".tar.gz", ".tgz", ".tar.xz", ".txz", ".tar.bz2", ".tbz2", ".tar"].some((ext) => lower.endsWith(ext)) ? "archive" : "executable";
  };

  const fetchExecutableFromUrl = async () => {
    const raw = urlInput().trim();
    if (!raw) {
      setUploadError("Enter an executable URL (http:// or https://).");
      return;
    }
    if (!/^https?:\/\//i.test(raw)) {
      setUploadError("URL must start with http:// or https://.");
      return;
    }
    if (uploading()) return;
    setUploading(true);
    setUploadError(null);
    setUploadInfo(null);
    setEntrypoint("");
    setProgress(null);
    setPendingFile(null);
    if (fileInput) fileInput.value = "";
    abortCtrl = new AbortController();
    try {
      const info = await fetchDeployUrl(raw, "executable", undefined, abortCtrl.signal);
      setUploadInfo(info);
      setKind("executable");
      const suggested = info.suggested_entrypoint ?? (info.executables.filter((e) => e.compatible).length === 1 ? info.executables.find((e) => e.compatible)!.path : "");
      setEntrypoint(suggested);
    } catch (err) {
      if (!(err instanceof ApiError && err.code === "aborted")) {
        const msg = errorMessage(err);
        setUploadError(msg);
        toastError(err, "URL download failed");
      }
    } finally {
      setUploading(false);
      abortCtrl = null;
    }
  };

  const startUpload = async () => {
    const file = pendingFile();
    if (!file || uploading()) return;
    setUploading(true);
    setUploadError(null);
    setUploadInfo(null);
    setProgress({ loaded: 0, total: file.size });
    abortCtrl = new AbortController();
    try {
      const info = await uploadDeploy(file, {
        kind: kind(),
        filename: file.name,
        onProgress: (loaded, total) => setProgress({ loaded, total }),
        signal: abortCtrl.signal,
      });
      setUploadInfo(info);
      const suggested = info.suggested_entrypoint ?? (info.executables.filter((e) => e.compatible).length === 1 ? info.executables.find((e) => e.compatible)!.path : "");
      setEntrypoint(suggested);
    } catch (err) {
      if (!(err instanceof ApiError && err.code === "aborted")) {
        const msg = errorMessage(err);
        setUploadError(msg);
        toastError(err, "Upload failed");
      }
    } finally {
      setUploading(false);
      abortCtrl = null;
    }
  };

  const cancelUpload = () => {
    abortCtrl?.abort();
  };

  const resetUpload = () => {
    setPendingFile(null);
    setUploadInfo(null);
    setUploadError(null);
    setProgress(null);
    setEntrypoint("");
    setUploadNote("");
    setUrlInput("");
    if (fileInput) fileInput.value = "";
  };

  const onDrop = (e: DragEvent) => {
    e.preventDefault();
    setDragging(false);
    const file = e.dataTransfer?.files?.[0];
    if (file) chooseFile(file);
  };

  const archiveExecutables = () => uploadInfo()?.executables ?? [];
  const selectedExe = () => archiveExecutables().find((e) => e.path === entrypoint());
  const canDeployUpload = () => {
    const info = uploadInfo();
    if (!info) return false;
    if (info.kind === "archive") {
      if (info.executables.length === 0) return false;
      if (!entrypoint()) return false;
      const exe = selectedExe();
      return !!exe && exe.compatible;
    }
    return true;
  };
  const deployHint = () => {
    const info = uploadInfo();
    if (!info || info.kind !== "archive") return null;
    if (info.executables.length === 0) return "This archive contains no executable files. Add the executable to the archive or upload it directly.";
    if (!entrypoint()) return "Select which executable in the archive should be the entrypoint.";
    if (selectedExe() && !selectedExe()!.compatible) return "The selected executable is not compatible with this host.";
    return null;
  };

  const deployUploadMut = createMutation(() => ({
    mutationFn: () => {
      const info = uploadInfo()!;
      return startDeploy(appId, {
        upload_id: info.upload_id,
        ...(info.kind === "archive" && entrypoint() ? { entrypoint: entrypoint() } : {}),
        ...(uploadNote().trim() ? { note: uploadNote().trim() } : {}),
      });
    },
    onSuccess: (deploy) => {
      setActiveDeployId(deploy.id);
      setSelectedDeployId(deploy.id);
      toast.info("Deploy started", deploy.release_version != null ? `Release v${deploy.release_version}` : undefined);
      resetUpload();
      void qc.invalidateQueries({ queryKey: ["deploys", appId] });
    },
    onError: (err) => toastError(err, "Could not start deploy"),
  }));

  // ---- Path flow ----
  const selectPath = async (path: string | null) => {
    setSelectedPath(path);
    setPathExe(null);
    setPathCheckError(null);
    if (!path) return;
    setPathChecking(true);
    try {
      const exe = await checkExecutable(path);
      if (selectedPath() === path) setPathExe(exe);
    } catch (err) {
      if (selectedPath() === path) setPathCheckError(errorMessage(err));
    } finally {
      if (selectedPath() === path) setPathChecking(false);
    }
  };

  const deployPathMut = createMutation(() => ({
    mutationFn: () =>
      startPathDeploy(appId, {
        path: selectedPath()!,
        ...(pathNote().trim() ? { note: pathNote().trim() } : {}),
      }),
    onSuccess: (deploy) => {
      setActiveDeployId(deploy.id);
      setSelectedDeployId(deploy.id);
      toast.info("Deploy started", "Existing executable will be deployed in place.");
      setSelectedPath(null);
      setPathExe(null);
      setPathNote("");
      void qc.invalidateQueries({ queryKey: ["deploys", appId] });
    },
    onError: (err) => toastError(err, "Could not start deploy"),
  }));

  // ---- Rollback ----
  const rollbackMut = createMutation(() => ({
    mutationFn: (releaseId: string) => rollbackApp(appId, releaseId),
    onMutate: (releaseId: string) => setRollingBackId(releaseId),
    onSettled: () => setRollingBackId(null),
    onSuccess: (deploy) => {
      setActiveDeployId(deploy.id);
      setSelectedDeployId(deploy.id);
      toast.info("Rollback started");
      void qc.invalidateQueries({ queryKey: ["deploys", appId] });
      void qc.invalidateQueries({ queryKey: ["releases", appId] });
    },
    onError: (err) => toastError(err, "Could not start rollback"),
  }));

  const askRollback = async (release: Release) => {
    const ok = await confirmDialog({
      title: `Roll back to v${release.version}?`,
      description: `Kriel will start release v${release.version} on a temporary port, switch traffic once it is healthy, and stop the current release. The current release stays in history so you can roll forward again.`,
      confirmLabel: "Start rollback",
      danger: true,
    });
    if (ok) rollbackMut.mutate(release.id);
  };

  const releases = () => releasesQ.data ?? [];
  const deploys = () => deploysQ.data ?? [];

  return (
    <div class="flex flex-col gap-3.5">
      {/* Active deploy progress */}
      <Show when={activeDeployId()}>
        <Card>
          <CardHeader>
            <div class="card-title">
              <Icon name="rocket" size={15} />
              Current deploy
            </div>
            <Button size="sm" variant="ghost" icon="x" onClick={() => setActiveDeployId(null)} title="Hide deploy panel" />
          </CardHeader>
          <div class="p-4">
            <Show when={activeQ.isError}>
              <ErrorBox message={errorMessage(activeQ.error)} onRetry={() => void activeQ.refetch()} />
            </Show>
            <DeployLogView deploy={activeQ.data} loading={activeQ.isPending} />
          </div>
        </Card>
      </Show>

      {/* Deploy new release */}
      <Card>
        <CardHeader>
          <div class="card-title">
            <Icon name="upload" size={15} />
            Deploy a release
          </div>
          <div class="inline-flex rounded-lg p-0.5" style={{ background: "var(--surface0)", border: "1px solid var(--border)" }} role="group" aria-label="Deploy source">
            <button
              type="button"
              class="btn btn-sm"
              aria-pressed={mode() === "upload"}
              onClick={() => setMode("upload")}
              style={{
                background: mode() === "upload" ? "var(--accent)" : "transparent",
                color: mode() === "upload" ? "var(--text-on-accent)" : "var(--text-muted)",
                border: "1px solid transparent",
              }}
            >
              Upload file
            </button>
            <button
              type="button"
              class="btn btn-sm"
              aria-pressed={mode() === "path"}
              onClick={() => setMode("path")}
              style={{
                background: mode() === "path" ? "var(--accent)" : "transparent",
                color: mode() === "path" ? "var(--text-on-accent)" : "var(--text-muted)",
                border: "1px solid transparent",
              }}
            >
              Existing path
            </button>
          </div>
        </CardHeader>
        <div class="p-4">
          <Show when={mode() === "upload"}>
            <div class="flex flex-col gap-3.5">
              <Show when={!uploadInfo()}>
                <div
                  class="dropzone"
                  data-dragging={dragging()}
                  role="button"
                  tabindex="0"
                  aria-label="Choose or drop a file to upload"
                  onClick={() => fileInput?.click()}
                  onKeyDown={(e) => {
                    if (e.key === "Enter" || e.key === " ") {
                      e.preventDefault();
                      fileInput?.click();
                    }
                  }}
                  onDragOver={(e) => {
                    e.preventDefault();
                    setDragging(true);
                  }}
                  onDragLeave={() => setDragging(false)}
                  onDrop={onDrop}
                >
                  <input
                    ref={fileInput}
                    type="file"
                    class="sr-only"
                    onChange={(e) => chooseFile(e.currentTarget.files?.[0] ?? null)}
                    onClick={(e) => e.stopPropagation()}
                  />
                  <div class="flex flex-col items-center gap-1.5 pointer-events-none">
                    <div class="grid place-items-center w-10 h-10 rounded-xl" style={{ background: "var(--accent-soft)", color: "var(--accent)" }}>
                      <Icon name="upload" size={19} />
                    </div>
                    <div class="font-semibold text-[13.5px]">Drop an executable or archive here</div>
                    <div class="hint">or click to browse · archives: .zip, .tar.gz, .tgz, .tar.xz</div>
                    <Show when={meta()?.defaults.max_upload_size}>
                      <div class="hint text-[11.5px]">Max upload size {formatBytes(meta()!.defaults.max_upload_size)}</div>
                    </Show>
                  </div>
                </div>

                <div class="flex flex-col gap-2">
                  <div class="flex items-center gap-2 hint text-[12px]">
                    <span class="h-px flex-1" style={{ background: "var(--border)" }} />
                    or fetch a single executable from a URL
                    <span class="h-px flex-1" style={{ background: "var(--border)" }} />
                  </div>
                  <div class="flex flex-wrap gap-2">
                    <input
                      class="input mono flex-1 min-w-[220px]"
                      type="url"
                      inputmode="url"
                      autocomplete="off"
                      spellcheck={false}
                      placeholder="https://example.com/releases/my-app"
                      aria-label="Executable URL"
                      value={urlInput()}
                      disabled={uploading()}
                      onInput={(e) => setUrlInput(e.currentTarget.value)}
                      onKeyDown={(e) => {
                        if (e.key === "Enter") {
                          e.preventDefault();
                          if (urlInput().trim() && !uploading()) void fetchExecutableFromUrl();
                        }
                      }}
                    />
                    <Button
                      variant="default"
                      icon="download"
                      loading={uploading() && !pendingFile() && !progress()}
                      disabled={uploading() || !urlInput().trim()}
                      onClick={() => void fetchExecutableFromUrl()}
                    >
                      Fetch URL
                    </Button>
                  </div>
                  <div class="hint text-[11.5px]">
                    Kriel downloads the file server-side (http:// or https://) and checks it like an uploaded executable. Max{" "}
                    {formatBytes(meta()?.defaults.max_upload_size ?? 0)}.
                  </div>
                </div>

                <Show when={pendingFile()}>
                  {(file) => (
                    <div class="flex flex-col gap-2.5 rounded-xl p-3" style={{ background: "var(--surface0)", border: "1px solid var(--border)" }}>
                      <div class="flex flex-wrap items-center gap-2">
                        <Icon name="file" size={16} />
                        <span class="font-semibold text-[13px] mono truncate flex-1 min-w-0">{file().name}</span>
                        <Badge>{formatBytes(file().size)}</Badge>
                        <Button size="sm" variant="ghost" icon="x" onClick={() => { setPendingFile(null); setProgress(null); if (fileInput) fileInput.value = ""; }} aria-label="Remove selected file" />
                      </div>
                      <div class="flex flex-wrap items-end gap-2.5">
                        <div class="field">
                          <label class="label" for="upload-kind">File type</label>
                          <select
                            id="upload-kind"
                            class="select"
                            value={kind()}
                            disabled={uploading()}
                            onChange={(e) => setKind(e.currentTarget.value as "executable" | "archive")}
                          >
                            <option value="executable">Single executable</option>
                            <option value="archive">Archive (.zip / .tar.*)</option>
                          </select>
                        </div>
                        <Button variant="primary" icon="upload" loading={uploading()} disabled={uploading()} onClick={() => void startUpload()}>
                          {uploading() ? "Uploading…" : "Upload"}
                        </Button>
                        <Show when={uploading()}>
                          <Button variant="ghost" icon="x" onClick={cancelUpload}>
                            Cancel
                          </Button>
                        </Show>
                      </div>
                      <Show when={uploading() && progress()}>
                        <div>
                          <div class="progress-track">
                            <div
                              class="progress-fill"
                              style={{
                                width: `${progress()!.total > 0 ? Math.min(100, (progress()!.loaded / progress()!.total) * 100) : 0}%`,
                              }}
                            />
                          </div>
                          <div class="hint mono text-[11.5px] mt-1">
                            {formatBytes(progress()!.loaded)} / {formatBytes(progress()!.total)}
                            {progress()!.total > 0 ? ` (${Math.round((progress()!.loaded / progress()!.total) * 100)}%)` : ""}
                          </div>
                        </div>
                      </Show>
                    </div>
                  )}
                </Show>

                <Show when={uploadError()}>
                  <div class="callout callout-danger" role="alert">
                    <Icon name="alert" size={15} class="mt-0.5 shrink-0" />
                    <span>{uploadError()}</span>
                  </div>
                </Show>
              </Show>

              <Show when={uploadInfo()}>
                {(info) => (
                  <div class="flex flex-col gap-3.5">
                    <div class="flex flex-wrap items-center gap-2">
                      <Icon name="check" size={16} />
                      <span class="font-semibold text-[13px]">File ready</span>
                      <Badge tone={info().kind === "archive" ? "blue" : "green"}>{info().kind}</Badge>
                      <span class="mono text-[12px]">{info().filename}</span>
                      <Badge>{formatBytes(info().size)}</Badge>
                      <span class="mono text-[11px] hint" title={info().sha256}>
                        sha256 {truncateMiddle(info().sha256, 20)}
                      </span>
                      <div class="flex-1" />
                      <Button size="sm" variant="ghost" icon="x" onClick={resetUpload}>
                        Replace file
                      </Button>
                    </div>

                    <Show when={info().kind === "archive"}>
                      <div class="grid grid-cols-1 lg:grid-cols-2 gap-3">
                        <div>
                          <div class="section-label mb-1.5">Archive contents ({info().files.length})</div>
                          <div class="rounded-xl border overflow-auto" style={{ "border-color": "var(--border)", "max-height": "200px" }}>
                            <table class="table">
                              <thead>
                                <tr>
                                  <th>Path</th>
                                  <th>Size</th>
                                </tr>
                              </thead>
                              <tbody>
                                <For each={info().files}>
                                  {(f) => (
                                    <tr>
                                      <td>
                                        <span class="inline-flex items-center gap-1.5 mono text-[12px] break-all">
                                          <Icon name={f.kind === "dir" ? "folder" : "file"} size={12} />
                                          {f.path}
                                        </span>
                                        <Show when={f.executable && f.kind === "file"}>
                                          {" "}
                                          <Badge tone="green" class="ml-1">exec</Badge>
                                        </Show>
                                        <Show when={f.kind === "symlink"}>
                                          {" "}
                                          <Badge>symlink</Badge>
                                        </Show>
                                      </td>
                                      <td class="mono text-[11.5px] whitespace-nowrap">{f.kind === "file" ? formatBytes(f.size) : "—"}</td>
                                    </tr>
                                  )}
                                </For>
                              </tbody>
                            </table>
                          </div>
                        </div>
                        <div>
                          <div class="section-label mb-1.5">Executable entrypoint</div>
                          <Show
                            when={info().executables.length > 0}
                            fallback={
                              <div class="callout callout-warn">
                                <Icon name="alert" size={15} class="mt-0.5 shrink-0" />
                                <span>No executables were found in this archive. Kriel needs one entrypoint executable.</span>
                              </div>
                            }
                          >
                            <div class="flex flex-col gap-1.5" role="radiogroup" aria-label="Entrypoint executable">
                              <For each={info().executables}>
                                {(exe) => (
                                  <label
                                    class="flex items-start gap-2.5 p-2.5 rounded-xl cursor-pointer"
                                    style={{
                                      border: `1px solid ${entrypoint() === exe.path ? "var(--accent)" : "var(--border)"}`,
                                      background: entrypoint() === exe.path ? "var(--accent-softer)" : "var(--bg)",
                                      opacity: exe.compatible ? 1 : 0.6,
                                    }}
                                  >
                                    <input
                                      type="radio"
                                      name="entrypoint"
                                      class="checkbox mt-0.5"
                                      value={exe.path}
                                      checked={entrypoint() === exe.path}
                                      disabled={!exe.compatible}
                                      onChange={() => setEntrypoint(exe.path)}
                                    />
                                    <span class="min-w-0 flex-1">
                                      <span class="mono text-[12.5px] block break-all">{exe.path}</span>
                                      <span class="mt-1 inline-flex flex-wrap gap-1 items-center">
                                        <ExecutableBadges exe={exe} />
                                      </span>
                                      <Show when={exe.warning}>
                                        <span class="hint block mt-1" style={{ color: "var(--ctp-yellow)" }}>
                                          {exe.warning}
                                        </span>
                                      </Show>
                                      <Show when={info().suggested_entrypoint === exe.path}>
                                        <span class="hint block mt-0.5">Suggested by Kriel</span>
                                      </Show>
                                    </span>
                                  </label>
                                )}
                              </For>
                            </div>
                          </Show>
                        </div>
                      </div>
                    </Show>

                    <Show when={info().kind === "executable" && info().executables.length > 0}>
                      <div class="callout">
                        <Icon name="file" size={15} class="mt-0.5 shrink-0" />
                        <div class="flex flex-col gap-1.5 min-w-0">
                          <span class="mono text-[12.5px] break-all">{info().executables[0].path}</span>
                          <span>
                            <ExecutableBadges exe={info().executables[0]} />
                          </span>
                          <Show when={info().executables[0].warning}>
                            <span class="mono text-[12px]" style={{ color: "var(--ctp-yellow)" }}>
                              {info().executables[0].warning}
                            </span>
                          </Show>
                        </div>
                      </div>
                    </Show>

                    <Show when={deployHint()}>
                      {(h) => (
                        <div class="callout callout-warn">
                          <Icon name="alert" size={15} class="mt-0.5 shrink-0" />
                          <span>{h()}</span>
                        </div>
                      )}
                    </Show>

                    <div class="flex flex-wrap items-end gap-2.5">
                      <div class="field flex-1 min-w-[200px]">
                        <label class="label" for="deploy-note">Note (optional)</label>
                        <input
                          id="deploy-note"
                          class="input"
                          placeholder="e.g. Release 1.2.3 — fix login redirect"
                          value={uploadNote()}
                          onInput={(e) => setUploadNote(e.currentTarget.value)}
                        />
                      </div>
                      <Button
                        variant="primary"
                        icon="rocket"
                        loading={deployUploadMut.isPending}
                        disabled={!canDeployUpload() || deployUploadMut.isPending}
                        onClick={() => deployUploadMut.mutate()}
                      >
                        Deploy release
                      </Button>
                    </div>
                  </div>
                )}
              </Show>
            </div>
          </Show>

          <Show when={mode() === "path"}>
            <div class="flex flex-col gap-3">
              <p class="hint">
                Deploy an executable that already exists on the server. Kriel copies it into release storage; the path browser only shows allowed roots.
              </p>
              <PathBrowser selected={selectedPath()} onSelect={(p) => void selectPath(p)} mode="file" />
              <Show when={selectedPath()}>
                <div class="callout">
                  <Icon name="file" size={15} class="mt-0.5 shrink-0" />
                  <div class="flex flex-col gap-1.5 min-w-0 flex-1">
                    <span class="mono text-[12.5px] break-all">{selectedPath()}</span>
                    <Show when={pathChecking()}>
                      <span class="hint inline-flex items-center gap-1.5">
                        <span class="spinner" style={{ width: "12px", height: "12px" }} /> Checking executable…
                      </span>
                    </Show>
                    <Show when={pathCheckError()}>
                      <span style={{ color: "var(--ctp-red)" }}>{pathCheckError()}</span>
                    </Show>
                    <Show when={pathExe()}>
                      {(exe) => (
                        <>
                          <span>
                            <ExecutableBadges exe={exe()} />
                          </span>
                          <Show when={exe().warning}>
                            <span class="mono text-[12px]" style={{ color: "var(--ctp-yellow)" }}>
                              {exe().warning}
                            </span>
                          </Show>
                        </>
                      )}
                    </Show>
                  </div>
                </div>
              </Show>
              <div class="flex flex-wrap items-end gap-2.5">
                <div class="field flex-1 min-w-[200px]">
                  <label class="label" for="path-note">Note (optional)</label>
                  <input
                    id="path-note"
                    class="input"
                    placeholder="e.g. Deploy /opt/myapp/bin/server"
                    value={pathNote()}
                    onInput={(e) => setPathNote(e.currentTarget.value)}
                  />
                </div>
                <Button
                  variant="primary"
                  icon="rocket"
                  loading={deployPathMut.isPending}
                  disabled={!selectedPath() || pathChecking() || pathExe()?.compatible === false || deployPathMut.isPending}
                  onClick={() => deployPathMut.mutate()}
                >
                  Deploy from path
                </Button>
              </div>
              <Show when={pathExe() && pathExe()!.compatible === false}>
                <div class="callout callout-danger">
                  <Icon name="alert" size={15} class="mt-0.5 shrink-0" />
                  <span>This executable is not compatible with {meta()?.features.platform}/{meta()?.features.arch}. Choose a different file.</span>
                </div>
              </Show>
            </div>
          </Show>
        </div>
      </Card>

      {/* Releases */}
      <Card>
        <CardHeader>
          <div class="card-title">
            <Icon name="layers" size={15} />
            Releases
            <Show when={releasesQ.data}>
              <Badge>{releases().length}</Badge>
            </Show>
          </div>
          <Button size="sm" variant="ghost" icon="refresh" loading={releasesQ.isFetching} onClick={() => void releasesQ.refetch()} title="Refresh releases" />
        </CardHeader>
        <div class="p-3">
          <Show when={releasesQ.isPending}>
            <div class="flex flex-col gap-2 p-1">
              <Skeleton style={{ height: "34px" }} />
              <Skeleton style={{ height: "34px" }} />
              <Skeleton style={{ height: "34px" }} />
            </div>
          </Show>
          <Show when={releasesQ.isError}>
            <ErrorBox message={errorMessage(releasesQ.error)} onRetry={() => void releasesQ.refetch()} />
          </Show>
          <Show when={releasesQ.data && releases().length === 0}>
            <div class="hint p-3">No releases yet. Deploy a file or existing path to create the first release.</div>
          </Show>
          <Show when={releases().length > 0}>
            <div class="table-wrap">
              <table class="table">
                <thead>
                  <tr>
                    <th>Release</th>
                    <th>Source</th>
                    <th>Size</th>
                    <th>Created</th>
                    <th>Actions</th>
                  </tr>
                </thead>
                <tbody>
                  <For each={releases()}>
                    {(r) => (
                      <ReleaseRow
                        release={r}
                        rollingBack={rollingBackId() === r.id}
                        onRollback={(rel) => void askRollback(rel)}
                      />
                    )}
                  </For>
                </tbody>
              </table>
            </div>
          </Show>
        </div>
      </Card>

      {/* Deploy history */}
      <Card>
        <CardHeader>
          <div class="card-title">
            <Icon name="history" size={15} />
            Deploy history
            <Show when={deploysQ.data}>
              <Badge>{deploys().length}</Badge>
            </Show>
          </div>
          <Button size="sm" variant="ghost" icon="refresh" loading={deploysQ.isFetching} onClick={() => void deploysQ.refetch()} title="Refresh deploys" />
        </CardHeader>
        <div class="p-3 flex flex-col gap-3">
          <Show when={deploysQ.isPending}>
            <div class="flex flex-col gap-2 p-1">
              <Skeleton style={{ height: "34px" }} />
              <Skeleton style={{ height: "34px" }} />
            </div>
          </Show>
          <Show when={deploysQ.isError}>
            <ErrorBox message={errorMessage(deploysQ.error)} onRetry={() => void deploysQ.refetch()} />
          </Show>
          <Show when={deploysQ.data && deploys().length === 0}>
            <div class="hint p-3">No deploys have been triggered yet.</div>
          </Show>
          <Show when={deploys().length > 0}>
            <div class="table-wrap">
              <table class="table">
                <thead>
                  <tr>
                    <th>Status</th>
                    <th>Action</th>
                    <th>Release</th>
                    <th>Note</th>
                    <th>Started</th>
                    <th>Finished</th>
                  </tr>
                </thead>
                <tbody>
                  <For each={deploys()}>
                    {(d) => (
                      <tr
                        tabindex="0"
                        role="button"
                        aria-selected={selectedDeployId() === d.id}
                        style={{
                          cursor: "pointer",
                          background: selectedDeployId() === d.id ? "var(--accent-soft)" : undefined,
                        }}
                        onClick={() => setSelectedDeployId(d.id)}
                        onKeyDown={(e) => {
                          if (e.key === "Enter" || e.key === " ") {
                            e.preventDefault();
                            setSelectedDeployId(d.id);
                          }
                        }}
                      >
                        <td>
                          <DeployStatusBadge status={d.status} />
                        </td>
                        <td>
                          <Badge tone={d.action === "rollback" ? "peach" : "accent"}>{d.action}</Badge>
                        </td>
                        <td class="mono text-[12px]">{d.release_version != null ? `v${d.release_version}` : "—"}</td>
                        <td class="text-[12.5px]">{d.note ?? <span class="hint">—</span>}</td>
                        <td class="text-[12px] whitespace-nowrap">
                          {formatDateTime(d.created_at)}
                          <div class="hint">{timeAgo(d.created_at)}</div>
                        </td>
                        <td class="text-[12px] whitespace-nowrap">{d.finished_at ? formatDateTime(d.finished_at) : <span class="hint">—</span>}</td>
                      </tr>
                    )}
                  </For>
                </tbody>
              </table>
            </div>
          </Show>

          <Show when={selectedDeployId() && selectedDeployId() !== activeDeployId()}>
            <div class="rounded-xl p-3.5" style={{ background: "var(--bg)", border: "1px solid var(--border)" }}>
              <div class="flex items-center justify-between mb-2.5">
                <div class="section-label">Deploy log</div>
                <Button size="sm" variant="ghost" icon="x" onClick={() => setSelectedDeployId(null)} aria-label="Close deploy log" />
              </div>
              <Show when={selectedQ.isError}>
                <ErrorBox message={errorMessage(selectedQ.error)} onRetry={() => void selectedQ.refetch()} />
              </Show>
              <DeployLogView deploy={selectedQ.data} loading={selectedQ.isPending} />
            </div>
          </Show>
        </div>
      </Card>
    </div>
  );
}
