import { createEffect, createMemo, createSignal, For, Show } from "solid-js";
import { createMutation, createQuery, useQueryClient } from "@tanstack/solid-query";
import { getApps, getGames, getMetrics, restartApp, startApp, stopApp } from "../lib/endpoints";
import type { AppSummary, GameServerSummary } from "../lib/types";
import { errorMessage } from "../lib/api";
import { confirmDialog } from "../lib/confirm";
import { toast, toastError } from "../lib/toast";
import { liveHost, streamConnected } from "../lib/live";
import { can, meta } from "../lib/session";
import { navigate } from "../lib/location";
import { Link } from "../components/Link";
import { Icon } from "../components/icons";
import {
  Badge,
  Button,
  Card,
  CopyButton,
  EmptyState,
  ErrorBox,
  Skeleton,
  StateChip,
} from "../components/ui";
import { PageHeader } from "../components/Layout";
import { Sparkline } from "../components/UPlotChart";
import { formatBytes, formatDuration, formatNumber, formatPercent, formatTime, timeAgo } from "../lib/format";

function HostTiles(): any {
  const host = () => liveHost();
  const [history, setHistory] = createSignal<number[]>([]);

  // Track recent CPU for a small trend line.
  let lastTs = 0;
  createEffect(() => {
    const h = host();
    if (h && h.ts !== lastTs) {
      lastTs = h.ts;
      setHistory((prev) => [...prev.slice(-23), h.cpu_pct]);
    }
  });

  const disks = () => {
    const h = host();
    if (!h) return [];
    if (h.disks && h.disks.length > 0) return h.disks;
    if (h.disk_total_bytes > 0) {
      return [{ mount: meta()?.data_dir ?? "Data disk", used_bytes: h.disk_used_bytes, total_bytes: h.disk_total_bytes }];
    }
    return [];
  };

  const Tile = (props: { label: string; value: string; sub?: string; icon?: any; children?: any; tone?: string; title?: string }) => (
    <div class="metric-tile" title={props.title}>
      <div class="flex items-center justify-between gap-2">
        <span class="section-label">{props.label}</span>
        <Show when={props.icon}>
          <span style={{ color: "var(--text-faint)" }}>{props.icon}</span>
        </Show>
      </div>
      <div class="mono text-[19px] font-semibold leading-tight tracking-tight" style={{ color: props.tone ?? "var(--text)" }}>
        {props.value}
      </div>
      <Show when={props.sub}>
        <div class="text-[11.5px] hint truncate">{props.sub}</div>
      </Show>
      {props.children}
    </div>
  );

  return (
    <div class="grid grid-cols-2 md:grid-cols-3 xl:grid-cols-5 gap-2.5">
      <Tile
        label="Host CPU"
        value={host() ? formatPercent(host()!.cpu_pct) : "—"}
        sub={host() ? `Load ${host()!.load1.toFixed(2)}` : "waiting for telemetry"}
        icon={<Icon name="cpu" size={14} />}
      >
        <div class="mt-1 -mb-1">
          <Sparkline values={history().length ? history() : [0]} height={22} />
        </div>
      </Tile>
      <Tile
        label="Memory"
        value={host() ? formatBytes(host()!.mem_used_bytes) : "—"}
        sub={host() ? `of ${formatBytes(host()!.mem_total_bytes)}` : undefined}
      >
        <div class="progress-track mt-1.5">
          <div
            class="progress-fill"
            style={{ width: `${host() && host()!.mem_total_bytes ? Math.min(100, (host()!.mem_used_bytes / host()!.mem_total_bytes) * 100) : 0}%` }}
          />
        </div>
      </Tile>
      <div class="metric-tile" title="All mounted filesystems">
        <div class="flex items-center justify-between gap-2">
          <span class="section-label">Mounted disks</span>
          <span style={{ color: "var(--text-faint)" }}>
            <Icon name="layers" size={14} />
          </span>
        </div>
        <Show
          when={disks().length > 0}
          fallback={<div class="hint text-[11.5px] mt-1">waiting for telemetry</div>}
        >
          <div class="mt-1 flex flex-col gap-2" style={{ "max-height": "190px", "overflow-y": "auto" }}>
            <For each={disks()}>
              {(d) => {
                const pct = () => (d.total_bytes ? Math.min(100, (d.used_bytes / d.total_bytes) * 100) : 0);
                return (
                  <div>
                    <div class="flex items-center justify-between gap-2">
                      <span class="mono text-[11.5px] truncate" title={d.mount}>{d.mount}</span>
                      <span class="mono text-[11px] hint whitespace-nowrap">
                        {formatBytes(d.used_bytes)} / {formatBytes(d.total_bytes)}
                      </span>
                    </div>
                    <div class="progress-track mt-1">
                      <div
                        class="progress-fill"
                        style={{
                          width: `${pct()}%`,
                          background: pct() >= 90 ? "var(--ctp-red)" : pct() >= 75 ? "var(--ctp-yellow)" : undefined,
                        }}
                      />
                    </div>
                  </div>
                );
              }}
            </For>
          </div>
        </Show>
      </div>
      <Tile
        label="Apps"
        value={host() ? `${host()!.running_count}/${host()!.app_count}` : "—"}
        sub={host() ? `running · up ${formatDuration(host()!.uptime_secs)}` : undefined}
        icon={<Icon name="layers" size={14} />}
      />
      <Show when={host()?.temp_c != null}>
        <Tile
          label="Temperature"
          value={`${host()!.temp_c!.toFixed(1)}°C`}
          sub="host sensor"
          tone={host()!.temp_c! >= 80 ? "var(--ctp-red)" : host()!.temp_c! >= 65 ? "var(--ctp-yellow)" : undefined}
        />
      </Show>
    </div>
  );
}

