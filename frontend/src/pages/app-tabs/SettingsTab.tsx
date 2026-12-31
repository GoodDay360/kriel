import { createMemo, createSignal, For, Show } from "solid-js";
import { createMutation, type QueryClient } from "@tanstack/solid-query";
import { deleteApp, patchApp } from "../../lib/endpoints";
import { errorMessage } from "../../lib/api";
import type { AppDetail, AppUpdate, HealthType, ProxyMode, RestartPolicy } from "../../lib/types";
import { can, meta } from "../../lib/session";
import { confirmDialog } from "../../lib/confirm";
import { toast, toastError } from "../../lib/toast";
import { navigate } from "../../lib/location";
import { publicPortWarning, validPort } from "../../lib/format";
import { Badge, Button, Card, CardHeader, Field, Toggle } from "../../components/ui";
import { EnvEditor } from "../../components/EnvEditor";
import { Icon } from "../../components/icons";

interface FormState {
  name: string;
  proxy_mode: ProxyMode;
  public_port: string;
  internal_port: string;
  idle_sleep: boolean;
  idle_timeout_secs: string;
  health_type: HealthType;
  health_path: string;
  health_interval_secs: string;
  health_timeout_secs: string;
  health_failure_threshold: string;
  restart_policy: RestartPolicy;
  start_timeout_secs: string;
  grace_secs: string;
  env_port_var: string;
  args_template: string;
  command: string;
  working_dir: string;
  data_dir: string;
  website: string;
  run_as_user: string;
  memory_mb: string;
  cpu_quota_pct: string;
}

function fromApp(app: AppDetail): FormState {
  return {
    name: app.name,
    proxy_mode: app.proxy_mode,
    public_port: String(app.public_port),
    internal_port: String(app.internal_port),
    idle_sleep: app.idle_sleep,
    idle_timeout_secs: String(app.idle_timeout_secs),
    health_type: app.health_type,
    health_path: app.health_path ?? "",
    health_interval_secs: String(app.health_interval_secs),
    health_timeout_secs: String(app.health_timeout_secs),
    health_failure_threshold: String(app.health_failure_threshold),
    restart_policy: app.restart_policy,
    start_timeout_secs: String(app.start_timeout_secs),
    grace_secs: String(app.grace_secs),
    env_port_var: app.env_port_var,
    args_template: app.args_template,
    command: app.command ?? "",
    working_dir: app.working_dir ?? "",
    data_dir: app.data_dir,
    website: app.website ?? "",
    run_as_user: app.run_as_user ?? "",
    memory_mb: app.limits.memory_mb != null ? String(app.limits.memory_mb) : "",
    cpu_quota_pct: app.limits.cpu_quota_pct != null ? String(app.limits.cpu_quota_pct) : "",
  };
}

function positiveInt(v: string): boolean {
  const n = Number(v);
  return v.trim() !== "" && Number.isInteger(n) && n >= 1;
}

