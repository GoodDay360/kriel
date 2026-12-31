import { createMemo, createSignal, For, Show, Switch, Match } from "solid-js";
import { createMutation, createQuery, useQueryClient } from "@tanstack/solid-query";
import { ApiError, errorMessage } from "../lib/api";
import { deleteGame, getGame, killGame, restartGame, startGame, stopGame } from "../lib/endpoints";
import type { GameServerDetail } from "../lib/types";
import { Link } from "../components/Link";
import { Icon } from "../components/icons";
import { Badge, Button, Card, CopyButton, EmptyState, ErrorBox, Skeleton, StateChip } from "../components/ui";
import { confirmDialog } from "../lib/confirm";
import { toast, toastError } from "../lib/toast";
import { location, navigate } from "../lib/location";
import { can } from "../lib/session";
import { GameConsoleTab } from "./game-tabs/ConsoleTab";
import { GameFilesTab } from "./game-tabs/FilesTab";
import { GameModsTab } from "./game-tabs/ModsTab";
import { GameBackupsTab } from "./game-tabs/BackupsTab";
import { GameSettingsTab } from "./game-tabs/GameSettingsTab";

type GameTab = "console" | "files" | "mods" | "backups" | "settings";
const GAME_TABS: { id: GameTab; label: string; icon: any }[] = [
  { id: "console", label: "Console", icon: "terminal" },
  { id: "files", label: "Files", icon: "folder" },
  { id: "mods", label: "Mods", icon: "layers" },
  { id: "backups", label: "Backups", icon: "download" },
  { id: "settings", label: "Settings", icon: "settings" },
];

