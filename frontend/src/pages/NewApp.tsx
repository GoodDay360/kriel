import { createSignal, For, Index, onCleanup, Show } from "solid-js";
import { useQueryClient } from "@tanstack/solid-query";
import { checkExecutable, createApp, fetchDeployUrl, getDeploy, startDeploy, startPathDeploy } from "../lib/endpoints";
import { ApiError, errorMessage, uploadDeploy } from "../lib/api";
import type { AppCreate, AppDetail, CheckExecutableResponse, Deploy, ExecutableInfo, UploadInfo } from "../lib/types";
import { meta } from "../lib/session";
import { navigate } from "../lib/location";
import { toast, toastError } from "../lib/toast";
import { PageHeader } from "../components/Layout";
import { Link } from "../components/Link";
import { Badge, Button, Card, Field, Toggle } from "../components/ui";
import { Icon, type IconName } from "../components/icons";
import { PathBrowser } from "../components/PathBrowser";
import { formatBytes, isValidAppName, publicPortWarning, validPort } from "../lib/format";
import { parseDotEnv } from "../lib/envfile";

type SourceMode = "none" | "executable" | "archive" | "path";

interface EnvRowDraft {
  id: number;
  key: string;
  value: string;
  is_secret: boolean;
}

let envSeq = 1;

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

function Steps(props: { step: number }): any {
  const steps = [
    { n: 1, label: "Source" },
    { n: 2, label: "Configuration" },
    { n: 3, label: "Env & review" },
  ];
  return (
    <ol class="flex flex-wrap items-center gap-2 mb-4" aria-label="Wizard steps">
      <For each={steps}>
        {(s, i) => (
          <>
            <li class="flex items-center gap-2" aria-current={props.step === s.n ? "step" : undefined}>
              <span
                class="grid place-items-center w-6 h-6 rounded-full text-[11.5px] font-bold mono"
                style={{
                  background: props.step === s.n ? "var(--accent)" : props.step > s.n ? "var(--accent-soft)" : "var(--surface0)",
                  color: props.step === s.n ? "var(--text-on-accent)" : props.step > s.n ? "var(--accent)" : "var(--text-faint)",
                  border: `1px solid ${props.step >= s.n ? "var(--accent-border)" : "var(--border)"}`,
                }}
              >
                {props.step > s.n ? "✓" : s.n}
              </span>
              <span class="text-[12.5px] font-semibold" style={{ color: props.step === s.n ? "var(--text)" : "var(--text-muted)" }}>
                {s.label}
              </span>
            </li>
            <Show when={i() < steps.length - 1}>
              <li aria-hidden="true" class="h-px w-6" style={{ background: "var(--border)" }} />
            </Show>
          </>
        )}
      </For>
    </ol>
  );
}