function AppCard(props: { app: AppSummary }): any {
  const app = () => props.app;
  const qc = useQueryClient();

  const metricsQuery = createQuery(() => ({
    queryKey: ["metrics", app().id, "15m", "spark"],
    queryFn: () => getMetrics(app().id, "15m"),
    staleTime: 15000,
    refetchInterval: 30000,
  }));

  const rpsSeries = createMemo(() => {
    const pts = metricsQuery.data?.app ?? [];
    return pts.slice(-24).map((p) => p.req_count / (p.resolution || 10));
  });

  const patchApp = (patch: Partial<AppSummary>) => {
    qc.setQueryData<AppSummary[]>(["apps"], (old) => old?.map((a) => (a.id === app().id ? { ...a, ...patch } : a)));
  };

  const startMut = createMutation(() => ({
    mutationFn: () => startApp(app().id),
    onMutate: () => {
      const prev = { ...app().runtime };
      patchApp({ desired_state: "running", runtime: { ...app().runtime, state: "starting" } });
      return { prev };
    },
    onSuccess: (detail) => {
      qc.setQueryData<AppSummary[]>(["apps"], (old) => old?.map((a) => (a.id === app().id ? detail : a)));
      qc.setQueryData(["app", app().id], detail);
      toast.success(`${app().name} started`);
    },
    onError: (err, _vars, ctx) => {
      if (ctx?.prev) patchApp({ runtime: ctx.prev });
      toastError(err, `Could not start ${app().name}`);
      void qc.invalidateQueries({ queryKey: ["apps"] });
    },
  }));

  const stopMut = createMutation(() => ({
    mutationFn: () => stopApp(app().id),
    onMutate: () => {
      const prev = { ...app().runtime };
      const prevDesired = app().desired_state;
      patchApp({ desired_state: "stopped", runtime: { ...app().runtime, state: "stopped" } });
      return { prev, prevDesired };
    },
    onSuccess: (detail) => {
      qc.setQueryData<AppSummary[]>(["apps"], (old) => old?.map((a) => (a.id === app().id ? detail : a)));
      qc.setQueryData(["app", app().id], detail);
      toast.success(`${app().name} stopped`);
    },
    onError: (err, _vars, ctx) => {
      if (ctx?.prev) patchApp({ runtime: ctx.prev, desired_state: ctx.prevDesired });
      toastError(err, `Could not stop ${app().name}`);
      void qc.invalidateQueries({ queryKey: ["apps"] });
    },
  }));

  const restartMut = createMutation(() => ({
    mutationFn: () => restartApp(app().id),
    onMutate: () => patchApp({ runtime: { ...app().runtime, state: "starting" } }),
    onSuccess: (detail) => {
      qc.setQueryData<AppSummary[]>(["apps"], (old) => old?.map((a) => (a.id === app().id ? detail : a)));
      qc.setQueryData(["app", app().id], detail);
      toast.success(`${app().name} restarted`);
    },
    onError: (err) => {
      toastError(err, `Could not restart ${app().name}`);
      void qc.invalidateQueries({ queryKey: ["apps"] });
    },
  }));

  const busy = () => startMut.isPending || stopMut.isPending || restartMut.isPending;
  const runtime = () => app().runtime;
  const isStopped = () => app().desired_state === "stopped";
  const showAsleep = () => runtime().state === "asleep";

  const onStop = async (e: MouseEvent) => {
    e.stopPropagation();
    const ok = await confirmDialog({
      title: `Stop ${app().name}?`,
      description: `Traffic to port ${app().public_port} will fail until the app is started again.`,
      confirmLabel: "Stop app",
      danger: true,
    });
    if (ok) stopMut.mutate();
  };

  return (
    <div
      class="card app-card cursor-pointer"
      data-ripple="host"
      onClick={(e) => {
        if ((e.target as HTMLElement).closest("button, a")) return;
        navigate(`/apps/${encodeURIComponent(app().id)}`);
      }}
    >
      <div class="flex items-start justify-between gap-2">
        <div class="min-w-0">
          <Link
            href={`/apps/${encodeURIComponent(app().id)}`}
            class="font-semibold text-[15px] tracking-tight block break-words"
            onClick={(e) => e.stopPropagation()}
          >
            {app().name}
          </Link>
          <div class="flex items-center gap-2 mt-0.5 text-[11.5px] mono" style={{ color: "var(--text-muted)" }}>
            <span>{app().proxy_mode.toUpperCase()}</span>
            <span style={{ color: "var(--text-faint)" }}>·</span>
            <span>:{app().public_port}</span>
            <span style={{ color: "var(--text-faint)" }}>→</span>
            <span>:{app().internal_port}</span>
          </div>
        </div>
        <StateChip state={runtime().state} />
      </div>

      <div class="flex flex-wrap items-center gap-1.5">
        <Show when={app().idle_sleep}>
          <Badge tone={showAsleep() ? "yellow" : "default"}>
            {showAsleep() ? "Asleep · wakes on request" : `Awake · sleeps after ${app().idle_timeout_secs}s`}
          </Badge>
        </Show>
        <Show when={!app().public_port_in_range}>
          <Badge tone="yellow" title={app().port_warning ?? "Public port outside configured range"}>
            <Icon name="alert" size={11} /> Port outside range
          </Badge>
        </Show>
        <Show when={runtime().restart_count > 0}>
          <Badge tone="default">restarts {runtime().restart_count}</Badge>
        </Show>
      </div>

      <Show when={app().port_warning}>
        {(warning) => (
          <div class="callout callout-warn flex-col gap-1.5" onClick={(e) => e.stopPropagation()}>
            <div class="leading-snug">
              Public port <span class="mono">:{app().public_port}</span> is outside the configured range. Open it in your firewall with:
            </div>
            <div class="flex items-start gap-1.5">
              <code class="mono text-[11.5px] flex-1 break-all rounded px-1.5 py-1" style={{ background: "var(--bg-crust)" }}>
                {warning()}
              </code>
              <CopyButton value={warning()} size="sm" />
            </div>
          </div>
        )}
      </Show>

      <Show when={runtime().proxy_error}>
        {(err) => (
          <div class="callout callout-danger" role="alert">
            <Icon name="alert" size={14} class="mt-0.5 shrink-0" />
            <span class="text-[12px] break-words">{err()}</span>
          </div>
        )}
      </Show>

      <div class="grid grid-cols-3 gap-2 pt-1 mt-auto">
        <div class="min-w-0">
          <div class="section-label text-[10px]">req/s</div>
          <div class="mono text-[13px] font-semibold">{formatNumber(app().requests_per_sec, 1)}</div>
          <div class="h-6 -ml-1">
            <Sparkline values={rpsSeries().length ? rpsSeries() : [0]} height={24} />
          </div>
        </div>
        <div class="min-w-0">
          <div class="section-label text-[10px]">memory</div>
          <div class="mono text-[13px] font-semibold">{formatBytes(app().memory_bytes)}</div>
          <div class="text-[11px] hint mt-1">CPU {formatPercent(app().cpu_pct)}</div>
        </div>
        <div class="min-w-0">
          <div class="section-label text-[10px]">conns</div>
          <div class="mono text-[13px] font-semibold">{app().active_connections}</div>
          <div class="text-[11px] hint mt-1 truncate">
            {runtime().uptime_secs != null ? `up ${formatDuration(runtime().uptime_secs)}` : runtime().reason ?? "—"}
          </div>
        </div>
      </div>

      <div class="flex items-center gap-1.5 pt-1" onClick={(e) => e.stopPropagation()}>
        <Show
          when={!isStopped()}
          fallback={
            <Button
              size="sm"
              variant="primary"
              icon="play"
              loading={startMut.isPending}
              disabled={busy()}
              onClick={(e) => {
                e.stopPropagation();
                startMut.mutate();
              }}
            >
              Start
            </Button>
          }
        >
          <Button
            size="sm"
            icon="stop"
            loading={stopMut.isPending}
            disabled={busy()}
            onClick={onStop}
            title="Stop app"
          >
            Stop
          </Button>
          <Button
            size="sm"
            variant="soft"
            icon="restart"
            loading={restartMut.isPending}
            disabled={busy()}
            onClick={(e) => {
              e.stopPropagation();
              restartMut.mutate();
            }}
            title="Restart app"
          >
            Restart
          </Button>
        </Show>
        <div class="flex-1" />
        <Link
          href={`/apps/${encodeURIComponent(app().id)}`}
          class="btn btn-ghost btn-sm"
          onClick={(e) => e.stopPropagation()}
        >
          Details
          <Icon name="chevron-right" size={13} />
        </Link>
      </div>
      <Show when={runtime().reason && (runtime().state === "crashed" || runtime().state === "unhealthy")}>
        <div class="text-[11.5px]" style={{ color: "var(--ctp-red)" }}>
          {runtime().reason}
        </div>
      </Show>
      <Show when={metricsQuery.isError}>
        <div class="text-[11px]" style={{ color: "var(--text-faint)" }} title={errorMessage(metricsQuery.error)}>
          metrics unavailable
        </div>
      </Show>
    </div>
  );
}

