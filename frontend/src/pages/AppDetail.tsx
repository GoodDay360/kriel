import { createMemo, For, Match, Show, Switch } from "solid-js";
import { createMutation, createQuery, useQueryClient } from "@tanstack/solid-query";
import { ApiError, errorMessage } from "../lib/api";
import { getApp, restartApp, startApp, stopApp } from "../lib/endpoints";
import type { AppDetail, AppState } from "../lib/types";
import { Link } from "../components/Link";
import { Icon } from "../components/icons";
import { Button, Card, CopyButton, EmptyState, ErrorBox, Skeleton, StateChip } from "../components/ui";
import { confirmDialog } from "../lib/confirm";
import { toast, toastError } from "../lib/toast";
import { location, navigateToApp } from "../lib/location";
import { can } from "../lib/session";
import { APP_TABS, type AppTab } from "../lib/router";
import { OverviewTab } from "./app-tabs/OverviewTab";
import { MetricsTab } from "./app-tabs/MetricsTab";
import { LogsTab } from "./app-tabs/LogsTab";
import { DeploysTab } from "./app-tabs/DeploysTab";
import { SettingsTab } from "./app-tabs/SettingsTab";
import { EventsTab } from "./app-tabs/EventsTab";

const TAB_DEFS: { id: AppTab; label: string; icon: any }[] = [
  { id: "overview", label: "Overview", icon: "activity" },
  { id: "metrics", label: "Metrics", icon: "chart" },
  { id: "logs", label: "Logs", icon: "terminal" },
  { id: "deploys", label: "Deploys", icon: "rocket" },
  { id: "settings", label: "Settings", icon: "settings" },
  { id: "events", label: "Events", icon: "history" },
];

