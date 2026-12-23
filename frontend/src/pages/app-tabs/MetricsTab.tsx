import { createMemo, createSignal, For, Show } from "solid-js";
import { createQuery } from "@tanstack/solid-query";
import type uPlot from "uplot";
import { getMetrics } from "../../lib/endpoints";
import type { AppDetail, AppMetricsResponse, MetricPoint, MetricRange } from "../../lib/types";
import { errorMessage } from "../../lib/api";
import { UPlotChart } from "../../components/UPlotChart";
import { Card, EmptyState, ErrorBox, Skeleton } from "../../components/ui";
import { themeState } from "../../lib/themeRuntime";
import { meta } from "../../lib/session";
import { formatBytes, formatNumber } from "../../lib/format";

const RANGES: { id: MetricRange; label: string }[] = [
  { id: "15m", label: "15m" },
  { id: "1h", label: "1h" },
  { id: "24h", label: "24h" },
  { id: "7d", label: "7d" },
];

const STATUS_COLORS = ["var(--ctp-green)", "var(--ctp-teal)", "var(--ctp-blue)", "var(--ctp-yellow)", "var(--ctp-peach)", "var(--ctp-red)", "var(--ctp-mauve)", "var(--ctp-pink)", "var(--ctp-sky)", "var(--ctp-lavender)"];

function aligned<T extends { ts: number }>(points: T[], y: (p: T) => number | null | undefined): uPlot.AlignedData {
  const xs = points.map((p) => p.ts / 1000);
  const ys = points.map((p) => {
    const v = y(p);
    return v == null || !Number.isFinite(v) ? null : v;
  });
  return [xs, ys] as unknown as uPlot.AlignedData;
}

function alignedMulti<T extends { ts: number }>(points: T[], series: ((p: T) => number | null | undefined)[]): uPlot.AlignedData {
  const xs = points.map((p) => p.ts / 1000);
  const cols = series.map((fn) =>
    points.map((p) => {
      const v = fn(p);
      return v == null || !Number.isFinite(v) ? null : v;
    }),
  );
  return [xs, ...cols] as unknown as uPlot.AlignedData;
}

function ChartCard(props: { title: string; subtitle?: string; children: any; empty?: boolean; emptyText?: string }): any {
  return (
    <Card padded>
      <div class="flex items-baseline justify-between gap-2 mb-2">
        <div>
          <div class="card-title">{props.title}</div>
          <Show when={props.subtitle}>
            <div class="hint text-[11.5px] mt-0.5">{props.subtitle}</div>
          </Show>
        </div>
      </div>
      <Show when={!props.empty} fallback={<div class="h-full grid place-items-center hint text-[12.5px] py-10">{props.emptyText ?? "No data in this range"}</div>}>
        {props.children}
      </Show>
    </Card>
  );
}