function LoadingGrid(): any {
  return (
    <div class="grid grid-cols-1 md:grid-cols-2 xl:grid-cols-3 gap-3">
      <For each={[0, 1, 2, 3, 4, 5]}>
        {() => (
          <div class="card card-pad flex flex-col gap-3">
            <div class="flex justify-between gap-2">
              <Skeleton style={{ width: "45%", height: "18px" }} />
              <Skeleton style={{ width: "72px", height: "22px", "border-radius": "999px" }} />
            </div>
            <Skeleton style={{ width: "35%", height: "12px" }} />
            <Skeleton style={{ height: "44px" }} />
            <div class="flex gap-2">
              <Skeleton style={{ width: "72px", height: "28px" }} />
              <Skeleton style={{ width: "86px", height: "28px" }} />
            </div>
          </div>
        )}
      </For>
    </div>
  );
}

function GameCard(props: { game: GameServerSummary }): any {
  const g = () => props.game;
  const host = () => (typeof window !== "undefined" ? window.location.hostname : "localhost");
  return (
    <div
      class="card app-card cursor-pointer"
      data-ripple="host"
      onClick={(e) => {
        if ((e.target as HTMLElement).closest("button, a")) return;
        navigate(`/games/${encodeURIComponent(g().id)}`);
      }}
    >
      <div class="flex items-start justify-between gap-2">
        <div class="min-w-0">
          <Link
            href={`/games/${encodeURIComponent(g().id)}`}
            class="font-semibold text-[15px] tracking-tight block break-words"
            onClick={(e) => e.stopPropagation()}
          >
            {g().name}
          </Link>
          <div class="flex flex-wrap items-center gap-x-2 gap-y-0.5 mt-0.5 text-[11.5px] mono" style={{ color: "var(--text-muted)" }}>
            <span>Minecraft {g().mc_version}</span>
            <span style={{ color: "var(--text-faint)" }}>·</span>
            <span>{g().loader === "easy-horizon" ? "Easy Horizon" : "Fabric"}</span>
            <span style={{ color: "var(--text-faint)" }}>·</span>
            <span>:{g().public_port}</span>
          </div>
        </div>
        <Show
          when={g().install_state === "installing"}
          fallback={
            <Show when={g().install_state === "failed"} fallback={<StateChip state={g().runtime.state} />}>
              <Badge tone="red">Install failed</Badge>
            </Show>
          }
        >
          <Badge tone="blue">
            <span class="spinner" style={{ width: "11px", height: "11px" }} /> Installing
          </Badge>
        </Show>
      </div>
      <div class="flex flex-wrap items-center gap-1.5 mt-3">
        <Badge>Minecraft</Badge>
        <Show when={g().java_major}>
          <Badge>Java {g().java_major}</Badge>
        </Show>
        <Show when={g().loader === "easy-horizon"}>
          <Badge>Rust</Badge>
        </Show>
        <Show when={g().mods_count > 0}>
          <Badge tone="accent">{g().mods_count} mod{g().mods_count === 1 ? "" : "s"}</Badge>
        </Show>
        <Show when={g().loader !== "easy-horizon"}>
          <Badge>{g().memory_mb} MB</Badge>
        </Show>
      </div>
      <div class="grid grid-cols-3 gap-2 pt-2 mt-1">
        <div class="min-w-0">
          <div class="section-label text-[10px]">memory</div>
          <div class="mono text-[13px] font-semibold">{g().runtime.state === "stopped" ? "—" : formatBytes(g().memory_bytes)}</div>
          <div class="text-[11px] hint mt-0.5 truncate">
            {g().loader === "easy-horizon" ? "Rust server" : `heap ${g().memory_mb} MB`}
          </div>
        </div>
        <div class="min-w-0">
          <div class="section-label text-[10px]">cpu</div>
          <div class="mono text-[13px] font-semibold">{g().runtime.state === "stopped" ? "—" : formatPercent(g().cpu_pct)}</div>
        </div>
        <div class="min-w-0">
          <div class="section-label text-[10px]">uptime</div>
          <div class="mono text-[13px] font-semibold">
            {g().runtime.uptime_secs != null ? formatDuration(g().runtime.uptime_secs) : "—"}
          </div>
        </div>
      </div>
      <div class="mt-2 flex flex-wrap items-center justify-between gap-2 pt-2.5" style={{ "border-top": "1px solid var(--border)" }}>
        <span class="hint text-[11.5px] mono truncate" title={`${host()}:${g().public_port}`}>
          {host()}:{g().public_port}
        </span>
        <span class="hint text-[11.5px]">{g().server_dir}</span>
      </div>
    </div>
  );
}