function ExeBadges(props: { exe: ExecutableInfo }): any {
  return (
    <span class="inline-flex flex-wrap gap-1 items-center">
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

export function NewAppPage(): any {
  const qc = useQueryClient();
  const defaults = () => meta()?.defaults;
  const netports = () => meta()?.defaults.public_port_range ?? [1, 65535] as [number, number];

  const [step, setStep] = createSignal(1);
  const [sourceMode, setSourceMode] = createSignal<SourceMode>("executable");
  const [step1Error, setStep1Error] = createSignal<string | null>(null);

  const [file, setFile] = createSignal<File | null>(null);
  const [uploadInfo, setUploadInfo] = createSignal<UploadInfo | null>(null);
  const [uploading, setUploading] = createSignal(false);
  const [progress, setProgress] = createSignal<{ loaded: number; total: number } | null>(null);
  const [uploadError, setUploadError] = createSignal<string | null>(null);
  const [urlInput, setUrlInput] = createSignal("");
  const [entrypoint, setEntrypoint] = createSignal("");
  const [dragging, setDragging] = createSignal(false);
  let fileInput: HTMLInputElement | undefined;
  let abortCtrl: AbortController | null = null;

  const [selectedPath, setSelectedPath] = createSignal<string | null>(null);
  const [pathExe, setPathExe] = createSignal<CheckExecutableResponse | null>(null);
  const [pathChecking, setPathChecking] = createSignal(false);
  const [pathCheckError, setPathCheckError] = createSignal<string | null>(null);

  // Step 2 configuration
  const [name, setName] = createSignal("");
  const [nameEdited, setNameEdited] = createSignal(false);
  const [publicPort, setPublicPort] = createSignal(defaults()?.next_public_port ? String(defaults()!.next_public_port) : "");
  const [internalPort, setInternalPort] = createSignal("");
  const [proxyMode, setProxyMode] = createSignal<"http" | "ws" | "tcp" | "udp">("http");
  const [argsTemplate, setArgsTemplate] = createSignal("");
  const [idleSleep, setIdleSleep] = createSignal(true);
  const [idleTimeout, setIdleTimeout] = createSignal(String(defaults()?.idle_timeout_secs ?? 600));
  const [healthType, setHealthType] = createSignal<"none" | "tcp" | "http">("tcp");
  const [healthPath, setHealthPath] = createSignal("/health");
  const [healthInterval, setHealthInterval] = createSignal("5");
  const [healthTimeout, setHealthTimeout] = createSignal("2");
  const [healthThreshold, setHealthThreshold] = createSignal("3");
  const [restartPolicy, setRestartPolicy] = createSignal<"never" | "on-failure" | "always">("on-failure");
  const [configTouched, setConfigTouched] = createSignal(false);

  // Step 3 env
  const [envRows, setEnvRows] = createSignal<EnvRowDraft[]>([]);
  const [showEnvImport, setShowEnvImport] = createSignal(false);
  const [envImportText, setEnvImportText] = createSignal("");
  const [envImportReplace, setEnvImportReplace] = createSignal(false);
  const [envImportError, setEnvImportError] = createSignal<string | null>(null);
  let envFileInput: HTMLInputElement | undefined;
  const [submitError, setSubmitError] = createSignal<string | null>(null);
  const [submitting, setSubmitting] = createSignal(false);
  const [phaseText, setPhaseText] = createSignal("");
  const [createdApp, setCreatedApp] = createSignal<AppDetail | null>(null);
  const [currentDeploy, setCurrentDeploy] = createSignal<Deploy | null>(null);

  let disposed = false;
  onCleanup(() => {
    disposed = true;
    abortCtrl?.abort();
  });

  const deriveName = (filename: string): string => {
    let base = filename.replace(/\\/g, "/").split("/").pop() ?? filename;
    const lower = base.toLowerCase();
    for (const ext of [".tar.gz", ".tar.xz", ".tar.bz2", ".tgz", ".txz", ".tbz2", ".zip", ".tar", ".exe", ".bin"]) {
      if (lower.endsWith(ext)) {
        base = base.slice(0, -ext.length);
        break;
      }
    }
    if (base === filename && base.includes(".")) base = base.slice(0, base.lastIndexOf("."));
    base = base.toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-+|-+$/g, "").slice(0, 48);
    return base || "app";
  };

  const maybeSetName = (candidate: string) => {
    if (!nameEdited()) setName(candidate);
  };

  const resetUpload = () => {
    abortCtrl?.abort();
    setFile(null);
    setUploadInfo(null);
    setUploadError(null);
    setProgress(null);
    setEntrypoint("");
    setUrlInput("");
    if (fileInput) fileInput.value = "";
  };

  const resetPath = () => {
    setSelectedPath(null);
    setPathExe(null);
    setPathCheckError(null);
    setPathChecking(false);
  };

  const switchMode = (mode: SourceMode) => {
    if (mode === sourceMode()) return;
    setSourceMode(mode);
    setStep1Error(null);
    resetUpload();
    resetPath();
    if (mode === "none") {
      if (!nameEdited()) setName("");
    }
  };

  const uploadFile = async (f: File, mode: "executable" | "archive") => {
    setUploading(true);
    setUploadError(null);
    setUploadInfo(null);
    setEntrypoint("");
    setProgress({ loaded: 0, total: f.size });
    abortCtrl = new AbortController();
    try {
      const info = await uploadDeploy(f, {
        kind: mode,
        filename: f.name,
        onProgress: (loaded, total) => setProgress({ loaded, total }),
        signal: abortCtrl.signal,
      });
      if (disposed) return;
      setUploadInfo(info);
      const suggested =
        info.suggested_entrypoint ??
        (info.kind === "archive" && info.executables.filter((e) => e.compatible).length === 1
          ? info.executables.find((e) => e.compatible)!.path
          : "");
      setEntrypoint(suggested);
    } catch (err) {
      if (err instanceof ApiError && err.code === "aborted") return;
      const msg = errorMessage(err);
      setUploadError(msg);
    } finally {
      setUploading(false);
      abortCtrl = null;
    }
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
    setFile(null);
    setStep1Error(null);
    if (fileInput) fileInput.value = "";
    abortCtrl = new AbortController();
    try {
      const info = await fetchDeployUrl(raw, "executable", undefined, abortCtrl.signal);
      if (disposed) return;
      setUploadInfo(info);
      setEntrypoint(info.suggested_entrypoint ?? "");
      maybeSetName(deriveName(info.filename));
    } catch (err) {
      if (err instanceof ApiError && err.code === "aborted") return;
      setUploadError(errorMessage(err));
    } finally {
      setUploading(false);
      abortCtrl = null;
    }
  };

  const chooseUploadFile = (f: File | null) => {
    if (!f) return;
    const mode = sourceMode();
    if (mode !== "executable" && mode !== "archive") return;
    setFile(f);
    maybeSetName(deriveName(f.name));
    setStep1Error(null);
    void uploadFile(f, mode);
  };

  const onDrop = (e: DragEvent) => {
    e.preventDefault();
    setDragging(false);
    chooseUploadFile(e.dataTransfer?.files?.[0] ?? null);
  };

  const selectPath = async (p: string | null) => {
    setSelectedPath(p);
    setPathExe(null);
    setPathCheckError(null);
    setStep1Error(null);
    if (!p) return;
    maybeSetName(deriveName(p));
    setPathChecking(true);
    try {
      const exe = await checkExecutable(p);
      if (selectedPath() === p) setPathExe(exe);
    } catch (err) {
      if (selectedPath() === p) setPathCheckError(errorMessage(err));
    } finally {
      if (selectedPath() === p) setPathChecking(false);
    }
  };

  const step1Valid = (): string | null => {
    const mode = sourceMode();
    if (mode === "none") return null;
    if (mode === "executable" || mode === "archive") {
      if (uploading()) return "Wait for the upload or URL download to finish.";
      if (!uploadInfo()) {
        if (mode === "executable" && urlInput().trim()) return "Fetch the URL or choose a file first.";
        return file() ? "Upload has not completed yet." : mode === "executable" ? "Choose a file or fetch a URL first." : "Choose a file to upload.";
      }
      if (mode === "archive") {
        if (uploadInfo()!.executables.length === 0) return "This archive contains no executable files.";
        if (!entrypoint()) return "Choose an executable entrypoint.";
        const exe = uploadInfo()!.executables.find((e) => e.path === entrypoint());
        if (!exe || !exe.compatible) return "Choose a compatible executable entrypoint.";
      }
      return null;
    }
    if (mode === "path") {
      if (pathChecking()) return "Still checking the executable…";
      if (!selectedPath()) return "Choose an executable file.";
      if (pathCheckError()) return pathCheckError();
      if (pathExe() && !pathExe()!.compatible) return "That executable is not compatible with this host.";
      return null;
    }
    return null;
  };

  const configErrors = (): Record<string, string> => {
    const errs: Record<string, string> = {};
    const n = name().trim();
    if (!n) errs.name = "Give the app a name.";
    else if (!isValidAppName(n)) errs.name = "Use letters, digits, dots, dashes or underscores (max 64 chars, starting with a letter/digit).";
    if (publicPort().trim() && !validPort(Number(publicPort()))) errs.public_port = "Public port must be an integer from 1 to 65535, or leave blank to auto-assign.";
    if (internalPort().trim() && !validPort(Number(internalPort()))) errs.internal_port = "Internal port must be between 1 and 65535, or leave blank for auto.";
    if (idleSleep()) {
      const t = Number(idleTimeout());
      if (!Number.isInteger(t) || t < 1) errs.idle_timeout = "Idle timeout must be a whole number of seconds (1 or more).";
    }
    if (healthType() !== "none") {
      for (const [key, val, label] of [
        ["health_interval", healthInterval(), "Interval"],
        ["health_timeout", healthTimeout(), "Timeout"],
        ["health_threshold", healthThreshold(), "Failure threshold"],
      ] as const) {
        const v = Number(val);
        if (!Number.isInteger(v) || v < 1) errs[key] = `${label} must be a whole number of seconds (1 or more).`;
      }
    }
    if (healthType() === "http") {
      if (!healthPath().trim()) errs.health_path = "HTTP health checks need a path.";
      else if (!healthPath().trim().startsWith("/")) errs.health_path = "Health path should start with /.";
    }
    return errs;
  };

  const envItemsValid = (): string | null => {
    const seen = new Set<string>();
    for (const row of envRows()) {
      const key = row.key.trim();
      if (!key && !row.value) continue;
      if (!key) return "Every env var with a value needs a key.";
      if (!/^[A-Za-z_][A-Za-z0-9_]*$/.test(key)) return `"${key}" is not a valid environment variable name.`;
      if (seen.has(key)) return `Duplicate env var key "${key}".`;
      seen.add(key);
    }
    return null;
  };

  const addEnvRow = () => setEnvRows((prev) => [...prev, { id: envSeq++, key: "", value: "", is_secret: false }]);
  const editEnvRow = (id: number, patch: Partial<EnvRowDraft>) =>
    setEnvRows((prev) => prev.map((r) => (r.id === id ? { ...r, ...patch } : r)));
  const removeEnvRow = (id: number) => setEnvRows((prev) => prev.filter((r) => r.id !== id));

  const resetEnvImport = () => {
    setShowEnvImport(false);
    setEnvImportText("");
    setEnvImportReplace(false);
    setEnvImportError(null);
  };

  const loadEnvFile = async (f: File | null) => {
    if (!f) return;
    try {
      setEnvImportText(await f.text());
      setEnvImportError(null);
      setShowEnvImport(true);
    } catch (err) {
      setEnvImportError(errorMessage(err));
      setShowEnvImport(true);
    }
  };

  const applyEnvImport = () => {
    if (!envImportText().trim()) {
      setEnvImportError("Paste .env content or choose a .env file first.");
      return;
    }
    const parsed = parseDotEnv(envImportText());
    if (parsed.errors.length > 0) {
      setEnvImportError(parsed.errors[0]);
      return;
    }
    if (parsed.items.length === 0) {
      setEnvImportError("No variables found in the .env content.");
      return;
    }
    const replace = envImportReplace();
    setEnvRows((prev) => {
      const base = replace ? [] : prev.filter((r) => r.key.trim() || r.value || r.is_secret);
      const next = base.map((r) => {
        const hit = parsed.items.find((it) => it.key === r.key.trim());
        return hit ? { ...r, value: hit.value } : r;
      });
      const existing = new Set(next.map((r) => r.key.trim()));
      for (const it of parsed.items) {
        if (!existing.has(it.key)) next.push({ id: envSeq++, key: it.key, value: it.value, is_secret: false });
      }
      return next;
    });
    setStep1Error(null);
    resetEnvImport();
    toast.success(`Imported ${parsed.items.length} environment variable${parsed.items.length === 1 ? "" : "s"}`, replace ? "Existing rows were replaced." : "Matching keys updated and new keys added.");
  };

  const sourceSummary = (): string => {
    const mode = sourceMode();
    if (mode === "none") return "No source yet — create an empty app and deploy later.";
    if (mode === "path") return `Existing path: ${selectedPath() ?? "—"}`;
    const info = uploadInfo();
    if (!info) return "Upload pending";
    if (info.kind === "archive") return `Archive ${info.filename} → entrypoint ${entrypoint() || "—"}`;
    return `Executable upload: ${info.filename}`;
  };

  const submit = async () => {
    if (submitting() || createdApp()) return;
    const envErr = envItemsValid();
    if (envErr) {
      setStep1Error(envErr);
      return;
    }
    setSubmitError(null);
    setSubmitting(true);
    setPhaseText("Creating app…");
    try {
      const items = envRows()
        .filter((r) => r.key.trim())
        .map((r) => ({ key: r.key.trim(), value: r.value, is_secret: r.is_secret }));
      const body: AppCreate = {
        name: name().trim(),
        proxy_mode: proxyMode(),
        args_template: argsTemplate().trim(),
        idle_sleep: idleSleep(),
        idle_timeout_secs: Number(idleTimeout()),
        health_type: healthType(),
        health_interval_secs: Number(healthInterval()),
        health_timeout_secs: Number(healthTimeout()),
        health_failure_threshold: Number(healthThreshold()),
        restart_policy: restartPolicy(),
      };
      if (publicPort().trim()) body.public_port = Number(publicPort());
      if (internalPort().trim()) body.internal_port = Number(internalPort());
      if (healthType() === "http") body.health_path = healthPath().trim();
      if (items.length > 0) body.env = items;

      const created = await createApp(body);
      if (disposed) return;
      setCreatedApp(created);

      const mode = sourceMode();
      if (mode === "none") {
        toast.success(`App "${created.name}" created`, "Deploy a release from the Deploys tab when you are ready.");
        void qc.invalidateQueries({ queryKey: ["apps"] });
        navigate(`/apps/${encodeURIComponent(created.id)}`);
        return;
      }

      setPhaseText("Starting deploy…");
      let deploy: Deploy;
      if (mode === "path") {
        deploy = await startPathDeploy(created.id, { path: selectedPath()! });
      } else {
        const info = uploadInfo()!;
        deploy = await startDeploy(created.id, {
          upload_id: info.upload_id,
          ...(info.kind === "archive" ? { entrypoint: entrypoint() } : {}),
        });
      }
      if (disposed) return;
      setCurrentDeploy(deploy);
      setPhaseText("Waiting for deploy to finish…");

      let current = deploy;
      while (current.status === "running") {
        await sleep(1000);
        if (disposed) return;
        current = await getDeploy(created.id, deploy.id);
        if (disposed) return;
        setCurrentDeploy(current);
      }

      void qc.invalidateQueries({ queryKey: ["apps"] });
      if (current.status === "succeeded") {
        toast.success(`App "${created.name}" deployed`, current.release_version != null ? `Release v${current.release_version} is live.` : undefined);
        navigate(`/apps/${encodeURIComponent(created.id)}?tab=deploys`);
      } else {
        setSubmitError(current.error ?? "Deploy failed. Check the deploy log and try again from the app's Deploys tab.");
      }
    } catch (err) {
      if (disposed) return;
      setSubmitError(errorMessage(err));
      toastError(err, createdApp() ? "Deploy failed" : "Could not create app");
      void qc.invalidateQueries({ queryKey: ["apps"] });
    } finally {
      if (!disposed) setSubmitting(false);
    }
  };

  const modeOptions: { id: SourceMode; icon: IconName; title: string; desc: string }[] = [
    { id: "executable", icon: "file", title: "Single executable", desc: "Upload one binary (e.g. a Go or Rust server)." },
    { id: "archive", icon: "folder", title: "Archive upload", desc: "Upload a .zip or .tar.* bundle and pick the entrypoint." },
    { id: "path", icon: "search", title: "Existing path", desc: "Use an executable already on the server." },
    { id: "none", icon: "clock", title: "Create empty app", desc: "Skip the source and deploy later." },
  ];

  const rangeWarning = () => publicPortWarning(Number(publicPort()), netports());

  return (
    <div class="page" style={{ "max-width": "980px" }}>
      <PageHeader
        eyebrow={
          <Link href="/" class="inline-flex items-center gap-1.5 text-[12.5px]" style={{ color: "var(--text-muted)" }}>
            <Icon name="arrow-left" size={13} /> All apps
          </Link>
        }
        title="New App Service"
        subtitle="Host a binary, archive or existing executable behind Kriel's HTTP, WebSocket, TCP or UDP proxy with health checks, logs and metrics."
      />

      <Steps step={step()} />

      <Show when={step() === 1}>
        <Card>
          <div class="p-4 flex flex-col gap-4">
            <div class="grid grid-cols-1 sm:grid-cols-2 gap-2.5" role="radiogroup" aria-label="Source type">
              <For each={modeOptions}>
                {(opt) => (
                  <button
                    type="button"
                    role="radio"
                    aria-checked={sourceMode() === opt.id}
                    class="text-left rounded-xl p-3.5 flex items-start gap-3 transition-colors"
                    onClick={() => switchMode(opt.id)}
                    style={{
                      background: sourceMode() === opt.id ? "var(--accent-softer)" : "var(--bg)",
                      border: `1.5px solid ${sourceMode() === opt.id ? "var(--accent)" : "var(--border)"}`,
                      color: "var(--text)",
                    }}
                  >
                    <span
                      class="grid place-items-center w-9 h-9 rounded-lg shrink-0"
                      style={{
                        background: sourceMode() === opt.id ? "var(--accent)" : "var(--surface0)",
                        color: sourceMode() === opt.id ? "var(--text-on-accent)" : "var(--text-muted)",
                      }}
                    >
                      <Icon name={opt.icon} size={17} />
                    </span>
                    <span class="min-w-0">
                      <span class="block font-semibold text-[13.5px]">{opt.title}</span>
                      <span class="block hint mt-0.5">{opt.desc}</span>
                    </span>
                  </button>
                )}
              </For>
            </div>

            <Show when={sourceMode() === "executable" || sourceMode() === "archive"}>
              <Show
                when={!uploadInfo()}
                fallback={
                  <div class="flex flex-col gap-3">
                    <div class="flex flex-wrap items-center gap-2">
                      <Badge tone="green">ready</Badge>
                      <Badge tone={uploadInfo()!.kind === "archive" ? "blue" : "green"}>{uploadInfo()!.kind}</Badge>
                      <span class="mono text-[12.5px]">{uploadInfo()!.filename}</span>
                      <Badge>{formatBytes(uploadInfo()!.size)}</Badge>
                      <div class="flex-1" />
                      <Button size="sm" variant="ghost" icon="x" onClick={resetUpload}>
                        Replace file
                      </Button>
                    </div>

                    <Show when={sourceMode() === "archive" || uploadInfo()!.kind === "archive"}>
                      <div class="grid grid-cols-1 lg:grid-cols-2 gap-3">
                        <div>
                          <div class="section-label mb-1.5">Archive contents</div>
                          <div class="rounded-xl border overflow-auto" style={{ "border-color": "var(--border)", "max-height": "190px" }}>
                            <table class="table">
                              <tbody>
                                <For each={uploadInfo()!.files}>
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
                                      </td>
                                      <td class="mono text-[11px] whitespace-nowrap">{f.kind === "file" ? formatBytes(f.size) : "—"}</td>
                                    </tr>
                                  )}
                                </For>
                              </tbody>
                            </table>
                          </div>
                        </div>
                        <div>
                          <div class="section-label mb-1.5">Entrypoint executable</div>
                          <Show
                            when={uploadInfo()!.executables.length > 0}
                            fallback={<div class="callout callout-warn">No executables found in this archive.</div>}
                          >
                            <div class="flex flex-col gap-1.5" role="radiogroup" aria-label="Entrypoint executable">
                              <For each={uploadInfo()!.executables}>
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
                                      name="wiz-entrypoint"
                                      class="checkbox mt-0.5"
                                      checked={entrypoint() === exe.path}
                                      disabled={!exe.compatible}
                                      onChange={() => setEntrypoint(exe.path)}
                                    />
                                    <span class="min-w-0 flex-1">
                                      <span class="mono text-[12.5px] block break-all">{exe.path}</span>
                                      <span class="mt-1 inline-flex flex-wrap gap-1 items-center">
                                        <ExeBadges exe={exe} />
                                      </span>
                                      <Show when={exe.warning}>
                                        <span class="hint block mt-1" style={{ color: "var(--ctp-yellow)" }}>
                                          {exe.warning}
                                        </span>
                                      </Show>
                                      <Show when={uploadInfo()!.suggested_entrypoint === exe.path}>
                                        <span class="hint block mt-0.5">Suggested entrypoint</span>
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

                    <Show when={uploadInfo()!.kind === "executable" && uploadInfo()!.executables.length > 0}>
                      <div class="callout">
                        <Icon name="file" size={15} class="mt-0.5 shrink-0" />
                        <div class="flex flex-col gap-1.5 min-w-0">
                          <span class="mono text-[12.5px] break-all">{uploadInfo()!.executables[0].path}</span>
                          <span><ExeBadges exe={uploadInfo()!.executables[0]} /></span>
                          <Show when={uploadInfo()!.executables[0].warning}>
                            <span class="mono text-[12px]" style={{ color: "var(--ctp-yellow)" }}>{uploadInfo()!.executables[0].warning}</span>
                          </Show>
                        </div>
                      </div>
                    </Show>
                  </div>
                }
              >
                <div
                  class="dropzone"
                  data-dragging={dragging()}
                  role="button"
                  tabindex="0"
                  aria-label="Choose or drop a file to upload"
                  onClick={() => !uploading() && fileInput?.click()}
                  onKeyDown={(e) => {
                    if ((e.key === "Enter" || e.key === " ") && !uploading()) {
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
                    onChange={(e) => {
                      chooseUploadFile(e.currentTarget.files?.[0] ?? null);
                    }}
                    onClick={(e) => e.stopPropagation()}
                  />
                  <div class="flex flex-col items-center gap-1.5 pointer-events-none">
                    <div class="grid place-items-center w-10 h-10 rounded-xl" style={{ background: "var(--accent-soft)", color: "var(--accent)" }}>
                      <Icon name={uploading() ? "refresh" : "upload"} size={19} />
                    </div>
                    <div class="font-semibold text-[13.5px]">
                      {uploading()
                        ? file()
                          ? `Uploading ${file()?.name ?? ""}…`
                          : "Downloading from URL…"
                        : sourceMode() === "archive"
                          ? "Drop an archive here"
                          : "Drop an executable here"}
                    </div>
                    <div class="hint">
                      {sourceMode() === "archive" ? "or click to browse · .zip, .tar.gz, .tgz, .tar.xz" : "or click to browse · single binary file"}
                    </div>
                    <Show when={meta()?.defaults.max_upload_size}>
                      <div class="hint text-[11.5px]">Max upload size {formatBytes(meta()!.defaults.max_upload_size)}</div>
                    </Show>
                  </div>
                </div>
                <Show when={sourceMode() === "executable"}>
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
                        loading={uploading() && file() === null && !progress()}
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
                </Show>
                <Show when={uploading() && progress()}>
                  <div class="rounded-xl p-3" style={{ background: "var(--surface0)", border: "1px solid var(--border)" }}>
                    <div class="flex items-center gap-2 mb-2 text-[12.5px]">
                      <span class="spinner" style={{ width: "13px", height: "13px" }} />
                      <span class="mono truncate flex-1">{file()?.name}</span>
                      <span class="mono hint">
                        {formatBytes(progress()!.loaded)} / {formatBytes(progress()!.total)}
                      </span>
                    </div>
                    <div class="progress-track">
                      <div
                        class="progress-fill"
                        style={{ width: `${progress()!.total > 0 ? Math.min(100, (progress()!.loaded / progress()!.total) * 100) : 0}%` }}
                      />
                    </div>
                  </div>
                </Show>
                <Show when={uploadError()}>
                  <div class="callout callout-danger" role="alert">
                    <Icon name="alert" size={15} class="mt-0.5 shrink-0" />
                    <span>{uploadError()}</span>
                  </div>
                </Show>
              </Show>
            </Show>

            <Show when={sourceMode() === "path"}>
              <div class="flex flex-col gap-2.5">
                <p class="hint">Browse allowed roots and pick an executable. Kriel records the path as release v1; the file stays in place.</p>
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
                            <span><ExeBadges exe={exe()} /></span>
                            <Show when={exe().warning}>
                              <span class="mono text-[12px]" style={{ color: "var(--ctp-yellow)" }}>{exe().warning}</span>
                            </Show>
                          </>
                        )}
                      </Show>
                    </div>
                  </div>
                </Show>
              </div>
            </Show>

            <Show when={sourceMode() === "none"}>
              <div class="callout callout-info">
                <Icon name="info" size={15} class="mt-0.5 shrink-0" />
                <span>This creates the app without a release. You can deploy a file, archive or path later from the app's Deploys tab.</span>
              </div>
            </Show>

            <Show when={step1Error()}>
              <div class="callout callout-danger" role="alert">
                <Icon name="alert" size={15} class="mt-0.5 shrink-0" />
                <span>{step1Error()}</span>
              </div>
            </Show>

            <div class="flex justify-end gap-2 pt-1">
              <Link href="/" class="btn btn-ghost">
                Cancel
              </Link>
              <Button
                variant="primary"
                onClick={() => {
                  const err = step1Valid();
                  if (err) setStep1Error(err);
                  else {
                    setStep1Error(null);
                    setStep(2);
                  }
                }}
              >
                Continue
                <Icon name="chevron-right" size={14} />
              </Button>
            </div>
          </div>
        </Card>
      </Show>

      <Show when={step() === 2}>
        <Card>
          <div class="p-4 flex flex-col gap-4">
            <div class="grid grid-cols-1 md:grid-cols-2 gap-3.5">
              <Field
                label="App name"
                for="w-name"
                required
                error={configTouched() ? configErrors().name ?? null : null}
                hint="Used in URLs, logs and the data folder name."
              >
                <input
                  id="w-name"
                  class="input"
                  placeholder="my-app"
                  value={name()}
                  onInput={(e) => {
                    setNameEdited(true);
                    setName(e.currentTarget.value);
                  }}
                />
              </Field>
              <Field label="Proxy mode" for="w-proxy" hint="HTTP handles web traffic (including WebSocket upgrades), ws is an explicit WebSocket/HTTP mode, tcp forwards raw TCP streams, udp relays UDP packets.">
                <select
                  id="w-proxy"
                  class="select"
                  value={proxyMode()}
                  onChange={(e) => {
                    const next = e.currentTarget.value as "http" | "ws" | "tcp" | "udp";
                    setProxyMode(next);
                    if (next === "udp") {
                      setHealthType("none");
                      setIdleSleep(false);
                    }
                  }}
                >
                  <option value="http">http (HTTP + WebSocket)</option>
                  <option value="ws">ws (WebSocket / HTTP upgrade)</option>
                  <option value="tcp">tcp</option>
                  <option value="udp">udp</option>
                </select>
              </Field>
              <Field
                label="Public port"
                for="w-public-port"
                error={configTouched() ? configErrors().public_port ?? null : null}
                hint={`Blank picks the next free port in ${netports()[0]}–${netports()[1]}${defaults()?.next_public_port ? ` (next: ${defaults()!.next_public_port})` : ""}.`}
              >
                <input
                  id="w-public-port"
                  class="input mono-input"
                  type="number"
                  min="1"
                  max="65535"
                  placeholder="auto"
                  value={publicPort()}
                  onInput={(e) => setPublicPort(e.currentTarget.value)}
                />
              </Field>
              <Field label="Internal port" for="w-internal-port" error={configTouched() ? configErrors().internal_port ?? null : null} hint="Port the app binds inside. Blank lets Kriel pick a free port.">
                <input
                  id="w-internal-port"
                  class="input mono-input"
                  type="number"
                  min="1"
                  max="65535"
                  placeholder="auto"
                  value={internalPort()}
                  onInput={(e) => setInternalPort(e.currentTarget.value)}
                />
              </Field>
            </div>

            <Show when={rangeWarning()}>
              {(warn) => (
                <div class="callout callout-warn">
                  <Icon name="alert" size={15} class="mt-0.5 shrink-0" />
                  <span>{warn()}</span>
                </div>
              )}
            </Show>

            <hr class="divider" />

            <div class="flex flex-col gap-3.5">
              <div class="section-label">Executable arguments</div>
              <Field
                label="Arguments (optional)"
                for="w-args"
                hint="Extra command-line arguments for the executable. Whitespace splits arguments; quotes keep spaces. Placeholders: {port} (internal port), {host} (127.0.0.1), {data_dir}. Leave empty for none."
              >
                <input
                  id="w-args"
                  class="input mono-input"
                  placeholder="--port {port} --data {data_dir}"
                  value={argsTemplate()}
                  onInput={(e) => setArgsTemplate(e.currentTarget.value)}
                />
              </Field>
            </div>

            <hr class="divider" />

            <div class="flex flex-col gap-3.5">
              <div class="section-label">Idle sleep</div>
              <Toggle checked={idleSleep()} onChange={setIdleSleep} label="Sleep the app after a period without requests" />
              <Show when={idleSleep()}>
                <Field label="Idle timeout (seconds)" for="w-idle" error={configTouched() ? configErrors().idle_timeout ?? null : null} class="max-w-xs">
                  <input
                    id="w-idle"
                    class="input mono-input"
                    type="number"
                    min="1"
                    value={idleTimeout()}
                    onInput={(e) => setIdleTimeout(e.currentTarget.value)}
                  />
                </Field>
              </Show>
            </div>

            <hr class="divider" />

            <div class="flex flex-col gap-3.5">
              <div class="section-label">Health check &amp; restarts</div>
              <div class="grid grid-cols-2 md:grid-cols-4 gap-3.5">
                <Field label="Health check" for="w-health-type">
                  <select id="w-health-type" class="select" value={healthType()} onChange={(e) => setHealthType(e.currentTarget.value as "none" | "tcp" | "http")}>
                    <option value="tcp">tcp</option>
                    <option value="http">http</option>
                    <option value="none">none</option>
                  </select>
                </Field>
                <Show when={healthType() === "http"}>
                  <Field label="Health path" for="w-health-path" error={configTouched() ? configErrors().health_path ?? null : null}>
                    <input
                      id="w-health-path"
                      class="input mono-input"
                      value={healthPath()}
                      onInput={(e) => setHealthPath(e.currentTarget.value)}
                    />
                  </Field>
                </Show>
                <Show when={healthType() !== "none"}>
                  <Field label="Interval (s)" for="w-health-interval" error={configTouched() ? configErrors().health_interval ?? null : null}>
                    <input
                      id="w-health-interval"
                      class="input mono-input"
                      type="number"
                      min="1"
                      value={healthInterval()}
                      onInput={(e) => setHealthInterval(e.currentTarget.value)}
                    />
                  </Field>
                  <Field label="Timeout (s)" for="w-health-timeout" error={configTouched() ? configErrors().health_timeout ?? null : null}>
                    <input
                      id="w-health-timeout"
                      class="input mono-input"
                      type="number"
                      min="1"
                      value={healthTimeout()}
                      onInput={(e) => setHealthTimeout(e.currentTarget.value)}
                    />
                  </Field>
                  <Field label="Failure threshold" for="w-health-threshold" error={configTouched() ? configErrors().health_threshold ?? null : null}>
                    <input
                      id="w-health-threshold"
                      class="input mono-input"
                      type="number"
                      min="1"
                      value={healthThreshold()}
                      onInput={(e) => setHealthThreshold(e.currentTarget.value)}
                    />
                  </Field>
                </Show>
                <Field label="Restart policy" for="w-restart">
                  <select
                    id="w-restart"
                    class="select"
                    value={restartPolicy()}
                    onChange={(e) => setRestartPolicy(e.currentTarget.value as "never" | "on-failure" | "always")}
                  >
                    <option value="on-failure">on-failure</option>
                    <option value="always">always</option>
                    <option value="never">never</option>
                  </select>
                </Field>
              </div>
            </div>

            <div class="flex justify-between gap-2 pt-1">
              <Button variant="ghost" icon="arrow-left" onClick={() => setStep(1)}>
                Back
              </Button>
              <Button variant="primary" onClick={() => {
                setConfigTouched(true);
                if (Object.keys(configErrors()).length === 0) {
                  setStep1Error(null);
                  setSubmitError(null);
                  setStep(3);
                }
              }}>
                Continue
                <Icon name="chevron-right" size={14} />
              </Button>
            </div>
          </div>
        </Card>
      </Show>

      <Show when={step() === 3}>
        <div class="flex flex-col gap-3.5">
          <Card>
            <div class="card-header">
              <div class="card-title"><Icon name="key" size={15} /> Environment variables (optional)</div>
              <div class="flex flex-wrap items-center gap-1.5">
                <Button size="sm" variant="ghost" icon="upload" onClick={() => setShowEnvImport((v) => !v)}>
                  Import .env
                </Button>
                <Button size="sm" icon="plus" onClick={addEnvRow}>
                  Add variable
                </Button>
              </div>
            </div>
            <div class="p-4 flex flex-col gap-2.5">
              <Show when={showEnvImport()}>
                <div class="rounded-xl p-3 flex flex-col gap-2.5" style={{ background: "var(--bg)", border: "1px solid var(--border)" }}>
                  <div class="flex flex-wrap items-center justify-between gap-2">
                    <div class="font-semibold text-[13px]">Import .env</div>
                    <div class="flex items-center gap-1.5">
                      <input
                        ref={envFileInput}
                        type="file"
                        accept=".env,text/plain"
                        class="sr-only"
                        onChange={(e) => {
                          void loadEnvFile(e.currentTarget.files?.[0] ?? null);
                          e.currentTarget.value = "";
                        }}
                      />
                      <Button size="sm" variant="ghost" icon="file" onClick={() => envFileInput?.click()}>
                        Choose .env file
                      </Button>
                    </div>
                  </div>
                  <textarea
                    class="textarea mono-input"
                    rows={5}
                    placeholder={"# Paste .env contents or choose a .env file\nDATABASE_URL=postgres://…\nAPI_KEY=secret"}
                    value={envImportText()}
                    onInput={(e) => {
                      setEnvImportText(e.currentTarget.value);
                      setEnvImportError(null);
                    }}
                    aria-label=".env content to import"
                  />
                  <div class="flex flex-wrap items-center justify-between gap-2">
                    <label class="inline-flex items-center gap-2 text-[12.5px] cursor-pointer">
                      <input type="checkbox" class="checkbox" checked={envImportReplace()} onChange={(e) => setEnvImportReplace(e.currentTarget.checked)} />
                      Replace existing variables (otherwise update matching keys and add new ones)
                    </label>
                    <div class="flex items-center gap-1.5">
                      <Button size="sm" variant="ghost" onClick={resetEnvImport}>
                        Cancel
                      </Button>
                      <Button size="sm" variant="primary" onClick={applyEnvImport}>
                        Import
                      </Button>
                    </div>
                  </div>
                  <Show when={envImportError()}>
                    <div class="hint" style={{ color: "var(--ctp-red)" }} role="alert">
                      {envImportError()}
                    </div>
                  </Show>
                  <div class="hint text-[11.5px]">
                    Values land in the rows below so you can review or edit them before creating the app. Mark sensitive values as Secret;{" "}
                    <code class="mono">PORT</code>, <code class="mono">HOST</code> and <code class="mono">KRIEL_APP_DATA_DIR</code> are always injected by Kriel.
                  </div>
                </div>
              </Show>
              <Show when={envRows().length === 0}>
                <div class="hint">
                  No environment variables. Add a row, import a .env file, or add them later in Settings (upload, paste or edit directly).
                </div>
              </Show>
              <Index each={envRows()}>
                {(row) => (
                  <div class="flex flex-wrap items-center gap-2">
                    <input
                      class="input mono-input flex-1 min-w-[140px]"
                      placeholder="KEY"
                      aria-label="Variable key"
                      value={row().key}
                      onInput={(e) => editEnvRow(row().id, { key: e.currentTarget.value })}
                    />
                    <input
                      class="input mono-input flex-[2] min-w-[160px]"
                      placeholder="value"
                      aria-label="Variable value"
                      value={row().value}
                      onInput={(e) => editEnvRow(row().id, { value: e.currentTarget.value })}
                    />
                    <label class="inline-flex items-center gap-1.5 text-[12px] cursor-pointer shrink-0">
                      <input
                        type="checkbox"
                        class="checkbox"
                        checked={row().is_secret}
                        onChange={(e) => editEnvRow(row().id, { is_secret: e.currentTarget.checked })}
                      />
                      Secret
                    </label>
                    <Button size="sm" variant="ghost" icon="trash" aria-label="Remove variable" onClick={() => removeEnvRow(row().id)} />
                  </div>
                )}
              </Index>
              <Show when={step1Error()}>
                <div class="callout callout-danger" role="alert">
                  <Icon name="alert" size={15} class="mt-0.5 shrink-0" />
                  <span>{step1Error()}</span>
                </div>
              </Show>
            </div>
          </Card>

          <Card>
            <div class="card-header">
              <div class="card-title"><Icon name="check" size={15} /> Review</div>
            </div>
            <div class="p-4">
              <dl class="kv">
                <dt>Source</dt>
                <dd class="mono text-[12.5px] break-all">{sourceSummary()}</dd>
                <dt>Name</dt>
                <dd class="mono">{name().trim() || "—"}</dd>
                <dt>Ports</dt>
                <dd class="mono">
                  public {publicPort().trim() || "auto"} · internal {internalPort().trim() || "auto"} · {proxyMode()}
                </dd>
                <dt>Idle sleep</dt>
                <dd>{idleSleep() ? `after ${idleTimeout()}s idle` : "disabled"}</dd>
                <dt>Health check</dt>
                <dd class="mono text-[12.5px]">
                  {healthType() === "none"
                    ? "none"
                    : `${healthType()}${healthType() === "http" ? ` ${healthPath()}` : ""} · every ${healthInterval()}s · timeout ${healthTimeout()}s · fail ${healthThreshold()}×`}
                </dd>
                <dt>Restart policy</dt>
                <dd class="mono">{restartPolicy()}</dd>
                <dt>Env vars</dt>
                <dd>
                  {envRows().filter((r) => r.key.trim()).length === 0 ? (
                    <span class="hint">none</span>
                  ) : (
                    <span class="flex flex-wrap gap-1.5">
                      <For each={envRows().filter((r) => r.key.trim())}>
                        {(r) => (
                          <span class="mono text-[11.5px] rounded px-1.5 py-0.5" style={{ background: "var(--surface0)", border: "1px solid var(--border)" }}>
                            {r.key}={r.is_secret ? "••••••••" : r.value}
                          </span>
                        )}
                      </For>
                    </span>
                  )}
                </dd>
              </dl>
            </div>
          </Card>

          <Show when={submitting()}>
            <Card padded>
              <div class="flex items-center gap-2.5 text-[13px] font-medium">
                <span class="spinner" />
                {phaseText() || "Working…"}
              </div>
              <Show when={currentDeploy()}>
                {(d) => (
                  <div class="mt-3 flex flex-col gap-2">
                    <div class="flex items-center gap-2 text-[12.5px]">
                      <Badge tone={d().status === "succeeded" ? "green" : d().status === "failed" ? "red" : "blue"}>{d().status}</Badge>
                      <span class="hint">Polling deploy status every second…</span>
                    </div>
                    <Show when={d().log.length > 0}>
                      <div class="log-view" style={{ "max-height": "180px" }}>
                        <For each={d().log}>
                          {(l) => (
                            <div class="log-line" data-stream="stdout">
                              <span class="log-text flex-1">{l.line}</span>
                            </div>
                          )}
                        </For>
                      </div>
                    </Show>
                  </div>
                )}
              </Show>
            </Card>
          </Show>

          <Show when={submitError()}>
            <div class="callout callout-danger" role="alert">
              <Icon name="alert" size={16} class="mt-0.5 shrink-0" />
              <div class="flex flex-col gap-1.5 min-w-0">
                <span class="font-semibold">{createdApp() ? "App created, but the deploy did not finish" : "Could not create the app"}</span>
                <span class="break-words">{submitError()}</span>
                <Show when={createdApp()}>
                  <div>
                    <Link href={`/apps/${encodeURIComponent(createdApp()!.id)}?tab=deploys`} class="btn btn-sm btn-primary mt-1">
                      Open app deploys
                    </Link>
                  </div>
                </Show>
              </div>
            </div>
          </Show>

          <div class="flex flex-wrap items-center justify-between gap-2">
            <Button variant="ghost" icon="arrow-left" disabled={submitting() || !!createdApp()} onClick={() => setStep(2)}>
              Back
            </Button>
            <div class="flex items-center gap-2">
              <Show when={!createdApp()}>
                <Button variant="primary" icon="rocket" loading={submitting()} disabled={submitting()} onClick={() => void submit()}>
                  {sourceMode() === "none" ? "Create app" : "Create and deploy"}
                </Button>
              </Show>
              <Show when={createdApp() && !submitting()}>
                <Link href={`/apps/${encodeURIComponent(createdApp()!.id)}?tab=deploys`} class="btn btn-primary">
                  Go to app
                </Link>
              </Show>
            </div>
          </div>
        </div>
      </Show>
    </div>
  );
}
