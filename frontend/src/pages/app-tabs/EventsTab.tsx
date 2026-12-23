import { createQuery } from "@tanstack/solid-query";
import { Show, For, createMemo } from "solid-js";
import { getAudit, getEvents } from "../../lib/endpoints";
import type { AppDetail } from "../../lib/types";
import { errorMessage } from "../../lib/api";
import { Badge, Card, CardHeader, EmptyState, ErrorBox, Skeleton, StateChip } from "../../components/ui";
import { Icon } from "../../components/icons";
import { formatDateTime, timeAgo } from "../../lib/format";

export function EventsTab(props: { app: AppDetail }): any {
  const eventsQuery = createQuery(() => ({
    queryKey: ["events", props.app.id],
    queryFn: () => getEvents(props.app.id, 100),
    refetchInterval: 10000,
  }));
  const auditQuery = createQuery(() => ({
    queryKey: ["audit"],
    queryFn: () => getAudit(200),
    refetchInterval: 15000,
  }));

  const events = () => eventsQuery.data ?? [];
  const audit = createMemo(() => {
    const id = props.app.id;
    return (auditQuery.data ?? []).filter((e) => e.target === id);
  });

  return (
    <div class="flex flex-col gap-3.5">
      <Card>
        <CardHeader>
          <div class="card-title">
            <Icon name="history" size={15} />
            State history
            <Show when={eventsQuery.data}>
              <Badge>{events().length}</Badge>
            </Show>
          </div>
          <span class="hint text-[11.5px]">Newest first</span>
        </CardHeader>
        <div class="p-3">
          <Show when={eventsQuery.isPending}>
            <div class="flex flex-col gap-2 p-1">
              <Skeleton style={{ height: "32px" }} />
              <Skeleton style={{ height: "32px" }} />
              <Skeleton style={{ height: "32px" }} />
            </div>
          </Show>
          <Show when={eventsQuery.isError}>
            <ErrorBox message={errorMessage(eventsQuery.error)} onRetry={() => void eventsQuery.refetch()} />
          </Show>
          <Show when={eventsQuery.data && events().length === 0}>
            <EmptyState icon="history" title="No state changes yet" description="Start, stop, crash, wake and deploy transitions will be recorded here." />
          </Show>
          <Show when={events().length > 0}>
            <div class="table-wrap">
              <table class="table">
                <thead>
                  <tr>
                    <th>When</th>
                    <th>Transition</th>
                    <th>State</th>
                    <th>Reason</th>
                  </tr>
                </thead>
                <tbody>
                  <For each={events()}>
                    {(ev) => (
                      <tr>
                        <td class="whitespace-nowrap text-[12.5px]">
                          {formatDateTime(ev.at)}
                          <div class="hint">{timeAgo(ev.at)}</div>
                        </td>
                        <td class="whitespace-nowrap">
                          <Show when={ev.previous} fallback={<span class="hint">—</span>}>
                            <span class="mono text-[12px]">{ev.previous}</span>
                            <span class="mx-1.5" style={{ color: "var(--text-faint)" }}>
                              →
                            </span>
                          </Show>
                          <StateChip state={ev.state} />
                        </td>
                        <td>
                          <span class="mono text-[12px]">{ev.state}</span>
                        </td>
                        <td class="text-[12.5px]">
                          {ev.reason ?? <span class="hint">—</span>}
                          <div class="mono text-[11px] hint mt-0.5">{ev.id}</div>
                        </td>
                      </tr>
                    )}
                  </For>
                </tbody>
              </table>
            </div>
          </Show>
        </div>
      </Card>

      <Card>
        <CardHeader>
          <div class="card-title">
            <Icon name="shield" size={15} />
            Audit entries for this app
            <Show when={auditQuery.data}>
              <Badge>{audit().length}</Badge>
            </Show>
          </div>
          <span class="hint text-[11.5px]">From /api/audit, filtered by target</span>
        </CardHeader>
        <div class="p-3">
          <Show when={auditQuery.isPending}>
            <div class="flex flex-col gap-2 p-1">
              <Skeleton style={{ height: "32px" }} />
              <Skeleton style={{ height: "32px" }} />
            </div>
          </Show>
          <Show when={auditQuery.isError}>
            <ErrorBox message={errorMessage(auditQuery.error)} onRetry={() => void auditQuery.refetch()} />
          </Show>
          <Show when={auditQuery.data && audit().length === 0}>
            <EmptyState icon="shield" title="No audit entries for this app" description="Actions like deploying, changing settings or starting this app will show up here." />
          </Show>
          <Show when={audit().length > 0}>
            <div class="table-wrap">
              <table class="table">
                <thead>
                  <tr>
                    <th>When</th>
                    <th>Actor</th>
                    <th>Action</th>
                    <th>Target</th>
                    <th>Detail</th>
                  </tr>
                </thead>
                <tbody>
                  <For each={audit()}>
                    {(entry) => (
                      <tr>
                        <td class="whitespace-nowrap text-[12.5px]">
                          {formatDateTime(entry.at)}
                          <div class="hint">{timeAgo(entry.at)}</div>
                        </td>
                        <td class="mono text-[12px]">{entry.actor}</td>
                        <td>
                          <Badge>{entry.action}</Badge>
                        </td>
                        <td class="mono text-[11.5px] break-all">{entry.target}</td>
                        <td class="text-[12.5px] break-words">{entry.detail}</td>
                      </tr>
                    )}
                  </For>
                </tbody>
              </table>
            </div>
          </Show>
        </div>
      </Card>
    </div>
  );
}