export function OverviewPage(): any {
  const appsQuery = createQuery(() => ({
    queryKey: ["apps"],
    queryFn: getApps,
    refetchInterval: 30000,
  }));

  const apps = () => appsQuery.data ?? [];
  const gamesQuery = createQuery(() => ({
    queryKey: ["games"],
    queryFn: getGames,
    refetchInterval: 15000,
  }));
  const games = () => gamesQuery.data ?? [];

  return (
    <div class="page">
      <PageHeader
        title="Overview"
        subtitle="Live host stats and the apps and game servers Kriel runs."
        actions={
          <div class="flex items-center gap-2">
            <span class="badge" title={streamConnected() ? "Receiving live updates" : "Reconnecting to live stream"}>
              <span
                class="status-dot"
                data-state={streamConnected() ? "healthy" : "starting"}
                aria-hidden="true"
              />
              {streamConnected() ? "Live" : "Reconnecting"}
            </span>
            <Show when={can("can_manage_services")}>
              <Link href="/services/new" class="btn btn-primary">
                <Icon name="plus" size={15} />
                New service
              </Link>
            </Show>
          </div>
        }
      />

      <section aria-label="Host metrics" class="mb-6">
        <HostTiles />
      </section>

      <section aria-label="Game servers" class="mb-6">
        <div class="flex items-center justify-between gap-3 mb-3">
          <div class="flex items-center gap-2">
            <h2 class="text-[16px] font-semibold tracking-tight">Game servers</h2>
            <Show when={gamesQuery.data}>
              <Badge>{games().length}</Badge>
            </Show>
          </div>
        </div>
        <Show when={gamesQuery.isError}>
          <ErrorBox message={errorMessage(gamesQuery.error)} onRetry={() => void gamesQuery.refetch()} />
        </Show>
        <Show when={gamesQuery.data && games().length === 0}>
          <Card>
            <EmptyState
              icon="layers"
              title="No game servers yet"
              description="Install a Minecraft Java server with Fabric or Easy Horizon. Kriel sets up the server files and adds a console and file browser."
              action={
                <Show when={can("can_manage_services")}>
                  <Link href="/games/new" class="btn btn-primary">
                    <Icon name="plus" size={15} />
                    Add a game server
                  </Link>
                </Show>
              }
            />
          </Card>
        </Show>
        <Show when={games().length > 0}>
          <div class="grid grid-cols-1 md:grid-cols-2 xl:grid-cols-3 gap-3">
            <For each={games()}>{(g) => <GameCard game={g} />}</For>
          </div>
        </Show>
      </section>

      <section aria-label="Apps">
        <div class="flex items-center justify-between gap-3 mb-3">
          <div class="flex items-center gap-2">
            <h2 class="text-[16px] font-semibold tracking-tight">Apps</h2>
            <Show when={appsQuery.data}>
              <Badge>{apps().length}</Badge>
            </Show>
          </div>
        </div>

        <Show when={appsQuery.isPending}>
          <LoadingGrid />
        </Show>
        <Show when={appsQuery.isError && !appsQuery.data}>
          <ErrorBox
            message={errorMessage(appsQuery.error)}
            onRetry={() => void appsQuery.refetch()}
          />
        </Show>
        <Show when={appsQuery.data && apps().length === 0}>
          <Card>
            <EmptyState
              icon="rocket"
              title="No app services yet"
              description="Host a binary, archive or existing executable. Each app gets a managed port, a proxy (HTTP, WebSocket, TCP or UDP), logs, metrics and auto-restart."
              action={
                <Show when={can("can_manage_services")}>
                  <div class="flex flex-wrap justify-center gap-2">
                    <Link href="/services/new" class="btn btn-primary">
                      <Icon name="plus" size={15} />
                      Create your first service
                    </Link>
                  </div>
                </Show>
              }
            />
          </Card>
        </Show>
        <Show when={apps().length > 0}>
          <div class="grid grid-cols-1 md:grid-cols-2 xl:grid-cols-3 gap-3">
            <For each={apps()}>{(app) => <AppCard app={app} />}</For>
          </div>
        </Show>
      </section>

      <Show when={liveHost()}>
        <div class="mt-5 text-[11.5px] hint flex items-center gap-1.5">
          <Icon name="clock" size={12} />
          Snapshot updated {formatTime(liveHost()!.ts)} · {timeAgo(liveHost()!.ts)}
        </div>
      </Show>
    </div>
  );
}
