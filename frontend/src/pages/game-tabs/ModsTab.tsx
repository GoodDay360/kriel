import { createEffect, createSignal, For, onCleanup, Show } from "solid-js";
import { createMutation, createQuery, useQueryClient } from "@tanstack/solid-query";
import {
  deleteGameMod,
  getGameMods,
  installGameMod,
  searchGameMods,
  uploadGameMod,
  updateGameMods,
  patchGameMod,
} from "../../lib/endpoints";
import type { GameServerDetail, GameModInfo, ModrinthSearchResult } from "../../lib/types";
import { errorMessage } from "../../lib/api";
import { confirmDialog } from "../../lib/confirm";
import { toast, toastError } from "../../lib/toast";
import { formatNumber } from "../../lib/format";
import { Badge, Button, Card, EmptyState, ErrorBox, Skeleton, Toggle } from "../../components/ui";
import { Icon } from "../../components/icons";

function ModIcon(props: { url?: string | null; title: string }): any {
  const [broken, setBroken] = createSignal(false);
  createEffect(() => {
    props.url;
    setBroken(false);
  });
  return (
    <Show
      when={!!props.url && !broken()}
      fallback={
        <span class="grid place-items-center w-10 h-10 rounded-lg shrink-0 font-bold text-[12px]" style={{ background: "var(--accent-soft)", color: "var(--accent)" }}>
          {props.title.slice(0, 2).toUpperCase()}
        </span>
      }
    >
      <img
        src={props.url!}
        alt=""
        width={40}
        height={40}
        class="rounded-lg shrink-0 object-cover"
        style={{ width: "40px", height: "40px", background: "var(--surface0)" }}
        loading="lazy"
        referrerpolicy="no-referrer"
        onError={() => setBroken(true)}
      />
    </Show>
  );
}