export function GameDetailPage(props: { id: string }): any {
  const qc = useQueryClient();
  const gameQuery = createQuery(() => ({
    queryKey: ["game", props.id],
    queryFn: () => getGame(props.id),
    refetchInterval: (q) => {
      if (q.state.status === "error") return false;
      const d = q.state.data as GameServerDetail | undefined;
      if (!d) return false;
      if (d.install_state === "installing") return 1000;
      if (d.install_state === "failed") return false;
      if (d.horizon_update?.state === "running") return 1500;
      return 4000;
    },
    retry: (count, err) => !(err instanceof ApiError && err.status === 404) && count < 1,
  }));

  const game = () => gameQuery.data;
  const isEasyHorizon = () => game()?.loader === "easy-horizon";
  const loaderLabel = () => {
    const g = game();
    if (!g) return "";
    if (g.loader === "easy-horizon") return "Easy Horizon";
    return `Fabric${g.loader_version ? ` ${g.loader_version}` : ""}`;
  };
  const [manualRefreshing, setManualRefreshing] = createSignal(false);
  const activeTab = createMemo<GameTab>(() => {
    const r = location().route;
    return r.name === "game" ? r.tab : "console";
  });
  const visibleTabs = () =>
    GAME_TABS.filter((t) => {
      if (t.id === "files" || t.id === "mods" || t.id === "backups") return can("can_manage_game_files");
      if (t.id === "settings") return can("can_manage_services") || can("can_delete_services");
      return true;
    });
  const goTab = (tab: GameTab) => {
    navigate(tab === "console" ? `/games/${encodeURIComponent(props.id)}` : `/games/${encodeURIComponent(props.id)}?tab=${tab}`);
  };

  const setDetail = (detail: GameServerDetail) => {
    qc.setQueryData(["game", props.id], detail);
    void qc.invalidateQueries({ queryKey: ["games"] });
  };

  const startMut = createMutation(() => ({
    mutationFn: () => startGame(props.id),
    onMutate: () => {
      qc.setQueryData<GameServerDetail>(["game", props.id], (old) => (old ? { ...old, runtime: { ...old.runtime, state: "starting" }, desired_state: "running" } : old));
    },
    onSuccess: (detail) => {
      setDetail(detail);
      toast.success(`${detail.name} started`);
    },
    onError: (err) => {
      toastError(err, "Could not start server");
      void gameQuery.refetch();
    },
  }));

  const stopMut = createMutation(() => ({
    mutationFn: () => stopGame(props.id),
    onMutate: () => {
      qc.setQueryData<GameServerDetail>(["game", props.id], (old) => (old ? { ...old, runtime: { ...old.runtime, state: "stopped" }, desired_state: "stopped" } : old));
    },
    onSuccess: (detail) => {
      setDetail(detail);
      toast.success(`${detail.name} stopped`);
    },
    onError: (err) => {
      toastError(err, "Could not stop server");
      void gameQuery.refetch();
    },
  }));

  const restartMut = createMutation(() => ({
    mutationFn: () => restartGame(props.id),
    onMutate: () => {
      qc.setQueryData<GameServerDetail>(["game", props.id], (old) => (old ? { ...old, runtime: { ...old.runtime, state: "starting" } } : old));
    },
    onSuccess: (detail) => {
      setDetail(detail);
      toast.success(`${detail.name} restarted`);
    },
    onError: (err) => {
      toastError(err, "Could not restart server");
      void gameQuery.refetch();
    },
  }));

  const killMut = createMutation(() => ({
    mutationFn: () => killGame(props.id),
    onMutate: () => {
      qc.setQueryData<GameServerDetail>(["game", props.id], (old) =>
        old ? { ...old, runtime: { ...old.runtime, state: "stopped", pid: null, reason: "killed by user" }, desired_state: "stopped" } : old,
      );
    },
    onSuccess: (detail) => {
      setDetail(detail);
      toast.success(`${detail.name} killed`);
    },
    onError: (err) => {
      toastError(err, "Could not kill server");
      void gameQuery.refetch();
    },
  }));

  const deleteMut = createMutation(() => ({
    mutationFn: () => deleteGame(props.id),
    onSuccess: () => {
      toast.success(`${game()?.name ?? "Game server"} deleted`);
      void qc.invalidateQueries({ queryKey: ["games"] });
      navigate("/");
    },
    onError: (err) => toastError(err, "Could not delete server"),
  }));

  const confirmDeleteFailed = async () => {
    if (!game()) return;
    const installing = game()!.install_state === "installing";
    const ok = await confirmDialog({
      title: installing ? `Cancel install and delete ${game()!.name}?` : `Delete ${game()!.name}?`,
      description: installing
        ? "This stops the install and removes the partial server folder and port."
        : "This removes the partial server folder and frees its port.",
      confirmLabel: installing ? "Cancel and delete" : "Delete server",
      danger: true,
    });
    if (ok) deleteMut.mutate();
  };

  const reload = () => void gameQuery.refetch();
  const manualRefresh = async () => {
    if (manualRefreshing()) return;
    setManualRefreshing(true);
    try {
      await gameQuery.refetch();
    } finally {
      setManualRefreshing(false);
    }
  };
  const busy = () => startMut.isPending || stopMut.isPending || restartMut.isPending || killMut.isPending;
  const installed = () => game()?.install_state === "ready";
  const stopped = () => game()?.desired_state === "stopped";
  const runtimeActive = () => {
    const rt = game()?.runtime;
    if (!rt) return false;
    if (rt.pid) return true;
    return !["stopped", "crashed", "asleep"].includes(rt.state);
  };
  const address = () => {
    if (!game()) return "";
    const host = typeof window !== "undefined" ? window.location.hostname : "localhost";
    return `${host}:${game()!.public_port}`;
  };
  const confirmStop = async () => {
    if (!game()) return;
    const ok = await confirmDialog({
      title: `Stop ${game()!.name}?`,
      description: `Players on port ${game()!.public_port} will be disconnected until the server starts again.`,
      confirmLabel: "Stop server",
      danger: true,
    });
    if (ok) stopMut.mutate();
  };
  const confirmKill = async () => {
    if (!game()) return;
    const ok = await confirmDialog({
      title: `Kill ${game()!.name}?`,
      description: "Force-kills the server process (SIGKILL). Unsaved world changes may be lost; use Stop when possible.",
      confirmLabel: "Kill server",
      danger: true,
    });
    if (ok) killMut.mutate();
  };

  return (
    <div class="page">
      <Show when={gameQuery.isPending}>
        <div class="flex flex-col gap-4">
          <Skeleton style={{ height: "28px", width: "220px" }} />
          <Skeleton style={{ height: "32px", width: "180px" }} />
          <Skeleton style={{ height: "240px", width: "100%" }} />
        </div>
      </Show>

      <Show when={gameQuery.isError && gameQuery.error instanceof ApiError && (gameQuery.error as ApiError).status === 404}>
        <Card>
          <EmptyState
            icon="search"
            title="Game server not found"
            description={`No game server exists with id "${props.id}". It may have been deleted.`}
            action={
              <Link href="/" class="btn btn-primary">
                Back to overview
              </Link>
            }
          />
        </Card>
      </Show>

      <Show when={gameQuery.isError && !(gameQuery.error instanceof ApiError && (gameQuery.error as ApiError).status === 404)}>
        <ErrorBox message={errorMessage(gameQuery.error)} onRetry={reload} />
      </Show>

      <Show when={game()}>
        {(detail) => (
          <>
            <div class="mb-4">
              <Link href="/" class="inline-flex items-center gap-1.5 text-[12.5px] mb-2" style={{ color: "var(--text-muted)" }}>
                <Icon name="arrow-left" size={13} />
                All services
              </Link>
              <div class="flex flex-wrap items-start justify-between gap-3">
                <div class="min-w-0">
                  <div class="flex flex-wrap items-center gap-2.5">
                    <h1 class="page-title break-words">{detail().name}</h1>
                    <Show when={detail().install_state === "installing"} fallback={<StateChip state={detail().runtime.state} />}>
                      <Badge tone="blue">
                        <span class="spinner" style={{ width: "11px", height: "11px" }} /> Installing
                      </Badge>
                    </Show>
                    <Show when={detail().install_state === "failed"}>
                      <Badge tone="red">Install failed</Badge>
                    </Show>
                  </div>
                  <div class="flex flex-wrap items-center gap-x-3 gap-y-1.5 mt-1.5 text-[12.5px]">
                    <span class="badge">Minecraft {detail().mc_version}</span>
                    <span class="badge badge-accent">{loaderLabel()}</span>
                    <Show when={detail().java_major}>
                      <span class="badge">Java {detail().java_major}</span>
                    </Show>
                    <span class="mono inline-flex items-center gap-1.5" style={{ color: "var(--text-muted)" }}>
                      <Icon name="layers" size={12} /> TCP :{detail().public_port}
                      <CopyButton value={`:${detail().public_port}`} size="sm" />
                    </span>
                  </div>
                </div>
                <div class="flex flex-wrap items-center gap-2">
                  <Show when={installed() && can("can_manage_services")}>
                    <Show
                      when={!stopped()}
                      fallback={
                        <Show
                          when={runtimeActive()}
                          fallback={
                            <Button variant="primary" icon="play" loading={startMut.isPending} disabled={busy()} onClick={() => startMut.mutate()}>
                              Start
                            </Button>
                          }
                        >
                          <Button variant="danger-solid" icon="x" loading={killMut.isPending} disabled={killMut.isPending} onClick={() => void confirmKill()}>
                            Kill
                          </Button>
                        </Show>
                      }
                    >
                      <Button icon="stop" loading={stopMut.isPending} disabled={busy()} onClick={() => void confirmStop()}>
                        Stop
                      </Button>
                      <Button variant="soft" icon="restart" loading={restartMut.isPending} disabled={busy()} onClick={() => restartMut.mutate()}>
                        Restart
                      </Button>
                      <Button variant="danger-solid" icon="x" loading={killMut.isPending} disabled={killMut.isPending} onClick={() => void confirmKill()}>
                        Kill
                      </Button>
                    </Show>
                  </Show>
                  <Button variant="ghost" icon="refresh" loading={manualRefreshing()} onClick={() => void manualRefresh()} aria-label="Refresh server">
                    Refresh
                  </Button>
                </div>
              </div>
            </div>

            <Show when={detail().install_state !== "ready"}>
              <Card>
                <div class="card-header">
                  <div class="card-title">
                    <Icon name={detail().install_state === "failed" ? "alert" : "download"} size={15} />
                    {detail().install_state === "failed" ? "Installation failed" : "Installing server"}
                  </div>
                  <Show when={detail().install_state === "installing"}>
                    <span class="inline-flex items-center gap-1.5 hint text-[12px]">
                      <span class="spinner" style={{ width: "12px", height: "12px" }} /> Working…
                    </span>
                  </Show>
                </div>
                <div class="p-4 flex flex-col gap-3">
                  <Show when={detail().install_state === "failed"}>
                    <div class="callout callout-danger" role="alert">
                      <Icon name="alert" size={15} class="mt-0.5 shrink-0" />
                      <div class="flex flex-col gap-1">
                        <span class="font-semibold">Kriel could not finish installing this server.</span>
                        <span class="break-words">{detail().install_error ?? "Unknown error"}</span>
                        <span class="hint">Delete this server and create it again to retry the installation.</span>
                      </div>
                    </div>
                  </Show>
                  <Show when={detail().install_state === "installing"}>
                    <div class="callout callout-info">
                      <Icon name="info" size={15} class="mt-0.5 shrink-0" />
                      <div class="hint">
                        {isEasyHorizon()
                          ? `Kriel is downloading Easy Horizon Server for Minecraft ${detail().mc_version} and preparing the server files in `
                          : `Kriel is setting up Java, Fabric ${detail().mc_version} and the server files in `}
                        <span class="mono break-all">{detail().server_dir}</span>. This page refreshes on its own.
                      </div>
                    </div>
                  </Show>
                  <div>
                    <div class="section-label mb-1.5">Install log</div>
                    <div class="log-view" style={{ "max-height": "360px", "overflow-y": "auto", padding: "12px" }}>
                      <pre class="mono text-[12px] whitespace-pre-wrap break-all m-0">{detail().install_log || "Waiting for install output…"}</pre>
                    </div>
                  </div>
                  <Show when={can("can_delete_services")}>
                    <div class="flex justify-end">
                      <Button
                        variant={detail().install_state === "failed" ? "danger-solid" : "ghost"}
                        icon="trash"
                        loading={deleteMut.isPending}
                        onClick={() => void confirmDeleteFailed()}
                      >
                        {detail().install_state === "failed" ? "Delete server" : "Cancel install & delete"}
                      </Button>
                    </div>
                  </Show>
                </div>
              </Card>
            </Show>

            <Show when={installed()}>
              <div class="tabs-list mb-4" role="tablist" aria-label="Game server sections">
                <For each={visibleTabs()}>
                  {(t) => (
                    <button
                      type="button"
                      role="tab"
                      id={`game-tab-${t.id}`}
                      aria-selected={activeTab() === t.id}
                      aria-controls={`game-tabpanel-${t.id}`}
                      tabindex={activeTab() === t.id ? 0 : -1}
                      class="tab"
                      data-selected={activeTab() === t.id ? "" : undefined}
                      onClick={() => goTab(t.id)}
                    >
                      <Icon name={t.icon} size={14} />
                      {t.label}
                      <Show when={t.id === "mods" && detail().mods_count > 0}>
                        <Badge class="ml-0.5">{detail().mods_count}</Badge>
                      </Show>
                    </button>
                  )}
                </For>
              </div>

              <Switch>
                <Match when={activeTab() === "console"}>
                  <GameConsoleTab game={detail()} reload={reload} />
                </Match>
                <Match when={activeTab() === "files"}>
                  <GameFilesTab gameId={detail().id} />
                </Match>
                <Match when={activeTab() === "mods"}>
                  <GameModsTab game={detail()} />
                </Match>
                <Match when={activeTab() === "backups"}>
                  <GameBackupsTab game={detail()} onChanged={reload} />
                </Match>
                <Match when={activeTab() === "settings"}>
                  <GameSettingsTab game={detail()} onChanged={reload} />
                </Match>
              </Switch>

              <div class="mt-4 hint text-[11.5px] flex flex-wrap items-center gap-2">
                <Icon name="info" size={12} />
                Connect in Minecraft (Java Edition) to <span class="mono text-[12px]">{address()}</span>
                <CopyButton value={address()} size="sm" />
                <span>· Server folder <span class="mono">{detail().server_dir}</span></span>
              </div>
            </Show>
          </>
        )}
      </Show>
    </div>
  );
}