export function MetricsTab(props: { app: AppDetail }): any {
  const [range, setRange] = createSignal<MetricRange>("15m");
  const query = createQuery(() => ({
    queryKey: ["app-metrics", props.app.id, range()],
    queryFn: () => getMetrics(props.app.id, range()),
    refetchInterval: 15000,
  }));

  const data = (): AppMetricsResponse | undefined => query.data;
  const appPts = () => data()?.app ?? [];
  const hostPts = () => data()?.host ?? [];
  const themeKey = () => `${themeState().flavor}:${themeState().accent}`;
  const hasApp = () => appPts().length > 0;
  const hasHost = () => hostPts().length > 0;

  const grid = () => {
    const res = data()?.resolution || 10;
    return res;
  };

  const rps = createMemo(() => alignedMulti(appPts(), [(p) => p.req_count / (p.resolution || grid()), (p) => p.err_count / (p.resolution || grid())]));
  const rpsSeries = (): uPlot.Series[] => [
    { label: "req/s", stroke: "var(--accent)" },
    { label: "errors/s", stroke: "var(--ctp-red)" },
  ];

  const latency = createMemo(() => alignedMulti(appPts(), [(p) => p.lat_p50, (p) => p.lat_p95, (p) => p.lat_p99]));
  const latencySeries = (): uPlot.Series[] => [
    { label: "p50", stroke: "var(--ctp-green)" },
    { label: "p95", stroke: "var(--ctp-yellow)" },
    { label: "p99", stroke: "var(--ctp-red)" },
  ];

  const cpu = createMemo(() => aligned(appPts(), (p) => p.cpu_pct));
  const cpuSeries = (): uPlot.Series[] => [{ label: "app CPU %", stroke: "var(--accent)" }];

  const hostCpu = createMemo(() => alignedMulti(hostPts(), [(p) => p.cpu_pct, (p) => p.load1]));
  const hostCpuSeries = (): uPlot.Series[] => [
    { label: "host CPU %", stroke: "var(--ctp-teal)" },
    { label: "load1", stroke: "var(--ctp-peach)" },
  ];

  const memory = createMemo(() => aligned(appPts(), (p) => p.mem_bytes / (1024 * 1024)));
  const memorySeries = (): uPlot.Series[] => [{ label: "memory MiB", stroke: "var(--ctp-mauve)" }];

  const conns = createMemo(() => aligned(appPts(), (p) => p.active_conns));
  const connsSeries = (): uPlot.Series[] => [{ label: "connections", stroke: "var(--ctp-blue)" }];

  const bytes = createMemo(() => alignedMulti(appPts(), [(p) => p.bytes_in / (p.resolution || grid()) / 1024, (p) => p.bytes_out / (p.resolution || grid()) / 1024]));
  const bytesSeries = (): uPlot.Series[] => [
    { label: "in KiB/s", stroke: "var(--ctp-green)" },
    { label: "out KiB/s", stroke: "var(--ctp-peach)" },
  ];

  const statusCodes = createMemo(() => {
    const codes = new Set<string>();
    for (const p of appPts()) for (const k of Object.keys(p.status ?? {})) codes.add(k);
    const sorted = [...codes].sort();
    return {
      codes: sorted,
      data: alignedMulti(
        appPts(),
        sorted.map((code) => (p: MetricPoint) => p.status?.[code] ?? 0),
      ),
      series: sorted.map((code, i) => ({ label: code, stroke: STATUS_COLORS[i % STATUS_COLORS.length] })) as uPlot.Series[],
    };
  });

  const latest = () => appPts()[appPts().length - 1];
  const hostLatest = () => hostPts()[hostPts().length - 1];

  return (
    <div class="flex flex-col gap-3.5">
      <div class="flex flex-wrap items-center justify-between gap-2">
        <div class="inline-flex rounded-lg p-0.5" style={{ background: "var(--surface0)", border: "1px solid var(--border)" }} role="group" aria-label="Time range">
          <For each={RANGES}>
            {(r) => (
              <button
                type="button"
                class="btn btn-sm"
                aria-pressed={range() === r.id}
                onClick={() => setRange(r.id)}
                style={{
                  background: range() === r.id ? "var(--accent)" : "transparent",
                  color: range() === r.id ? "var(--text-on-accent)" : "var(--text-muted)",
                  border: "1px solid transparent",
                  "box-shadow": "none",
                }}
              >
                {r.label}
              </button>
            )}
          </For>
        </div>
        <Show when={data()}>
          <div class="text-[11.5px] hint mono">
            bucket {data()!.resolution}s · {appPts().length} app pts · {hostPts().length} host pts
          </div>
        </Show>
      </div>

      <Show when={query.isPending}>
        <div class="grid grid-cols-1 xl:grid-cols-2 gap-3.5">
          <For each={[0, 1, 2, 3]}>
            {() => (
              <Card padded>
                <Skeleton style={{ height: "16px", width: "120px", "margin-bottom": "12px" }} />
                <Skeleton style={{ height: "180px" }} />
              </Card>
            )}
          </For>
        </div>
      </Show>

      <Show when={query.isError && !query.data}>
        <ErrorBox message={errorMessage(query.error)} onRetry={() => void query.refetch()} />
      </Show>

      <Show when={query.data}>
        <>
          <div class="grid grid-cols-2 md:grid-cols-4 lg:grid-cols-6 gap-2.5">
            <div class="metric-tile">
              <span class="section-label">Req/s now</span>
              <span class="mono font-semibold text-[16px]">{props.app.requests_per_sec.toFixed(2)}</span>
            </div>
            <div class="metric-tile">
              <span class="section-label">App CPU</span>
              <span class="mono font-semibold text-[16px]">{props.app.cpu_pct.toFixed(1)}%</span>
            </div>
            <div class="metric-tile">
              <span class="section-label">App memory</span>
              <span class="mono font-semibold text-[16px]">{formatBytes(props.app.memory_bytes)}</span>
            </div>
            <div class="metric-tile">
              <span class="section-label">Connections</span>
              <span class="mono font-semibold text-[16px]">{props.app.active_connections}</span>
            </div>
            <div class="metric-tile">
              <span class="section-label">Host CPU</span>
              <span class="mono font-semibold text-[16px]">{hostLatest() ? `${hostLatest()!.cpu_pct.toFixed(1)}%` : "—"}</span>
            </div>
            <div class="metric-tile" title={meta()?.data_dir ? `Filesystem containing KRIEL_DATA_DIR: ${meta()!.data_dir}` : undefined}>
              <span class="section-label">Data disk</span>
              <span class="mono font-semibold text-[16px]">
                {hostLatest() ? formatBytes(hostLatest()!.disk_used_bytes) : "—"}
              </span>
              <Show when={hostLatest()}>
                <span class="hint text-[11px] truncate">of {formatBytes(hostLatest()!.disk_total_bytes)}</span>
              </Show>
            </div>
          </div>

          <Show
            when={hasApp() || hasHost()}
            fallback={
              <Card>
                <EmptyState
                  icon="chart"
                  title="No metrics in this range"
                  description="Kriel records metrics while apps are running and the proxy is handling traffic. Try another range or wait for the next collection tick."
                />
              </Card>
            }
          >
            <div class="grid grid-cols-1 xl:grid-cols-2 gap-3.5">
              <ChartCard title="Requests" subtitle="Requests and errors per second" empty={!hasApp()}>
                <UPlotChart data={rps()} series={rpsSeries()} themeKey={themeKey()} height={210} yFormat={(v) => formatNumber(v, 2)} xFormat={(v) => new Date(v * 1000).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" })} />
              </ChartCard>

              <ChartCard title="Latency" subtitle="Response time percentiles (ms)" empty={!hasApp()}>
                <UPlotChart data={latency()} series={latencySeries()} themeKey={themeKey()} height={210} yFormat={(v) => `${Math.round(v)}`} xFormat={(v) => new Date(v * 1000).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" })} />
              </ChartCard>

              <ChartCard title="App CPU" subtitle="CPU usage percent" empty={!hasApp()}>
                <UPlotChart data={cpu()} series={cpuSeries()} themeKey={themeKey()} height={200} yFormat={(v) => `${Math.round(v)}%`} xFormat={(v) => new Date(v * 1000).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" })} />
              </ChartCard>

              <ChartCard title="Host CPU & load" subtitle="Host CPU percent and 1-minute load average" empty={!hasHost()}>
                <UPlotChart data={hostCpu()} series={hostCpuSeries()} themeKey={themeKey()} height={200} yFormat={(v) => formatNumber(v, 2)} xFormat={(v) => new Date(v * 1000).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" })} />
              </ChartCard>

              <ChartCard title="Memory" subtitle="Resident memory in MiB" empty={!hasApp()}>
                <UPlotChart
                  data={memory()}
                  series={memorySeries()}
                  themeKey={themeKey()}
                  height={200}
                  yFormat={(v) => formatNumber(v, 0)}
                  xFormat={(v) => new Date(v * 1000).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" })}
                />
              </ChartCard>

              <ChartCard title="Active connections" subtitle="Concurrent connections through the proxy" empty={!hasApp()}>
                <UPlotChart data={conns()} series={connsSeries()} themeKey={themeKey()} height={200} yFormat={(v) => `${Math.round(v)}`} xFormat={(v) => new Date(v * 1000).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" })} />
              </ChartCard>

              <ChartCard title="Bytes transferred" subtitle="Throughput in KiB per second" empty={!hasApp()}>
                <UPlotChart data={bytes()} series={bytesSeries()} themeKey={themeKey()} height={200} yFormat={(v) => formatNumber(v, 1)} xFormat={(v) => new Date(v * 1000).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" })} />
              </ChartCard>

              <ChartCard title="Status codes" subtitle="Responses per bucket by HTTP status code" empty={!hasApp() || statusCodes().codes.length === 0} emptyText="No HTTP responses recorded yet">
                <UPlotChart
                  data={statusCodes().data}
                  series={statusCodes().series}
                  themeKey={themeKey()}
                  height={200}
                  yFormat={(v) => `${Math.round(v)}`}
                  xFormat={(v) => new Date(v * 1000).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" })}
                />
              </ChartCard>
            </div>

            <Show when={latest()}>
              <div class="hint text-[11.5px] flex flex-wrap gap-x-4 gap-y-1">
                <span>Latest bucket: starts {latest()!.starts}, sleep/wake {latest()!.sleep_events}/{latest()!.wake_events}</span>
                <span>threads {latest()!.threads}</span>
                <Show when={latest()!.cold_start_ms != null}>
                  <span>cold start {latest()!.cold_start_ms} ms</span>
                </Show>
              </div>
            </Show>
          </Show>
        </>
      </Show>
    </div>
  );
}