export function AppDetailPage(props: { id: string }): any {
  const qc = useQueryClient();
  const appQuery = createQuery(() => ({
    queryKey: ["app", props.id],
    queryFn: () => getApp(props.id),
    refetchInterval: 8000,
    retry: (count, err) => !(err instanceof ApiError && err.status === 404) && count < 1,
  }));

  const app = () => appQuery.data;
  const activeTab = createMemo<AppTab>(() => {
    const r = location().route;
    return r.name === "app" ? r.tab : "overview";
  });

  const tab = () => activeTab();
  const visibleTabs = () =>
    TAB_DEFS.filter((t) => {
      if (t.id === "deploys") return can("can_manage_services");
      if (t.id === "settings") return can("can_manage_services") || can("can_delete_services");
      return true;
    });

  // Keep the memo in sync with location changes.
  // (Router location is the single source of truth; navigateToApp updates it.)
  const tabRefs: Partial<Record<AppTab, HTMLButtonElement>> = {};

  const goTab = (next: AppTab, focus = false) => {
    navigateToApp(props.id, next, { replace: false });
    if (focus) requestAnimationFrame(() => tabRefs[next]?.focus());
  };

  const onTabKey = (e: KeyboardEvent, current: AppTab) => {
    const idx = APP_TABS.indexOf(current);
    let next: AppTab | null = null;
    if (e.key === "ArrowRight") next = APP_TABS[(idx + 1) % APP_TABS.length];
    else if (e.key === "ArrowLeft") next = APP_TABS[(idx - 1 + APP_TABS.length) % APP_TABS.length];
    else if (e.key === "Home") next = APP_TABS[0];
    else if (e.key === "End") next = APP_TABS[APP_TABS.length - 1];
    if (next) {
      e.preventDefault();
      goTab(next, true);
    }
  };

  const patchState = (state: AppState) => {
    qc.setQueryData<AppDetail>(["app", props.id], (old) => {
      if (!old) return old;
      return { ...old, runtime: { ...old.runtime, state } };
    });
  };

  const startMut = createMutation(() => ({
    mutationFn: () => startApp(props.id),
    onMutate: () => {
      patchState("starting");
    },
    onSuccess: (detail) => {
      qc.setQueryData(["app", props.id], detail);
      qc.setQueryData<AppDetail[]>(["apps"], (old) => old?.map((a) => (a.id === detail.id ? detail : a)));
      toast.success(`${detail.name} started`);
    },
    onError: (err) => {
      toastError(err, "Could not start app");
      void qc.invalidateQueries({ queryKey: ["app", props.id] });
    },
  }));

  const stopMut = createMutation(() => ({
    mutationFn: () => stopApp(props.id),
    onMutate: () => {
      const prev = app()?.runtime;
      patchState("stopped");
      return { prev };
    },
    onSuccess: (detail) => {
      qc.setQueryData(["app", props.id], detail);
      toast.success(`${detail.name} stopped`);
    },
    onError: (err, _v, ctx) => {
      const prev = ctx?.prev;
      if (prev) qc.setQueryData<AppDetail>(["app", props.id], (old) => (old ? { ...old, runtime: prev } : old));
      toastError(err, "Could not stop app");
      void qc.invalidateQueries({ queryKey: ["app", props.id] });
    },
  }));

  const restartMut = createMutation(() => ({
    mutationFn: () => restartApp(props.id),
    onMutate: () => patchState("starting"),
    onSuccess: (detail) => {
      qc.setQueryData(["app", props.id], detail);
      toast.success(`${detail.name} restarted`);
    },
    onError: (err) => {
      toastError(err, "Could not restart app");
      void qc.invalidateQueries({ queryKey: ["app", props.id] });
    },
  }));

  const busy = () => startMut.isPending || stopMut.isPending || restartMut.isPending;

  const confirmStop = async () => {
    if (!app()) return;
    const ok = await confirmDialog({
      title: `Stop ${app()!.name}?`,
      description: `Traffic to port ${app()!.public_port} will fail until the app is started again.`,
      confirmLabel: "Stop app",
      danger: true,
    });
    if (ok) stopMut.mutate();
  };

  const isStopped = () => app()?.desired_state === "stopped";
  const publicUrl = () => {
    if (!app() || (app()!.proxy_mode !== "http" && app()!.proxy_mode !== "ws")) return null;
    const host = typeof window !== "undefined" ? window.location.hostname : "localhost";
    return `http://${host}:${app()!.public_port}`;
  };

  return (
    <div class="page">
      <Show when={appQuery.isPending}>
        <div class="flex flex-col gap-4">
          <Skeleton style={{ height: "28px", width: "200px" }} />
          <div class="flex gap-3 items-center">
            <Skeleton style={{ height: "32px", width: "180px" }} />
            <Skeleton style={{ height: "24px", width: "90px", "border-radius": "999px" }} />
          </div>
          <Skeleton style={{ height: "42px", width: "100%" }} />
          <div class="grid grid-cols-1 lg:grid-cols-2 gap-3">
            <Skeleton style={{ height: "220px" }} />
            <Skeleton style={{ height: "220px" }} />
          </div>
        </div>
      </Show>

      <Show when={appQuery.isError && appQuery.error instanceof ApiError && (appQuery.error as ApiError).status === 404}>
        <Card>
          <EmptyState
            icon="search"
            title="App not found"
            description={`No app exists with id "${props.id}". It may have been deleted.`}
            action={
              <Link href="/" class="btn btn-primary">
                Back to overview
              </Link>
            }
          />
        </Card>
      </Show>

      <Show when={appQuery.isError && !(appQuery.error instanceof ApiError && (appQuery.error as ApiError).status === 404)}>
        <ErrorBox message={errorMessage(appQuery.error)} onRetry={() => void appQuery.refetch()} />
      </Show>

      <Show when={app()}>
        {(detail) => (
          <>
            <div class="mb-4">
              <Link href="/" class="inline-flex items-center gap-1.5 text-[12.5px] mb-2" style={{ color: "var(--text-muted)" }}>
                <Icon name="arrow-left" size={13} />
                All apps
              </Link>
              <div class="flex flex-wrap items-start justify-between gap-3">
                <div class="min-w-0">
                  <div class="flex flex-wrap items-center gap-2.5">
                    <h1 class="page-title break-words">{detail().name}</h1>
                    <StateChip state={detail().runtime.state} />
                    <Show when={detail().desired_state === "stopped" && detail().runtime.state !== "stopped"}>
                      <span class="hint text-[12px]">stopping…</span>
                    </Show>
                  </div>
                  <div class="flex flex-wrap items-center gap-x-3 gap-y-1 mt-1.5 text-[12.5px]">
                    <span class="mono inline-flex items-center gap-1.5" style={{ color: "var(--text-muted)" }}>
                      {detail().proxy_mode.toUpperCase()} :{detail().public_port}
                      <span style={{ color: "var(--text-faint)" }}>→</span>:{detail().internal_port}
                      <CopyButton value={`:${detail().public_port}`} size="sm" />
                    </span>
                    <Show when={publicUrl()}>
                      {(url) => (
                        <a href={url()} target="_blank" rel="noopener noreferrer" class="inline-flex items-center gap-1 text-[12px]">
                          Open app <Icon name="external" size={12} />
                        </a>
                      )}
                    </Show>
                    <Show when={!detail().public_port_in_range}>
                      <span class="badge badge-yellow">
                        <Icon name="alert" size={11} /> port outside range
                      </span>
                    </Show>
                  </div>
                </div>

                <div class="flex flex-wrap items-center gap-2">
                  <Show when={can("can_manage_services")}>
                    <Show
                      when={!isStopped()}
                      fallback={
                        <Button variant="primary" icon="play" loading={startMut.isPending} disabled={busy()} onClick={() => startMut.mutate()}>
                          Start
                        </Button>
                      }
                    >
                      <Button icon="stop" loading={stopMut.isPending} disabled={busy()} onClick={() => void confirmStop()}>
                        Stop
                      </Button>
                      <Button variant="soft" icon="restart" loading={restartMut.isPending} disabled={busy()} onClick={() => restartMut.mutate()}>
                        Restart
                      </Button>
                    </Show>
                  </Show>
                </div>
              </div>
            </div>

            <div class="tabs-list mb-4" role="tablist" aria-label="App sections">
              <For each={visibleTabs()}>
                {(t) => (
                  <button
                    ref={(el) => {
                      tabRefs[t.id] = el;
                    }}
                    type="button"
                    role="tab"
                    id={`tab-${t.id}`}
                    aria-selected={tab() === t.id}
                    aria-controls={`tabpanel-${t.id}`}
                    tabindex={tab() === t.id ? 0 : -1}
                    class="tab"
                    data-selected={tab() === t.id ? "" : undefined}
                    onClick={() => goTab(t.id)}
                    onKeyDown={(e) => onTabKey(e, t.id)}
                  >
                    <Icon name={t.icon} size={14} />
                    {t.label}
                  </button>
                )}
              </For>
            </div>

            <div role="tabpanel" id={`tabpanel-${tab()}`} aria-labelledby={`tab-${tab()}`} tabindex="0" class="focus-visible:outline-offset-4">
              <Switch>
                <Match when={tab() === "overview"}>
                  <OverviewTab app={detail()} onGoTab={goTab} />
                </Match>
                <Match when={tab() === "metrics"}>
                  <MetricsTab app={detail()} />
                </Match>
                <Match when={tab() === "logs"}>
                  <LogsTab app={detail()} />
                </Match>
                <Match when={tab() === "deploys"}>
                  <DeploysTab app={detail()} />
                </Match>
                <Match when={tab() === "settings"}>
                  <SettingsTab app={detail()} qc={qc} />
                </Match>
                <Match when={tab() === "events"}>
                  <EventsTab app={detail()} />
                </Match>
              </Switch>
            </div>
          </>
        )}
      </Show>
    </div>
  );
}
