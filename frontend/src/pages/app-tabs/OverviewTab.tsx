import { For, Show } from "solid-js";
import { createQuery } from "@tanstack/solid-query";
import { getDeploys, getEvents } from "../../lib/endpoints";
import type { AppDetail } from "../../lib/types";
import type { AppTab } from "../../lib/router";
import { Card, CardHeader, CopyButton, ErrorBox, Skeleton, StateChip, Badge } from "../../components/ui";
import { Icon } from "../../components/icons";
import { formatBytes, formatDateTime, formatDuration, formatMs, formatTime, timeAgo } from "../../lib/format";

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

export function OverviewTab(props: { app: AppDetail; onGoTab: (tab: AppTab) => void }): any {
  const eventsQuery = createQuery(() => ({
    queryKey: ["events", props.app.id],
    queryFn: () => getEvents(props.app.id, 8),
    refetchInterval: 10000,
  }));
  const deploysQuery = createQuery(() => ({
    queryKey: ["deploys", props.app.id],
    queryFn: () => getDeploys(props.app.id, 5),
    refetchInterval: 10000,
  }));

  const rt = () => props.app.runtime;
  const latestDeploy = () => deploysQuery.data?.[0];

  const Row = (p: { label: string; children: any }) => (
    <>
      <dt>{p.label}</dt>
      <dd>{p.children}</dd>
    </>
  );

  return (
    <div class="grid grid-cols-1 lg:grid-cols-3 gap-3.5">
      <div class="flex flex-col gap-3.5 lg:col-span-2">
        <Show when={props.app.port_warning}>
          {(warn) => (
            <div class="callout callout-warn">
              <Icon name="alert" size={17} class="mt-0.5 shrink-0" />
              <div class="flex-1 min-w-0">
                <div class="font-semibold mb-1">
                  Public port <span class="mono">:{props.app.public_port}</span> is outside the configured range
                </div>
                <div class="mb-1.5 leading-snug">
                  Traffic still works through Kriel, but the automatic firewall rules do not cover this port. Open it manually with:
                </div>
                <div class="flex items-start gap-1.5">
                  <code class="mono text-[12px] flex-1 break-all rounded px-2 py-1.5" style={{ background: "var(--bg-crust)" }}>
                    {warn()}
                  </code>
                  <CopyButton value={warn()} size="sm" />
                </div>
              </div>
            </div>
          )}
        </Show>

        <Show when={rt().proxy_error}>
          {(err) => (
            <div class="callout callout-danger" role="alert">
              <Icon name="alert" size={16} class="mt-0.5 shrink-0" />
              <div>
                <div class="font-semibold">Proxy error</div>
                <div class="mono text-[12px] mt-0.5 break-all">{err()}</div>
              </div>
            </div>
          )}
        </Show>

        <Show when={props.app.feature_notes.length > 0}>
          <div class="flex flex-col gap-2">
            <For each={props.app.feature_notes}>
              {(note) => (
                <div class="callout callout-info">
                  <Icon name="info" size={15} class="mt-0.5 shrink-0" />
                  <div>
                    <span class="font-semibold capitalize">{note.feature.replace(/_/g, " ")}:</span> {note.message}
                  </div>
                </div>
              )}
            </For>
          </div>
        </Show>

        <Card>
          <CardHeader>
            <div class="card-title">
              <Icon name="activity" size={15} />
              Runtime
            </div>
            <StateChip state={rt().state} />
          </CardHeader>
          <div class="p-4">
            <dl class="kv">
              <Row label="State">
                <span class="inline-flex items-center gap-2">
                  <StateChip state={rt().state} />
                  <Show when={rt().reason}>
                    <span class="hint">{rt().reason}</span>
                  </Show>
                </span>
              </Row>
              <Row label="State since">{formatDateTime(rt().since)} · {timeAgo(rt().since)}</Row>
              <Row label="Uptime">
                <span class="mono">{rt().uptime_secs != null ? formatDuration(rt().uptime_secs) : "—"}</span>
                <Show when={rt().started_at}> · started {formatTime(rt().started_at)}</Show>
              </Row>
              <Row label="Current release">
                <Show when={rt().current_release_id} fallback={<span class="hint">No release deployed yet</span>}>
                  <span class="mono text-[12.5px]">
                    v{rt().current_release_version ?? "?"} · {rt().current_release_id}
                  </span>
                </Show>
              </Row>
              <Show when={props.app.website}>
                {(site) => (
                  <Row label="Website">
                    <a
                      class="inline-flex items-center gap-1 mono text-[12px] break-all"
                      href={site()}
                      target="_blank"
                      rel="noopener noreferrer"
                    >
                      {site()}
                      <Icon name="external" size={11} />
                    </a>
                  </Row>
                )}
              </Show>
              <Row label="Cold start">
                <span class="mono">{rt().cold_start_ms != null ? formatMs(rt().cold_start_ms) : "—"}</span>
              </Row>
              <Row label="PID">
                <span class="mono">{rt().pid ?? "—"}</span>
                <Show when={rt().restart_count > 0}> · restarted {rt().restart_count}×</Show>
              </Row>
              <Row label="Health check">
                <Show when={props.app.health_type !== "none"} fallback={<span>none</span>}>
                  <span class="mono">
                    {props.app.health_type}
                    {props.app.health_type === "http" && props.app.health_path ? ` ${props.app.health_path}` : ""}
                  </span>{" "}
                  <span class="hint">
                    every {props.app.health_interval_secs}s · timeout {props.app.health_timeout_secs}s · threshold {props.app.health_failure_threshold}
                  </span>
                </Show>
              </Row>
              <Row label="Restart policy">
                <span class="mono">{props.app.restart_policy}</span>
              </Row>
              <Row label="Public port">
                <span class="mono">:{props.app.public_port}</span>
                <Show when={!props.app.public_port_in_range}> <Badge tone="yellow">outside range</Badge></Show>
              </Row>
              <Row label="Internal port">
                <span class="mono">:{props.app.internal_port}</span>
                <Show when={props.app.idle_sleep}>
                  {" "}
                  <span class="hint">· auto-sleep after {props.app.idle_timeout_secs}s idle</span>
                </Show>
              </Row>
              <Row label="Data dir">
                <span class="inline-flex items-center gap-1 min-w-0 max-w-full">
                  <code class="mono text-[12px] truncate min-w-0">{props.app.data_dir}</code>
                  <CopyButton value={props.app.data_dir} size="sm" />
                </span>
                <Show when={props.app.env_file_present}>
                  <div class="hint mt-0.5">
                    <code>.env</code> in data dir is loaded on start
                  </div>
                </Show>
              </Row>
              <Show when={props.app.command}>
                <Row label="Command">
                  <code class="mono text-[12px]">{props.app.command}</code>
                </Row>
              </Show>
              <Show when={props.app.working_dir}>
                <Row label="Working dir">
                  <code class="mono text-[12px]">{props.app.working_dir}</code>
                </Row>
              </Show>
              <Row label="Args template">
                <code class="mono text-[12px]">{props.app.args_template}</code>
              </Row>
              <Row label="Port env var">
                <code class="mono text-[12px]">{props.app.env_port_var}</code>
              </Row>
              <Row label="Run as user">{props.app.run_as_user ?? <span class="hint">default (current user)</span>}</Row>
              <Row label="Limits">
                <Show
                  when={props.app.limits.memory_mb != null || props.app.limits.cpu_quota_pct != null}
                  fallback={<span class="hint">no limits set</span>}
                >
                  <span class="mono text-[12.5px]">
                    {props.app.limits.memory_mb != null ? `${props.app.limits.memory_mb} MiB` : "no memory limit"} ·{" "}
                    {props.app.limits.cpu_quota_pct != null ? `${props.app.limits.cpu_quota_pct}% CPU` : "no CPU limit"}
                  </span>
                </Show>
              </Row>
              <Row label="Created">{formatDateTime(props.app.created_at)}</Row>
            </dl>
          </div>
        </Card>
      </div>

      <div class="flex flex-col gap-3.5">
        <Card>
          <CardHeader>
            <div class="card-title">
              <Icon name="rocket" size={15} />
              Latest deploy
            </div>
            <button type="button" class="btn-link text-[12px]" onClick={() => props.onGoTab("deploys")}>
              Deploys
            </button>
          </CardHeader>
          <div class="p-4">
            <Show when={deploysQuery.isPending}>
              <Skeleton style={{ height: "44px" }} />
            </Show>
            <Show when={deploysQuery.isError}>
              <ErrorBox message="Could not load deploys" onRetry={() => void deploysQuery.refetch()} />
            </Show>
            <Show when={deploysQuery.data && !latestDeploy()}>
              <div class="hint">No deploys yet. Deploy a release to start the app.</div>
            </Show>
            <Show when={latestDeploy()}>
              {(d) => (
                <div class="flex flex-col gap-1.5">
                  <div class="flex items-center justify-between gap-2">
                    <DeployStatusBadge status={d().status} />
                    <span class="text-[12px] hint">{timeAgo(d().created_at)}</span>
                  </div>
                  <div class="text-[13px]">
                    {d().action === "rollback" ? "Rollback" : "Deploy"}
                    <Show when={d().release_version != null}> to v{d().release_version}</Show>
                    <Show when={d().note}> ({d().note})</Show>
                  </div>
                  <Show when={d().error}>
                    <div class="text-[12px]" style={{ color: "var(--ctp-red)" }}>
                      {d().error}
                    </div>
                  </Show>
                </div>
              )}
            </Show>
          </div>
        </Card>

        <Card>
          <CardHeader>
            <div class="card-title">
              <Icon name="history" size={15} />
              Recent state events
            </div>
            <button type="button" class="btn-link text-[12px]" onClick={() => props.onGoTab("events")}>
              All events
            </button>
          </CardHeader>
          <div class="p-2">
            <Show when={eventsQuery.isPending}>
              <div class="p-2 flex flex-col gap-2">
                <Skeleton style={{ height: "26px" }} />
                <Skeleton style={{ height: "26px" }} />
                <Skeleton style={{ height: "26px" }} />
              </div>
            </Show>
            <Show when={eventsQuery.isError}>
              <div class="p-2">
                <ErrorBox message="Could not load events" onRetry={() => void eventsQuery.refetch()} />
              </div>
            </Show>
            <Show when={eventsQuery.data && eventsQuery.data.length === 0}>
              <div class="hint p-3">No state changes recorded yet.</div>
            </Show>
            <ul class="divide-y" style={{ "border-color": "var(--border)" }}>
              <For each={eventsQuery.data ?? []}>
                {(ev) => (
                  <li class="flex items-center gap-2 px-2.5 py-2 text-[12.5px]">
                    <span class="w-[74px] shrink-0 mono text-[11.5px]" style={{ color: "var(--text-faint)" }}>
                      {formatTime(ev.at)}
                    </span>
                    <Show when={ev.previous}>
                      <span class="hint">{ev.previous} →</span>
                    </Show>
                    <StateChip state={ev.state} />
                    <Show when={ev.reason}>
                      <span class="hint truncate flex-1 min-w-0" title={ev.reason ?? undefined}>
                        {ev.reason}
                      </span>
                    </Show>
                  </li>
                )}
              </For>
            </ul>
          </div>
        </Card>

        <Card>
          <CardHeader>
            <div class="card-title">
              <Icon name="cpu" size={15} />
              Right now
            </div>
          </CardHeader>
          <div class="p-4 grid grid-cols-2 gap-3">
            <div>
              <div class="section-label">Memory</div>
              <div class="mono font-semibold">{formatBytes(props.app.memory_bytes)}</div>
            </div>
            <div>
              <div class="section-label">CPU</div>
              <div class="mono font-semibold">{props.app.cpu_pct.toFixed(1)}%</div>
            </div>
            <div>
              <div class="section-label">Requests/s</div>
              <div class="mono font-semibold">{props.app.requests_per_sec.toFixed(2)}</div>
            </div>
            <div>
              <div class="section-label">Connections</div>
              <div class="mono font-semibold">{props.app.active_connections}</div>
            </div>
          </div>
        </Card>
      </div>
    </div>
  );
}