function validate(f: FormState): Partial<Record<keyof FormState, string>> {
  const errs: Partial<Record<keyof FormState, string>> = {};
  if (!f.name.trim()) errs.name = "Name is required.";
  if (!validPort(Number(f.public_port))) errs.public_port = "Public port must be an integer between 1 and 65535.";
  if (f.internal_port.trim() && !validPort(Number(f.internal_port))) errs.internal_port = "Internal port must be between 1 and 65535, or leave blank for auto.";
  if (!positiveInt(f.idle_timeout_secs)) errs.idle_timeout_secs = "Enter a number of seconds (1 or more).";
  if (f.health_type === "http" && !f.health_path.trim()) errs.health_path = "HTTP health checks need a path (for example /health).";
  if (f.health_path.trim() && !f.health_path.trim().startsWith("/")) errs.health_path = "Health path should start with /.";
  if (!positiveInt(f.health_interval_secs)) errs.health_interval_secs = "Enter seconds (1 or more).";
  if (!positiveInt(f.health_timeout_secs)) errs.health_timeout_secs = "Enter seconds (1 or more).";
  if (!positiveInt(f.health_failure_threshold)) errs.health_failure_threshold = "Enter a threshold (1 or more).";
  if (!positiveInt(f.start_timeout_secs)) errs.start_timeout_secs = "Enter seconds (1 or more).";
  if (!positiveInt(f.grace_secs)) errs.grace_secs = "Enter seconds (0 or more).";
  if (!f.grace_secs.trim() || Number(f.grace_secs) < 0 || !Number.isInteger(Number(f.grace_secs))) errs.grace_secs = "Grace period must be 0 or more seconds.";
  if (f.env_port_var.trim() && !/^[A-Za-z_][A-Za-z0-9_]*$/.test(f.env_port_var.trim())) errs.env_port_var = "Env var name can only contain letters, digits and underscores.";
  if (!f.data_dir.trim()) errs.data_dir = "Data directory is required.";
  const site = f.website.trim();
  if (site && (/\s/.test(site) || site.length > 2048)) errs.website = "Website must be a URL without spaces (max 2048 characters).";
  else if (site && site.includes("://") && !/^https?:\/\//i.test(site)) errs.website = "Website must start with http:// or https:// (or leave it off and just enter example.com).";
  if (f.memory_mb.trim() && !positiveInt(f.memory_mb)) errs.memory_mb = "Memory limit must be a positive integer (MiB).";
  if (f.cpu_quota_pct.trim()) {
    const n = Number(f.cpu_quota_pct);
    if (!Number.isFinite(n) || n <= 0) errs.cpu_quota_pct = "CPU quota must be a positive number.";
  }
  return errs;
}

export function SettingsTab(props: { app: AppDetail; qc: QueryClient }): any {
  const appId = () => props.app.id;
  const [form, setForm] = createSignal<FormState>(fromApp(props.app));
  const [touchedSubmit, setTouchedSubmit] = createSignal(false);
  const [saving, setSaving] = createSignal(false);
  const [saveError, setSaveError] = createSignal<string | null>(null);
  const [savedTick, setSavedTick] = createSignal(0);

  const set = <K extends keyof FormState>(key: K, value: FormState[K]) => {
    setForm((prev) => ({ ...prev, [key]: value }));
  };

  const errors = createMemo(() => validate(form()));
  const hasErrors = () => Object.keys(errors()).length > 0;
  const err = (key: keyof FormState) => (touchedSubmit() ? errors()[key] ?? null : null);

  const features = () => meta()?.features;
  const runAsSupported = () => features()?.run_as_user ?? false;
  const limitsSupported = () => features()?.resource_limits ?? false;
  const portRange = (): [number, number] => meta()?.defaults.public_port_range ?? [1, 65535];
  const portWarningPreview = () => publicPortWarning(Number(form().public_port), portRange());

  const buildPayload = (): AppUpdate => {
    const f = form();
    const body: AppUpdate = {
      name: f.name.trim(),
      proxy_mode: f.proxy_mode,
      public_port: Number(f.public_port),
      idle_sleep: f.idle_sleep,
      idle_timeout_secs: Number(f.idle_timeout_secs),
      health_type: f.health_type,
      health_path: f.health_type === "http" ? f.health_path.trim() : f.health_path.trim(),
      health_interval_secs: Number(f.health_interval_secs),
      health_timeout_secs: Number(f.health_timeout_secs),
      health_failure_threshold: Number(f.health_failure_threshold),
      restart_policy: f.restart_policy,
      start_timeout_secs: Number(f.start_timeout_secs),
      grace_secs: Number(f.grace_secs),
      env_port_var: f.env_port_var.trim(),
      args_template: f.args_template.trim(),
      command: f.command.trim() || null,
      working_dir: f.working_dir.trim() || null,
      data_dir: f.data_dir.trim(),
      website: f.website.trim(),
    };
    if (f.internal_port.trim()) body.internal_port = Number(f.internal_port);
    if (runAsSupported()) body.run_as_user = f.run_as_user.trim() || null;
    if (limitsSupported()) {
      body.limits = {
        memory_mb: f.memory_mb.trim() ? Number(f.memory_mb) : null,
        cpu_quota_pct: f.cpu_quota_pct.trim() ? Number(f.cpu_quota_pct) : null,
      };
    }
    return body;
  };

  const saveMut = createMutation(() => ({
    mutationFn: () => patchApp(appId(), buildPayload()),
    onSuccess: (detail) => {
      props.qc.setQueryData(["app", appId()], detail);
      props.qc.setQueryData<AppDetail[]>(["apps"], (old) => old?.map((a) => (a.id === detail.id ? detail : a)));
      setForm(fromApp(detail));
      setTouchedSubmit(false);
      setSavedTick((t) => t + 1);
      toast.success("Settings saved", "Port, proxy and env changes apply live.");
      void props.qc.invalidateQueries({ queryKey: ["app", appId()] });
      void props.qc.invalidateQueries({ queryKey: ["apps"] });
      void props.qc.invalidateQueries({ queryKey: ["events", appId()] });
    },
    onError: (e) => {
      setSaveError(errorMessage(e));
      toastError(e, "Could not save settings");
    },
    onMutate: () => {
      setSaveError(null);
    },
  }));

  const onSubmit = (e: Event) => {
    e.preventDefault();
    setTouchedSubmit(true);
    if (hasErrors()) return;
    setSaving(true);
    saveMut.mutate(undefined, {
      onSettled: () => setSaving(false),
    });
  };

  const deleteMut = createMutation(() => ({
    mutationFn: () => deleteApp(appId()),
    onSuccess: () => {
      toast.success(`${props.app.name} deleted`);
      props.qc.setQueryData<AppDetail[]>(["apps"], (old) => old?.filter((a) => a.id !== appId()));
      props.qc.removeQueries({ queryKey: ["app", appId()] });
      void props.qc.invalidateQueries({ queryKey: ["apps"] });
      navigate("/", { replace: true });
    },
    onError: (e) => toastError(e, "Could not delete app"),
  }));

  const askDelete = async () => {
    const ok = await confirmDialog({
      title: `Delete ${props.app.name}?`,
      description:
        "This stops the app, removes all releases, deploy history, env vars and the app data folder, and frees its ports. This cannot be undone.",
      confirmLabel: "Delete app permanently",
      danger: true,
      requireText: props.app.name,
    });
    if (ok) deleteMut.mutate();
  };

  const featureNotes = () => props.app.feature_notes;

  return (
    <div class="flex flex-col gap-3.5">
      <Show when={featureNotes().length > 0}>
        <div class="flex flex-col gap-2">
          <For each={featureNotes()}>
            {(n) => (
              <div class="callout callout-info">
                <Icon name="info" size={15} class="mt-0.5 shrink-0" />
                <span>
                  <strong class="capitalize">{n.feature.replace(/_/g, " ")}:</strong> {n.message}
                </span>
              </div>
            )}
          </For>
        </div>
      </Show>

      <Show when={can("can_manage_services")}>
      <form onSubmit={onSubmit} class="flex flex-col gap-3.5" novalidate>
        <Card>
          <CardHeader>
            <div class="card-title">
              <Icon name="settings" size={15} />
              Configuration
            </div>
            <Show when={savedTick() > 0 && !hasErrors()}>
              <span class="hint text-[12px]">Last saved just now</span>
            </Show>
          </CardHeader>
          <div class="p-4 flex flex-col gap-5">
            {/** Identity */}
            <section class="grid grid-cols-1 md:grid-cols-2 gap-3.5">
              <Field label="Name" for="s-name" required error={err("name")}>
                <input id="s-name" class="input" value={form().name} onInput={(e) => set("name", e.currentTarget.value)} />
              </Field>
              <Field
                label="Website (optional)"
                for="s-website"
                error={err("website")}
                hint="Shown as a link on the Overview tab. Example: example.com or https://example.com."
              >
                <input
                  id="s-website"
                  class="input"
                  type="text"
                  inputmode="url"
                  autocomplete="off"
                  spellcheck={false}
                  placeholder="https://example.com"
                  value={form().website}
                  onInput={(e) => set("website", e.currentTarget.value)}
                />
              </Field>
              <Field label="Proxy mode" for="s-proxy" hint="HTTP adds routing, headers and HTTP health checks, and handles WebSocket upgrades. ws is WebSocket/HTTP only. tcp forwards raw streams. udp relays UDP packets.">
                <select id="s-proxy" class="select" value={form().proxy_mode} onChange={(e) => set("proxy_mode", e.currentTarget.value as ProxyMode)}>
                  <option value="http">http (HTTP + WebSocket)</option>
                  <option value="ws">ws (WebSocket / HTTP upgrade)</option>
                  <option value="tcp">tcp</option>
                  <option value="udp">udp</option>
                </select>
              </Field>
              <Field label="Public port" for="s-public-port" error={err("public_port")} hint={`Range ${portRange()[0]}–${portRange()[1]}. Changes apply live.`}>
                <input
                  id="s-public-port"
                  class="input mono-input"
                  type="number"
                  min="1"
                  max="65535"
                  value={form().public_port}
                  onInput={(e) => set("public_port", e.currentTarget.value)}
                />
              </Field>
              <Field label="Internal port" for="s-internal-port" error={err("internal_port")} hint="Port the app process listens on. Blank = auto-assigned.">
                <input
                  id="s-internal-port"
                  class="input mono-input"
                  type="number"
                  min="1"
                  max="65535"
                  value={form().internal_port}
                  onInput={(e) => set("internal_port", e.currentTarget.value)}
                />
              </Field>
              <Show when={portWarningPreview()}>
                {(warn) => (
                  <div class="md:col-span-2 callout callout-warn">
                    <Icon name="alert" size={15} class="mt-0.5 shrink-0" />
                    <span>{warn()}</span>
                  </div>
                )}
              </Show>
            </section>

            <hr class="divider" />

            {/** Idle sleep & health */}
            <section class="flex flex-col gap-3.5">
              <div class="section-label">Sleep &amp; health</div>
              <div class="grid grid-cols-1 md:grid-cols-2 gap-3.5">
                <div class="flex flex-col gap-2">
                  <Toggle checked={form().idle_sleep} onChange={(v) => set("idle_sleep", v)} label="Idle sleep (auto-sleep when unused)" />
                  <Show when={form().idle_sleep}>
                    <Field label="Idle timeout (seconds)" for="s-idle" error={err("idle_timeout_secs")}>
                      <input
                        id="s-idle"
                        class="input mono-input"
                        type="number"
                        min="1"
                        value={form().idle_timeout_secs}
                        onInput={(e) => set("idle_timeout_secs", e.currentTarget.value)}
                      />
                    </Field>
                  </Show>
                </div>
                <div class="grid grid-cols-2 gap-3">
                  <Field label="Health check" for="s-health-type">
                    <select id="s-health-type" class="select" value={form().health_type} onChange={(e) => set("health_type", e.currentTarget.value as HealthType)}>
                      <option value="none">none</option>
                      <option value="tcp">tcp</option>
                      <option value="http">http</option>
                    </select>
                  </Field>
                  <Field label="Interval (s)" for="s-health-interval" error={err("health_interval_secs")}>
                    <input
                      id="s-health-interval"
                      class="input mono-input"
                      type="number"
                      min="1"
                      value={form().health_interval_secs}
                      onInput={(e) => set("health_interval_secs", e.currentTarget.value)}
                    />
                  </Field>
                  <Field label="Timeout (s)" for="s-health-timeout" error={err("health_timeout_secs")}>
                    <input
                      id="s-health-timeout"
                      class="input mono-input"
                      type="number"
                      min="1"
                      value={form().health_timeout_secs}
                      onInput={(e) => set("health_timeout_secs", e.currentTarget.value)}
                    />
                  </Field>
                  <Field label="Failure threshold" for="s-health-failures" error={err("health_failure_threshold")}>
                    <input
                      id="s-health-failures"
                      class="input mono-input"
                      type="number"
                      min="1"
                      value={form().health_failure_threshold}
                      onInput={(e) => set("health_failure_threshold", e.currentTarget.value)}
                    />
                  </Field>
                </div>
              </div>
              <Show when={form().health_type === "http"}>
                <Field label="Health path" for="s-health-path" error={err("health_path")} hint="Sent to the app's internal port over HTTP.">
                  <input
                    id="s-health-path"
                    class="input mono-input"
                    placeholder="/health"
                    value={form().health_path}
                    onInput={(e) => set("health_path", e.currentTarget.value)}
                  />
                </Field>
              </Show>
              <div class="grid grid-cols-1 md:grid-cols-3 gap-3.5">
                <Field label="Restart policy" for="s-restart">
                  <select id="s-restart" class="select" value={form().restart_policy} onChange={(e) => set("restart_policy", e.currentTarget.value as RestartPolicy)}>
                    <option value="on-failure">on-failure</option>
                    <option value="always">always</option>
                    <option value="never">never</option>
                  </select>
                </Field>
                <Field label="Start timeout (s)" for="s-start-timeout" error={err("start_timeout_secs")}>
                  <input
                    id="s-start-timeout"
                    class="input mono-input"
                    type="number"
                    min="1"
                    value={form().start_timeout_secs}
                    onInput={(e) => set("start_timeout_secs", e.currentTarget.value)}
                  />
                </Field>
                <Field label="Grace period (s)" for="s-grace" error={err("grace_secs")} hint="Time between SIGTERM and SIGKILL.">
                  <input
                    id="s-grace"
                    class="input mono-input"
                    type="number"
                    min="0"
                    value={form().grace_secs}
                    onInput={(e) => set("grace_secs", e.currentTarget.value)}
                  />
                </Field>
              </div>
            </section>

            <hr class="divider" />

            {/** Process */}
            <section class="flex flex-col gap-3.5">
              <div class="section-label">Process &amp; files</div>
              <div class="grid grid-cols-1 md:grid-cols-2 gap-3.5">
                <Field label="Port env var" for="s-env-port" error={err("env_port_var")} hint="Env var that receives the internal port.">
                  <input
                    id="s-env-port"
                    class="input mono-input"
                    value={form().env_port_var}
                    onInput={(e) => set("env_port_var", e.currentTarget.value)}
                  />
                </Field>
                <Field
                  label="Arguments (optional)"
                  for="s-args"
                  hint="Extra command-line arguments passed to the executable; leave empty for none. Whitespace splits arguments, quotes keep spaces. Placeholders: {port}, {host}, {data_dir}."
                >
                  <input
                    id="s-args"
                    class="input mono-input"
                    placeholder="--port {port} --data {data_dir}"
                    value={form().args_template}
                    onInput={(e) => set("args_template", e.currentTarget.value)}
                  />
                </Field>
                <Field label="Command override" for="s-command" hint="Leave empty to run the deployed executable. Empty clears the override.">
                  <input
                    id="s-command"
                    class="input mono-input"
                    placeholder="(deployed executable)"
                    value={form().command}
                    onInput={(e) => set("command", e.currentTarget.value)}
                  />
                </Field>
                <Field label="Working directory" for="s-workdir" hint="Leave empty for the app data directory.">
                  <input
                    id="s-workdir"
                    class="input mono-input"
                    placeholder="(default)"
                    value={form().working_dir}
                    onInput={(e) => set("working_dir", e.currentTarget.value)}
                  />
                </Field>
                <Field label="Data directory" for="s-datadir" error={err("data_dir")} hint="This does not move existing files. It changes the folder used from now on.">
                  <input
                    id="s-datadir"
                    class="input mono-input"
                    value={form().data_dir}
                    onInput={(e) => set("data_dir", e.currentTarget.value)}
                  />
                </Field>
                <div class="grid grid-cols-1 gap-3.5">
                  <Field
                    label="Run as user"
                    for="s-run-as"
                    error={err("run_as_user")}
                    hint={runAsSupported() ? "Leave empty to run as the Kriel process user." : features()?.run_as_user_note ?? "Not supported on this platform."}
                  >
                    <input
                      id="s-run-as"
                      class="input mono-input"
                      disabled={!runAsSupported()}
                      placeholder={runAsSupported() ? "current user" : "unsupported"}
                      value={form().run_as_user}
                      onInput={(e) => set("run_as_user", e.currentTarget.value)}
                    />
                  </Field>
                  <Show when={!runAsSupported()}>
                    <div class="callout">
                      <Icon name="info" size={15} class="mt-0.5 shrink-0" />
                      <span>Run-as-user is disabled on {features()?.platform ?? "this OS"}/{features()?.arch ?? "?"}. {features()?.run_as_user_note}</span>
                    </div>
                  </Show>
                </div>
              </div>
            </section>

            <hr class="divider" />

            {/** Limits */}
            <section class="flex flex-col gap-3.5">
              <div class="flex items-center gap-2">
                <div class="section-label">Resource limits</div>
                <Show when={limitsSupported()}>
                  <Badge tone="green">{features()?.limits_kind}</Badge>
                </Show>
                <Show when={!limitsSupported()}>
                  <Badge tone="yellow">unsupported</Badge>
                </Show>
              </div>
              <Show when={!limitsSupported()}>
                <div class="callout">
                  <Icon name="info" size={15} class="mt-0.5 shrink-0" />
                  <span>
                    Resource limits are unavailable on this host ({features()?.limits_kind ?? "none"}). {features()?.resource_limits_note}
                  </span>
                </div>
              </Show>
              <div class="grid grid-cols-1 md:grid-cols-2 gap-3.5">
                <Field label="Memory limit (MiB)" for="s-mem" error={err("memory_mb")} hint="Blank = unlimited. Enforced by the OS.">
                  <input
                    id="s-mem"
                    class="input mono-input"
                    type="number"
                    min="1"
                    disabled={!limitsSupported()}
                    placeholder="unlimited"
                    value={form().memory_mb}
                    onInput={(e) => set("memory_mb", e.currentTarget.value)}
                  />
                </Field>
                <Field label="CPU quota (%)" for="s-cpu" error={err("cpu_quota_pct")} hint="100 = one full core. Blank = unlimited.">
                  <input
                    id="s-cpu"
                    class="input mono-input"
                    type="number"
                    min="1"
                    disabled={!limitsSupported()}
                    placeholder="unlimited"
                    value={form().cpu_quota_pct}
                    onInput={(e) => set("cpu_quota_pct", e.currentTarget.value)}
                  />
                </Field>
              </div>
              <Show when={limitsSupported()}>
                <p class="hint">
                  Limits kind: <code class="mono">{features()?.limits_kind}</code>. {features()?.resource_limits_note}
                </p>
              </Show>
            </section>

            <Show when={saveError()}>
              <div class="callout callout-danger" role="alert">
                <Icon name="alert" size={15} class="mt-0.5 shrink-0" />
                <span>{saveError()}</span>
              </div>
            </Show>

            <Show when={touchedSubmit() && hasErrors()}>
              <div class="callout callout-warn" role="alert">
                <Icon name="alert" size={15} class="mt-0.5 shrink-0" />
                <span>Fix the highlighted fields before saving.</span>
              </div>
            </Show>

            <div class="flex flex-wrap items-center justify-end gap-2">
              <Button
                variant="ghost"
                onClick={() => {
                  setForm(fromApp(props.app));
                  setTouchedSubmit(false);
                  setSaveError(null);
                }}
              >
                Reset
              </Button>
              <Button type="submit" variant="primary" loading={saving()} disabled={saving()}>
                Save settings
              </Button>
            </div>
          </div>
        </Card>
      </form>
      </Show>

      <Show when={can("can_manage_services")}>
        <EnvEditor app={props.app} />
      </Show>

      <Show when={can("can_delete_services")}>
      <Card>
        <CardHeader>
          <div class="card-title" style={{ color: "var(--ctp-red)" }}>
            <Icon name="alert" size={15} />
            Danger zone
          </div>
        </CardHeader>
        <div class="p-4 flex flex-wrap items-center justify-between gap-3">
          <div class="min-w-0">
            <div class="font-semibold text-[13.5px]">Delete this app</div>
            <p class="hint mt-0.5 max-w-xl">
              Stops the app, removes every release, deploy history, env var and its data folder, and releases its ports. This cannot be undone.
            </p>
          </div>
          <Button variant="danger" icon="trash" loading={deleteMut.isPending} onClick={() => void askDelete()}>
            Delete app
          </Button>
        </div>
      </Card>
      </Show>
    </div>
  );
}