export function GameModsTab(props: { game: GameServerDetail }): any {
  const qc = useQueryClient();
  const isEasyHorizon = () => props.game.loader === "easy-horizon";
  const [query, setQuery] = createSignal("");
  const [debounced, setDebounced] = createSignal("");
  const [includeAll, setIncludeAll] = createSignal(false);
  const [installingId, setInstallingId] = createSignal<string | null>(null);
  const [uploadingMod, setUploadingMod] = createSignal(false);
  let modFileInput: HTMLInputElement | undefined;

  let debounceTimer: number | undefined;
  createEffect(() => {
    const q = query();
    if (debounceTimer) window.clearTimeout(debounceTimer);
    debounceTimer = window.setTimeout(() => setDebounced(q), 350);
  });
  onCleanup(() => {
    if (debounceTimer) window.clearTimeout(debounceTimer);
  });

  const modsQuery = createQuery(() => ({
    queryKey: ["game-mods", props.game.id],
    queryFn: () => getGameMods(props.game.id, false),
    staleTime: 10_000,
  }));
  const [checkingUpdates, setCheckingUpdates] = createSignal(false);
  const checkUpdates = async () => {
    if (checkingUpdates()) return;
    setCheckingUpdates(true);
    try {
      const updated = await getGameMods(props.game.id, true);
      qc.setQueryData(["game-mods", props.game.id], updated);
      const n = updated.filter((m) => m.update_available).length;
      if (n > 0) toast.info(`${n} mod update${n === 1 ? "" : "s"} available`, "Use Update all or update a mod.");
      else toast.info("All installed mods are up to date");
    } catch (err) {
      toastError(err, "Could not check mod updates");
    } finally {
      setCheckingUpdates(false);
    }
  };
  const mods = () => modsQuery.data ?? [];
  const installedIds = () => new Set(mods().map((m) => m.project_id));

  const searchQuery = createQuery(() => ({
    queryKey: ["mod-search", props.game.id, debounced(), includeAll()],
    queryFn: () => searchGameMods(props.game.id, debounced(), 20, includeAll()),
    staleTime: 30_000,
    enabled: !isEasyHorizon(),
  }));

  const uploadLocalMod = async (file: File | null) => {
    if (!file) return;
    const extension = isEasyHorizon() ? ".hmod" : ".jar";
    if (!file.name.toLowerCase().endsWith(extension)) {
      toast.error(
        isEasyHorizon() ? "Mod must be a .hmod file" : "Mod must be a .jar file",
        isEasyHorizon() ? "Choose a Horizon mod package." : "Choose a Minecraft mod jar.",
      );
      if (modFileInput) modFileInput.value = "";
      return;
    }
    setUploadingMod(true);
    try {
      const info = await uploadGameMod(props.game.id, file);
      afterModChange(
        `${info.title} installed`,
        isEasyHorizon()
          ? "Enabled in horizon-mods.txt. Restart the server to load it."
          : "Restart the server to load the mod.",
      );
    } catch (err) {
      toastError(err, "Could not upload mod");
    } finally {
      setUploadingMod(false);
      if (modFileInput) modFileInput.value = "";
    }
  };

  const invalidate = () => {
    void qc.invalidateQueries({ queryKey: ["game-mods", props.game.id] });
    void qc.invalidateQueries({ queryKey: ["game", props.game.id] });
    void qc.invalidateQueries({ queryKey: ["games"] });
  };

  const afterModChange = (successTitle: string, detail?: string) => {
    invalidate();
    toast.success(successTitle, detail ?? "Restart the server to load the changes.");
  };

  const installMut = createMutation(() => ({
    mutationFn: (projectId: string) => installGameMod(props.game.id, projectId),
    onMutate: (projectId) => setInstallingId(projectId),
    onSuccess: (info) => {
      afterModChange(`${info.title} installed`, `${info.filename} · ${info.version_number}. Restart the server to load it.`);
    },
    onError: (err, projectId) => toastError(err, `Could not install mod ${projectId}`),
    onSettled: () => setInstallingId(null),
  }));

  const [updatingOne, setUpdatingOne] = createSignal<string | null>(null);
  const updateOne = async (projectId: string, title: string) => {
    setUpdatingOne(projectId);
    try {
      const res = await updateGameMods(props.game.id, [projectId]);
      if (res.failed.length > 0) {
        toastError(new Error(res.failed[0].message), `Could not update ${title}`);
        invalidate();
      } else if (res.updated.length > 0) {
        afterModChange(`${title} updated`, "Restart the server to load the new mod version.");
      } else {
        toast.info(`${title} is already up to date`);
        invalidate();
      }
    } catch (err) {
      toastError(err, `Could not update ${title}`);
    } finally {
      setUpdatingOne(null);
    }
  };

  const updateAllMut = createMutation(() => ({
    mutationFn: () => updateGameMods(props.game.id),
    onSuccess: (res) => {
      if (res.failed.length > 0) {
        toast.error("Some mods failed to update", res.failed.map((f) => `${f.project_id}: ${f.message}`).join("; "));
      }
      if (res.updated.length > 0) {
        afterModChange(`Updated ${res.updated.length} mod${res.updated.length === 1 ? "" : "s"}`, "Restart the server to load the updated mods.");
      } else {
        if (res.failed.length === 0) toast.info("All installed mods are up to date");
        invalidate();
      }
    },
    onError: (err) => toastError(err, "Could not update mods"),
  }));

  const deleteMut = createMutation(() => ({
    mutationFn: (m: { projectId: string; title: string }) => deleteGameMod(props.game.id, m.projectId),
    onSuccess: (_v, m) => {
      afterModChange(`${m.title} removed`, "Restart the server to unload the mod.");
    },
    onError: (err) => toastError(err, "Could not remove mod"),
  }));

  const [togglingId, setTogglingId] = createSignal<string | null>(null);
  const toggleAuto = createMutation(() => ({
    mutationFn: (v: { projectId: string; auto: boolean }) => patchGameMod(props.game.id, v.projectId, v.auto),
    onMutate: (v) => {
      setTogglingId(v.projectId);
      const prev = qc.getQueryData<GameModInfo[]>(["game-mods", props.game.id]);
      qc.setQueryData<GameModInfo[]>(["game-mods", props.game.id], (old) =>
        old?.map((m) => (m.project_id === v.projectId ? { ...m, auto_update: v.auto } : m)),
      );
      return { prev };
    },
    onError: (err, _v, ctx) => {
      if (ctx?.prev) qc.setQueryData(["game-mods", props.game.id], ctx.prev);
      toastError(err, "Could not change auto-update");
    },
    onSettled: () => {
      setTogglingId(null);
      invalidate();
    },
  }));

  const confirmRemove = async (m: GameModInfo) => {
    const ok = await confirmDialog({
      title: `Remove ${m.title}?`,
      description: isEasyHorizon()
        ? `This deletes ${m.filename} from horizon-mods/ and removes it from horizon-mods.txt.`
        : `This deletes ${m.filename} from the mods folder.`,
      confirmLabel: "Remove mod",
      danger: true,
    });
    if (ok) deleteMut.mutate({ projectId: m.project_id, title: m.title });
  };

  const pendingUpdates = () => mods().filter((m) => m.update_available).length;

  return (
    <div class="flex flex-col gap-4">
      <Card>
        <div class="card-header">
          <div class="card-title">
            <Icon name="layers" size={15} /> Installed mods ({mods().length})
            <Show when={pendingUpdates() > 0}>
              <Badge tone="yellow" class="ml-1.5">{pendingUpdates()} update{pendingUpdates() === 1 ? "" : "s"}</Badge>
            </Show>
          </div>
          <div class="flex items-center gap-1.5">
            <input
              ref={modFileInput}
              type="file"
              accept={isEasyHorizon() ? ".hmod" : ".jar,application/java-archive"}
              class="sr-only"
              onChange={(e) => void uploadLocalMod(e.currentTarget.files?.[0] ?? null)}
            />
            <Button size="sm" variant="ghost" icon="upload" loading={uploadingMod()} disabled={uploadingMod()} onClick={() => modFileInput?.click()}>
              Upload {isEasyHorizon() ? ".hmod" : ".jar"}
            </Button>
            <Show when={!isEasyHorizon()}>
              <Button size="sm" variant="ghost" icon="refresh" loading={checkingUpdates()} disabled={checkingUpdates()} onClick={() => void checkUpdates()}>
                Check updates
              </Button>
              <Button
                size="sm"
                variant="primary"
                icon="download"
                loading={updateAllMut.isPending}
                disabled={updateAllMut.isPending || mods().length === 0}
                onClick={() => updateAllMut.mutate()}
              >
                Update all
              </Button>
            </Show>
          </div>
        </div>
        <div class="p-3 flex flex-col gap-2">
          <Show when={modsQuery.isPending}>
            <Skeleton style={{ height: "64px" }} />
            <Skeleton style={{ height: "64px" }} />
          </Show>
          <Show when={modsQuery.isError}>
            <ErrorBox message={errorMessage(modsQuery.error)} onRetry={() => void modsQuery.refetch()} />
          </Show>
          <Show when={modsQuery.data && mods().length === 0}>
            <div class="hint py-4 text-center">
              {isEasyHorizon()
                ? "No mods installed yet. Upload a .hmod package to install one."
                : "No mods installed yet. Search Modrinth below to install mods."}
            </div>
          </Show>
          <For each={mods()}>
            {(m) => (
              <div class="rounded-xl p-3 flex flex-wrap items-center gap-3" style={{ background: "var(--bg)", border: "1px solid var(--border)" }}>
                <ModIcon url={m.icon_url} title={m.title} />
                <div class="min-w-[150px] flex-1">
                  <div class="flex flex-wrap items-center gap-2">
                    <span class="font-semibold text-[13.5px] break-words">{m.title}</span>
                    <Badge>{m.version_number || "installed"}</Badge>
                    <Show when={isEasyHorizon() && m.enabled !== null}>
                      <Badge tone={m.enabled === false ? "yellow" : "green"}>{m.enabled === false ? "disabled" : "enabled"}</Badge>
                    </Show>
                    <Show when={m.update_available}>
                      <Badge tone="yellow">update {m.update_available}</Badge>
                    </Show>
                  </div>
                  <div class="mono text-[11.5px] hint break-all mt-0.5">{m.filename}</div>
                </div>
                <Show when={!m.project_id.startsWith("local:")}>
                  <div class="flex flex-wrap items-center gap-2 w-full sm:w-auto">
                    <label class="inline-flex items-center gap-1.5 text-[12px] cursor-pointer shrink-0" title="Include this mod when updating all / automatic updates">
                      <input
                        type="checkbox"
                        class="checkbox"
                        checked={m.auto_update}
                        disabled={togglingId() === m.project_id}
                        onChange={(e) => toggleAuto.mutate({ projectId: m.project_id, auto: e.currentTarget.checked })}
                      />
                      auto-update
                    </label>
                    <Button
                      size="sm"
                      variant={m.update_available ? "primary" : "ghost"}
                      icon="download"
                      loading={updatingOne() === m.project_id}
                      disabled={updatingOne() != null || updateAllMut.isPending}
                      onClick={() => void updateOne(m.project_id, m.title)}
                    >
                      Update
                    </Button>
                    <Button size="sm" variant="ghost" icon="trash" aria-label={`Remove ${m.title}`} onClick={() => void confirmRemove(m)} disabled={deleteMut.isPending} />
                  </div>
                </Show>
                <Show when={m.project_id.startsWith("local:")}>
                  <Button size="sm" variant="ghost" icon="trash" aria-label={`Remove ${m.title}`} onClick={() => void confirmRemove(m)} disabled={deleteMut.isPending} />
                </Show>
              </div>
            )}
          </For>
          <div class="hint text-[11.5px]">
            <Show
              when={isEasyHorizon()}
              fallback={
                <>
                  Changes replace files in <code class="mono">mods/</code>. Restart the server to load them. Kriel checks enabled mods for updates every 30 minutes while the server is installed.
                </>
              }
            >
              Uploads go into <code class="mono">horizon-mods/</code> as <code class="mono">&lt;id&gt;.hmod</code> and are enabled with{" "}
              <code class="mono">mod.&lt;id&gt;:true</code> in <code class="mono">horizon-mods.txt</code>. Restart the server to load them.
            </Show>
          </div>
        </div>
      </Card>

      <Show when={!isEasyHorizon()}>
        <Card>
          <div class="card-header">
            <div class="card-title">
              <Icon name="search" size={15} /> Find mods on Modrinth
            </div>
            <div class="flex items-center gap-2">
              <Toggle checked={includeAll()} onChange={setIncludeAll} label="Show all (include client-only)" ariaLabel="Show all mods including client-only" />
            </div>
          </div>
          <div class="p-3 flex flex-col gap-3">
            <div class="flex flex-wrap gap-2">
              <input
                class="input flex-1 min-w-[220px]"
                placeholder={`Search server-side Fabric mods for Minecraft ${props.game.mc_version}…`}
                value={query()}
                onInput={(e) => setQuery(e.currentTarget.value)}
                aria-label="Search Modrinth mods"
                autocomplete="off"
              />
            </div>
            <div class="hint text-[11.5px]">
              Results include server-side mods. Turn on “Show all” to include client-only mods. Filtered to Fabric and Minecraft {props.game.mc_version}.
            </div>

            <Show when={searchQuery.isPending}>
              <div class="flex flex-col gap-2">
                <Skeleton style={{ height: "68px" }} />
                <Skeleton style={{ height: "68px" }} />
                <Skeleton style={{ height: "68px" }} />
              </div>
            </Show>
            <Show when={searchQuery.isError}>
              <ErrorBox message={errorMessage(searchQuery.error)} onRetry={() => void searchQuery.refetch()} />
            </Show>
            <Show when={searchQuery.data}>
              <div class="flex flex-col gap-2">
                <Show when={searchQuery.data!.results.length === 0}>
                  <EmptyState icon="search" title="No mods found" description="Try a different search term or enable “Show all” to include client-only mods." />
                </Show>
                <For each={searchQuery.data!.results}>
                  {(r: ModrinthSearchResult) => (
                    <div class="rounded-xl p-3 flex flex-wrap items-start gap-3" style={{ background: "var(--bg)", border: "1px solid var(--border)" }}>
                      <ModIcon url={r.icon_url} title={r.title} />
                      <div class="min-w-[150px] flex-1">
                        <div class="flex flex-wrap items-center gap-2">
                          <span class="font-semibold text-[13.5px]">{r.title}</span>
                          <span class="hint text-[11.5px]">by {r.author || "unknown"}</span>
                          <span class="hint text-[11.5px]">· {formatNumber(r.downloads)} downloads</span>
                        </div>
                        <div class="text-[12px] hint mt-1 line-clamp-2">{r.description}</div>
                      </div>
                      <Show
                        when={!installedIds().has(r.project_id)}
                        fallback={<Badge tone="green">installed</Badge>}
                      >
                        <Button
                          size="sm"
                          variant="primary"
                          icon="download"
                          loading={installingId() === r.project_id}
                          disabled={installingId() != null || installMut.isPending}
                          onClick={() => installMut.mutate(r.project_id)}
                        >
                          Install
                        </Button>
                      </Show>
                    </div>
                  )}
                </For>
              </div>
            </Show>
            <Show when={installingId()}>
              <div class="hint inline-flex items-center gap-1.5">
                <span class="spinner" style={{ width: "12px", height: "12px" }} /> Downloading and verifying mod from Modrinth…
              </div>
            </Show>
          </div>
        </Card>
      </Show>
    </div>
  );
}
