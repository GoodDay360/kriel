import { createSignal, For, Show } from "solid-js";
import { createMutation, createQuery, useQueryClient } from "@tanstack/solid-query";
import {
  deleteGameBackup,
  gameBackupDownloadPath,
  getGameBackups,
  getGameMeta,
  runGameBackup,
  updateGame,
} from "../../lib/endpoints";
import type { GameServerDetail, GameBackupFile } from "../../lib/types";
import { downloadFile, errorMessage } from "../../lib/api";
import { confirmDialog } from "../../lib/confirm";
import { toast, toastError } from "../../lib/toast";
import { formatBytes, formatDateTime } from "../../lib/format";
import { Badge, Button, Card, Field, Skeleton, Toggle } from "../../components/ui";
import { SearchableSelect } from "../../components/SearchableSelect";
import { Icon } from "../../components/icons";

const INTERVALS = [6, 7, 8, 9, 10, 11, 12];
const COUNTS = [1, 2, 3];

export function GameBackupsTab(props: { game: GameServerDetail; onChanged: () => void }): any {
  const qc = useQueryClient();
  const metaQ = createQuery(() => ({ queryKey: ["game-meta"], queryFn: getGameMeta }));
  const backupsQ = createQuery(() => ({
    queryKey: ["game-backups", props.game.id],
    queryFn: () => getGameBackups(props.game.id),
    refetchInterval: 30000,
  }));

  const [enabled, setEnabled] = createSignal(props.game.backup_enabled);
  const [intervalHours, setIntervalHours] = createSignal(String(props.game.backup_interval_hours));
  const [count, setCount] = createSignal(String(props.game.backup_count));
  const [root, setRoot] = createSignal(props.game.backup_root ?? "");
  const [downloading, setDownloading] = createSignal<string | null>(null);

  const roots = () => {
    const list = metaQ.data?.backup_roots ?? [];
    const current = root() || props.game.backup_root;
    return current && !list.includes(current) ? [current, ...list] : list;
  };
  const effectiveRoot = () => root() || props.game.backup_root || metaQ.data?.default_backup_root || (metaQ.data?.backup_roots ?? [])[0] || "";

  const saveMut = createMutation(() => ({
    mutationFn: () =>
      updateGame(props.game.id, {
        backup_enabled: enabled(),
        backup_interval_hours: Number(intervalHours()),
        backup_count: Number(count()),
        backup_root: effectiveRoot(),
      }),
    onSuccess: (detail) => {
      qc.setQueryData(["game", props.game.id], detail);
      void qc.invalidateQueries({ queryKey: ["game-backups", props.game.id] });
      void qc.invalidateQueries({ queryKey: ["games"] });
      toast.success("Backup settings saved");
      props.onChanged();
    },
    onError: (err) => toastError(err, "Could not save backup settings"),
  }));

  const backupNowMut = createMutation(() => ({
    mutationFn: () => runGameBackup(props.game.id),
    onSuccess: (resp) => {
      qc.setQueryData(["game-backups", props.game.id], resp);
      const newest = resp.files[0];
      toast.success("Backup created", newest ? `${newest.filename} · ${formatBytes(newest.size)}` : resp.dir);
      props.onChanged();
    },
    onError: (err) => toastError(err, "Backup failed"),
  }));

  const deleteMut = createMutation(() => ({
    mutationFn: (filename: string) => deleteGameBackup(props.game.id, filename),
    onSuccess: (_v, filename) => {
      toast.success("Backup deleted", filename);
      void qc.invalidateQueries({ queryKey: ["game-backups", props.game.id] });
    },
    onError: (err) => toastError(err, "Could not delete backup"),
  }));

  const downloadBackup = async (filename: string) => {
    if (downloading()) return;
    setDownloading(filename);
    try {
      await downloadFile(gameBackupDownloadPath(props.game.id, filename), filename);
    } catch (err) {
      toastError(err, "Could not download backup");
    } finally {
      setDownloading(null);
    }
  };

  const confirmDelete = async (filename: string) => {
    const ok = await confirmDialog({
      title: "Delete this backup?",
      description: `${filename} will be permanently deleted.`,
      confirmLabel: "Delete backup",
      danger: true,
    });
    if (ok) deleteMut.mutate(filename);
  };

  const files = () => backupsQ.data?.files ?? [];
  const lastAt = () => backupsQ.data?.last_backup_at ?? props.game.last_backup_at;
  const lastError = () => backupsQ.data?.last_backup_error ?? props.game.last_backup_error;

  return (
    <div class="flex flex-col gap-3">
      <Card>
        <div class="card-header">
          <div class="card-title">
            <Icon name="download" size={15} /> World backup settings
          </div>
          <Show when={enabled()}>
            <Badge tone="accent">every {intervalHours()}h · keep {count()}</Badge>
          </Show>
        </div>
        <div class="p-4 flex flex-col gap-4">
          <Toggle
            checked={enabled()}
            onChange={setEnabled}
            label="Automatically back up the world folder as a .tar.gz archive"
          />
          <div class="grid grid-cols-1 md:grid-cols-3 gap-3.5">
            <Field label="Backup every" for="bk-interval" hint="Minimum 6 hours, maximum 12 hours.">
              <select
                id="bk-interval"
                class="select"
                value={intervalHours()}
                onChange={(e) => setIntervalHours(e.currentTarget.value)}
              >
                <For each={INTERVALS}>{(h) => <option value={String(h)}>{h} hours</option>}</For>
              </select>
            </Field>
            <Field label="Backups to keep" for="bk-count" hint="Old backups beyond this count are removed automatically. Max 3.">
              <select id="bk-count" class="select" value={count()} onChange={(e) => setCount(e.currentTarget.value)}>
                <For each={COUNTS}>{(c) => <option value={String(c)}>{c}</option>}</For>
              </select>
            </Field>
            <Field
              label="Backup root"
              for="bk-root"
              hint="Search and select an allowed root. Backups go to <root>/backup/<server-name>/ (or <root>/<server-name>/ when the root itself is named backup)."
            >
              <SearchableSelect
                id="bk-root"
                options={roots()}
                value={effectiveRoot()}
                onChange={setRoot}
                placeholder={effectiveRoot() || "Search backup roots…"}
                disabled={metaQ.isPending || roots().length === 0}
                emptyLabel={`No backup roots match “${effectiveRoot()}”.`}
              />
            </Field>
          </div>
          <Show when={backupsQ.data?.dir}>
            <div class="hint text-[11.5px]">
              Backup folder: <span class="mono">{backupsQ.data!.dir}</span>
            </div>
          </Show>
          <div class="flex flex-wrap items-center justify-between gap-2">
            <div class="hint text-[11.5px] max-w-xl">
              When the server is running, Kriel sends <code class="mono">save-off</code> and <code class="mono">save-all flush</code> before archiving, then turns saving back on.
            </div>
            <Button variant="primary" icon="check" loading={saveMut.isPending} onClick={() => saveMut.mutate()}>
              Save backup settings
            </Button>
          </div>
        </div>
      </Card>

      <Card>
        <div class="card-header">
          <div class="card-title">
            <Icon name="history" size={15} /> Backups ({files().length})
          </div>
          <div class="flex items-center gap-1.5">
            <Button size="sm" variant="ghost" icon="refresh" loading={backupsQ.isFetching} onClick={() => void backupsQ.refetch()}>
              Refresh
            </Button>
            <Button
              size="sm"
              variant="primary"
              icon="download"
              loading={backupNowMut.isPending}
              disabled={backupNowMut.isPending}
              onClick={() => backupNowMut.mutate()}
            >
              Backup now
            </Button>
          </div>
        </div>
        <div class="p-3 flex flex-col gap-3">
          <div class="flex flex-wrap items-center gap-x-4 gap-y-1 text-[12px] hint">
            <span>
              Last backup: <span class="mono">{lastAt() ? formatDateTime(lastAt()) : "never"}</span>
            </span>
            <Show when={lastError()}>
              <span style={{ color: "var(--ctp-red)" }}>Last error: {lastError()}</span>
            </Show>
          </div>
          <Show when={backupsQ.isPending}>
            <Skeleton style={{ height: "54px" }} />
            <Skeleton style={{ height: "54px" }} />
          </Show>
          <Show when={backupsQ.isError}>
            <div class="callout callout-danger" role="alert">
              <Icon name="alert" size={15} class="mt-0.5 shrink-0" />
              <span>{errorMessage(backupsQ.error)}</span>
            </div>
          </Show>
          <Show when={backupsQ.data && files().length === 0}>
            <div class="hint py-5 text-center">
              No backups yet. Click <strong>Backup now</strong> or enable scheduled backups above.
            </div>
          </Show>
          <For each={files()}>
            {(f: GameBackupFile) => (
              <div class="rounded-xl p-3 flex flex-wrap items-center gap-3" style={{ background: "var(--bg)", border: "1px solid var(--border)" }}>
                <span class="grid place-items-center w-9 h-9 rounded-lg shrink-0" style={{ background: "var(--accent-soft)", color: "var(--accent)" }}>
                  <Icon name="download" size={15} />
                </span>
                <div class="min-w-[150px] flex-1">
                  <div class="mono text-[12.5px] break-all">{f.filename}</div>
                  <div class="hint text-[11.5px]">
                    {formatBytes(f.size)} · {formatDateTime(f.created_at)}
                  </div>
                </div>
                <div class="flex items-center gap-1.5">
                  <Button
                    size="sm"
                    variant="ghost"
                    icon="download"
                    aria-label={`Download ${f.filename}`}
                    loading={downloading() === f.filename}
                    disabled={downloading() !== null}
                    onClick={() => void downloadBackup(f.filename)}
                  >
                    Download
                  </Button>
                  <Button
                    size="sm"
                    variant="ghost"
                    icon="trash"
                    aria-label={`Delete ${f.filename}`}
                    loading={deleteMut.isPending}
                    onClick={() => void confirmDelete(f.filename)}
                  />
                </div>
              </div>
            )}
          </For>
        </div>
      </Card>
    </div>
  );
}
