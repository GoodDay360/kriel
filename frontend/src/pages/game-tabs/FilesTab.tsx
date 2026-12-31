import { createMemo, createSignal, For, Show } from "solid-js";
import { createQuery, useQueryClient } from "@tanstack/solid-query";
import {
  extractGameFile,
  gameFileDownloadPath,
  listGameFiles,
  makeGameDir,
  readGameFile,
  removeGameFile,
  renameGameFile,
  uploadGameFile,
  uploadGameWorld,
  writeGameFile,
} from "../../lib/endpoints";
import { downloadFile, errorMessage } from "../../lib/api";
import { confirmDialog } from "../../lib/confirm";
import { toast, toastError } from "../../lib/toast";
import { formatBytes, formatDateTime } from "../../lib/format";
import { Badge, Button, Card, Field, Modal, Spinner } from "../../components/ui";
import { Icon } from "../../components/icons";

const ARCHIVE_EXT = [".zip", ".tar.gz", ".tgz", ".tar.xz", ".txz"];

export function GameFilesTab(props: { gameId: string }): any {
  const qc = useQueryClient();
  const [dir, setDir] = createSignal("");
  const [uploading, setUploading] = createSignal(false);
  const [worldUploading, setWorldUploading] = createSignal(false);
  let fileInput: HTMLInputElement | undefined;
  let worldInput: HTMLInputElement | undefined;

  const filesQuery = createQuery(() => ({
    queryKey: ["game-files", props.gameId, dir()],
    queryFn: () => listGameFiles(props.gameId, dir()),
    refetchInterval: 15000,
  }));

  const refresh = () => void qc.invalidateQueries({ queryKey: ["game-files", props.gameId] });
  const listing = () => filesQuery.data;
  const entries = () => listing()?.entries ?? [];

  const crumbs = createMemo(() => {
    const p = listing()?.path ?? dir();
    const parts = p ? p.split("/").filter(Boolean) : [];
    const out: { name: string; path: string }[] = [{ name: "root", path: "" }];
    let cur = "";
    for (const part of parts) {
      cur = cur ? `${cur}/${part}` : part;
      out.push({ name: part, path: cur });
    }
    return out;
  });

  const openEntry = (isDir: boolean, path: string) => {
    if (isDir) setDir(path);
  };

  const goParent = () => {
    const parent = listing()?.parent;
    if (parent != null) setDir(parent);
  };

  // ---- editor ----
  const [editPath, setEditPath] = createSignal<string | null>(null);
  const [editContent, setEditContent] = createSignal("");
  const [editLoading, setEditLoading] = createSignal(false);
  const [editSaving, setEditSaving] = createSignal(false);
  const openEditor = async (path: string) => {
    setEditPath(path);
    setEditContent("");
    setEditLoading(true);
    try {
      const file = await readGameFile(props.gameId, path);
      if (editPath() !== path) return;
      setEditContent(file.content);
    } catch (err) {
      if (editPath() !== path) return;
      toastError(err, "Could not open file");
      setEditPath(null);
    } finally {
      if (editPath() === path) setEditLoading(false);
    }
  };
  const saveEditor = async () => {
    const path = editPath();
    if (!path || editSaving()) return;
    setEditSaving(true);
    try {
      await writeGameFile(props.gameId, path, editContent());
      toast.success("File saved", path);
      setEditPath(null);
      refresh();
    } catch (err) {
      toastError(err, "Could not save file");
    } finally {
      setEditSaving(false);
    }
  };

  // ---- mkdir / rename ----
  const [mkdirOpen, setMkdirOpen] = createSignal(false);
  const [mkdirName, setMkdirName] = createSignal("");
  const [mkdirBusy, setMkdirBusy] = createSignal(false);
  const createFolder = async () => {
    const n = mkdirName().trim();
    if (!n || mkdirBusy()) return;
    setMkdirBusy(true);
    try {
      const target = dir() ? `${dir()}/${n}` : n;
      await makeGameDir(props.gameId, target);
      toast.success("Folder created", target);
      setMkdirOpen(false);
      setMkdirName("");
      refresh();
    } catch (err) {
      toastError(err, "Could not create folder");
    } finally {
      setMkdirBusy(false);
    }
  };

  const [renameFrom, setRenameFrom] = createSignal<string | null>(null);
  const [renameValue, setRenameValue] = createSignal("");
  const [renameBusy, setRenameBusy] = createSignal(false);
  const openRename = (path: string, name: string) => {
    setRenameFrom(path);
    setRenameValue(name);
  };
  const applyRename = async () => {
    const from = renameFrom();
    const n = renameValue().trim();
    if (!from || !n || renameBusy()) return;
    setRenameBusy(true);
    const parent = from.includes("/") ? from.slice(0, from.lastIndexOf("/")) : "";
    const to = parent ? `${parent}/${n}` : n;
    try {
      await renameGameFile(props.gameId, from, to);
      toast.success("Renamed", `${from} → ${to}`);
      setRenameFrom(null);
      refresh();
    } catch (err) {
      toastError(err, "Could not rename");
    } finally {
      setRenameBusy(false);
    }
  };

  const removeEntry = async (path: string, isDir: boolean, name: string) => {
    const ok = await confirmDialog({
      title: `Delete ${isDir ? "folder" : "file"} ${name}?`,
      description: isDir ? "The folder and its contents will be permanently deleted." : "The file will be permanently deleted.",
      confirmLabel: "Delete",
      danger: true,
    });
    if (!ok) return;
    try {
      await removeGameFile(props.gameId, path);
      toast.success(`Deleted ${name}`);
      refresh();
    } catch (err) {
      toastError(err, "Could not delete");
    }
  };

  const extract = async (path: string) => {
    try {
      const res = await extractGameFile(props.gameId, path);
      toast.success("Archive extracted", res.message);
      refresh();
    } catch (err) {
      toastError(err, "Could not extract archive");
    }
  };

  const onUpload = async (files: FileList | null) => {
    if (!files || files.length === 0) return;
    setUploading(true);
    const arr = Array.from(files);
    let ok = 0;
    const currentDir = listing()?.path ?? dir();
    for (const f of arr) {
      try {
        await uploadGameFile(props.gameId, currentDir, f);
        ok += 1;
      } catch (err) {
        toastError(err, `Upload failed: ${f.name}`);
      }
    }
    setUploading(false);
    if (ok > 0) toast.success(`Uploaded ${ok} file${ok === 1 ? "" : "s"}`);
    if (fileInput) fileInput.value = "";
    refresh();
  };

  const uploadWorld = async (file: File | null) => {
    if (!file) return;
    if (!file.name.toLowerCase().endsWith(".zip")) {
      toast.error("World must be a .zip", "Choose a zipped Minecraft world containing level.dat.");
      if (worldInput) worldInput.value = "";
      return;
    }
    const ok = await confirmDialog({
      title: "Upload world from .zip?",
      description: "The server must be stopped. The existing world/ folder will be replaced, the zip extracted to world/ and server.properties level-name set to world.",
      confirmLabel: "Upload world",
      danger: true,
    });
    if (!ok) {
      if (worldInput) worldInput.value = "";
      return;
    }
    setWorldUploading(true);
    try {
      const res = await uploadGameWorld(props.gameId, file, "world");
      toast.success("World uploaded", res.message);
      refresh();
    } catch (err) {
      toastError(err, "World upload failed");
    } finally {
      setWorldUploading(false);
      if (worldInput) worldInput.value = "";
    }
  };

  const download = async (path: string, name: string) => {
    try {
      await downloadFile(gameFileDownloadPath(props.gameId, path), name);
    } catch (err) {
      toastError(err, "Download failed");
    }
  };

  return (
    <div class="flex flex-col gap-3">
      <Card>
        <div class="p-3 flex flex-wrap items-center gap-2" style={{ "border-bottom": "1px solid var(--border)" }}>
          <div class="flex items-center gap-1 flex-wrap flex-1 min-w-0 mono text-[12.5px]">
            <For each={crumbs()}>
              {(c, i) => (
                <>
                  <Show when={i() > 0}>
                    <span style={{ color: "var(--text-faint)" }}>/</span>
                  </Show>
                  <button
                    type="button"
                    class="btn-link px-1 py-0.5 rounded"
                    onClick={() => setDir(c.path)}
                    style={{ color: i() === crumbs().length - 1 ? "var(--text)" : "var(--accent)" }}
                  >
                    {c.name}
                  </button>
                </>
              )}
            </For>
          </div>
          <div class="flex flex-wrap items-center gap-1.5">
            <Button size="sm" variant="ghost" icon="arrow-left" disabled={listing()?.parent == null} onClick={goParent}>
              Up
            </Button>
            <Button size="sm" variant="ghost" icon="refresh" onClick={refresh} loading={filesQuery.isFetching}>
              Refresh
            </Button>
            <Button
              size="sm"
              variant="ghost"
              icon="folder"
              onClick={() => {
                setMkdirName("");
                setMkdirOpen(true);
              }}
            >
              New folder
            </Button>
            <Button size="sm" variant="ghost" icon="layers" loading={worldUploading()} title="Upload a Minecraft world .zip as the world/ folder (stop the server first)" onClick={() => worldInput?.click()}>
              Upload world
            </Button>
            <input
              ref={worldInput}
              type="file"
              accept=".zip,application/zip"
              class="sr-only"
              onChange={(e) => void uploadWorld(e.currentTarget.files?.[0] ?? null)}
            />
            <Button size="sm" variant="primary" icon="upload" loading={uploading()} onClick={() => fileInput?.click()}>
              Upload
            </Button>
            <input
              ref={fileInput}
              type="file"
              multiple
              class="sr-only"
              onChange={(e) => void onUpload(e.currentTarget.files)}
            />
          </div>
        </div>
        <div class="hint text-[11.5px] px-3 py-2" style={{ "border-bottom": "1px solid var(--border)" }}>
          Server folder: <span class="mono break-all">{listing()?.server_dir ?? "…"}</span> · upload up to the KRIEL_MAX_UPLOAD_SIZE limit per file.
        </div>

        <Show when={filesQuery.isPending}>
          <div class="p-4 flex items-center gap-2 hint">
            <Spinner /> Loading files…
          </div>
        </Show>
        <Show when={filesQuery.isError}>
          <div class="p-4 callout callout-danger m-3" role="alert">
            <Icon name="alert" size={15} class="mt-0.5 shrink-0" />
            <span>{errorMessage(filesQuery.error)}</span>
          </div>
        </Show>
        <Show when={listing()}>
          <div class="overflow-auto" style={{ "max-height": "58vh" }}>
            <table class="table table-files">
              <thead>
                <tr>
                  <th>Name</th>
                  <th style={{ width: "110px" }}>Size</th>
                  <th style={{ width: "190px" }}>Modified</th>
                  <th style={{ width: "1px" }} />
                </tr>
              </thead>
              <tbody>
                <Show when={entries().length === 0}>
                  <tr>
                    <td colspan={4} class="hint text-center py-6">
                      This folder is empty.
                    </td>
                  </tr>
                </Show>
                <For each={entries()}>
                  {(ent) => (
                    <tr>
                      <td>
                        <button
                          type="button"
                          class="inline-flex items-center gap-2 text-left minimal-button"
                          style={{ color: ent.is_dir ? "var(--accent)" : "var(--text)" }}
                          onClick={() => openEntry(ent.is_dir, ent.path)}
                        >
                          <Icon name={ent.is_dir ? "folder" : "file"} size={14} />
                          <span class="mono text-[12.5px] break-all">{ent.name}</span>
                          <Show when={ARCHIVE_EXT.some((ext) => ent.name.toLowerCase().endsWith(ext))}>
                            <Badge>archive</Badge>
                          </Show>
                        </button>
                      </td>
                      <td class="mono text-[11.5px] hint whitespace-nowrap">{ent.is_dir ? "—" : formatBytes(ent.size)}</td>
                      <td class="text-[11.5px] hint whitespace-nowrap">{formatDateTime(ent.modified)}</td>
                      <td>
                        <div class="flex items-center gap-0.5 justify-end">
                          <Show when={!ent.is_dir && ent.editable}>
                            <Button size="sm" variant="ghost" icon="file" title="Edit" aria-label={`Edit ${ent.name}`} onClick={() => void openEditor(ent.path)} />
                          </Show>
                          <Show when={!ent.is_dir}>
                            <Button size="sm" variant="ghost" icon="download" title="Download" aria-label={`Download ${ent.name}`} onClick={() => void download(ent.path, ent.name)} />
                          </Show>
                          <Show when={!ent.is_dir && ARCHIVE_EXT.some((ext) => ent.name.toLowerCase().endsWith(ext))}>
                            <Button size="sm" variant="ghost" icon="layers" title="Extract archive" aria-label={`Extract ${ent.name}`} onClick={() => void extract(ent.path)} />
                          </Show>
                          <Button size="sm" variant="ghost" icon="copy" title="Rename" aria-label={`Rename ${ent.name}`} onClick={() => openRename(ent.path, ent.name)} />
                          <Button size="sm" variant="ghost" icon="trash" title="Delete" aria-label={`Delete ${ent.name}`} onClick={() => void removeEntry(ent.path, ent.is_dir, ent.name)} />
                        </div>
                      </td>
                    </tr>
                  )}
                </For>
              </tbody>
            </table>
          </div>
        </Show>
      </Card>

      <Modal
        open={!!editPath()}
        onOpenChange={(open) => {
          if (!open) setEditPath(null);
        }}
        title={`Edit ${editPath() ?? ""}`}
        description="Changes are saved to the server folder."
        size="lg"
        footer={
          <>
            <Button variant="ghost" onClick={() => setEditPath(null)} disabled={editSaving()}>
              Cancel
            </Button>
            <Button variant="primary" icon="check" loading={editSaving()} disabled={editLoading()} onClick={() => void saveEditor()}>
              Save file
            </Button>
          </>
        }
      >
        <Show when={editLoading()}>
          <div class="flex items-center gap-2 hint py-6">
            <Spinner /> Loading file…
          </div>
        </Show>
        <Show when={!editLoading()}>
          <textarea
            class="textarea mono-input file-editor-textarea"
            rows={20}
            value={editContent()}
            onInput={(e) => setEditContent(e.currentTarget.value)}
            onWheel={(e) => e.stopPropagation()}
            aria-label="File content"
            spellcheck={false}
          />
        </Show>
      </Modal>

      <Modal
        open={mkdirOpen()}
        onOpenChange={setMkdirOpen}
        title="New folder"
        size="sm"
        footer={
          <>
            <Button variant="ghost" onClick={() => setMkdirOpen(false)}>
              Cancel
            </Button>
            <Button variant="primary" icon="folder" loading={mkdirBusy()} disabled={!mkdirName().trim() || mkdirBusy()} onClick={() => void createFolder()}>
              Create
            </Button>
          </>
        }
      >
        <Field label="Folder name" for="gf-mkdir">
          <input
            id="gf-mkdir"
            class="input mono-input"
            value={mkdirName()}
            placeholder="plugins"
            onInput={(e) => setMkdirName(e.currentTarget.value)}
            onKeyDown={(e) => e.key === "Enter" && void createFolder()}
          />
        </Field>
        <div class="hint mt-2">
          Created inside <span class="mono">{listing()?.path || "/"}</span>
        </div>
      </Modal>

      <Modal
        open={!!renameFrom()}
        onOpenChange={(open) => {
          if (!open) setRenameFrom(null);
        }}
        title="Rename"
        size="sm"
        footer={
          <>
            <Button variant="ghost" onClick={() => setRenameFrom(null)}>
              Cancel
            </Button>
            <Button variant="primary" icon="check" loading={renameBusy()} disabled={!renameValue().trim() || renameBusy()} onClick={() => void applyRename()}>
              Rename
            </Button>
          </>
        }
      >
        <Field label="New name" for="gf-rename">
          <input
            id="gf-rename"
            class="input mono-input"
            value={renameValue()}
            onInput={(e) => setRenameValue(e.currentTarget.value)}
            onKeyDown={(e) => e.key === "Enter" && void applyRename()}
          />
        </Field>
      </Modal>
    </div>
  );
}
