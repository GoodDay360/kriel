import { createEffect, createSignal, For, Index, on, Show } from "solid-js";
import { createQuery, useQueryClient } from "@tanstack/solid-query";
import { envExportPath, getEnv, importEnv, putEnv } from "../lib/endpoints";
import { downloadFile } from "../lib/api";
import type { AppDetail, EnvItemInput, EnvVar } from "../lib/types";
import { errorMessage } from "../lib/api";
import { toast, toastError } from "../lib/toast";
import { Badge, Button, Card, CardHeader, ErrorBox, Skeleton } from "./ui";
import { Icon } from "./icons";

interface EnvRow {
  id: number;
  key: string;
  value: string;
  is_secret: boolean;
  masked: boolean;
  revealed: boolean;
  source: "dashboard" | "data_file" | "both";
}

let rowSeq = 1;

function toRows(list: EnvVar[]): EnvRow[] {
  return list.map((e) => ({
    id: rowSeq++,
    key: e.key,
    value: e.value,
    is_secret: e.is_secret,
    masked: e.masked,
    revealed: false,
    source: e.source,
  }));
}

export function EnvEditor(props: { app: AppDetail }): any {
  const qc = useQueryClient();
  const appId = () => props.app.id;
  const envQuery = createQuery(() => ({
    queryKey: ["env", appId()],
    queryFn: () => getEnv(appId()),
  }));

  const [rows, setRows] = createSignal<EnvRow[]>([]);
  const [dirty, setDirty] = createSignal(false);
  const [formError, setFormError] = createSignal<string | null>(null);
  const [saving, setSaving] = createSignal(false);
  const [importText, setImportText] = createSignal("");
  const [importReplace, setImportReplace] = createSignal(false);
  const [importing, setImporting] = createSignal(false);
  const [importError, setImportError] = createSignal<string | null>(null);
  const [exporting, setExporting] = createSignal(false);
  const [showImport, setShowImport] = createSignal(false);
  const [revealing, setRevealing] = createSignal(false);
  let importFileInput: HTMLInputElement | undefined;

  createEffect(
    on(
      () => envQuery.data,
      (data) => {
        if (data && !dirty()) setRows(toRows(data));
      },
    ),
  );

  const editRow = (id: number, patch: Partial<EnvRow>) => {
    setDirty(true);
    setRows((prev) =>
      prev.map((r) => {
        if (r.id !== id) return r;
        const next: EnvRow = {
          ...r,
          ...patch,
          // Typing a value replaces the mask placeholder with the real (new) value.
          masked: patch.value !== undefined ? false : patch.masked ?? r.masked,
        };
        if (patch.value !== undefined && next.is_secret) next.revealed = true;
        return next;
      }),
    );
  };

  const addRow = () => {
    setDirty(true);
    setRows((prev) => [...prev, { id: rowSeq++, key: "", value: "", is_secret: false, masked: false, revealed: false, source: "dashboard" }]);
  };

  const removeRow = (id: number) => {
    setDirty(true);
    setRows((prev) => prev.filter((r) => r.id !== id));
  };

  const dataFileRows = () => rows().filter((r) => r.source === "data_file");
  const dashboardRows = () => rows().filter((r) => r.source !== "data_file");

  // Fetch the real values of all secret dashboard vars once (admin session, audited) and
  // keep them in the rows with `masked: false`; hiding a row then just renders a password
  // input, so edits survive repeated show/hide and are saved without losing focus.
  const loadRevealedSecrets = async () => {
    if (revealing()) return;
    setRevealing(true);
    try {
      const full = await getEnv(appId(), true);
      const real = new Map(full.filter((e) => e.source !== "data_file").map((e) => [e.key, e]));
      setRows((prev) =>
        prev.map((r) => {
          if (r.source === "data_file" || !r.is_secret || !r.masked) return r;
          const hit = real.get(r.key);
          return hit ? { ...r, value: hit.value, masked: false } : r;
        }),
      );
    } catch (err) {
      toastError(err, "Could not reveal secrets");
    } finally {
      setRevealing(false);
    }
  };

  const toggleReveal = async (row: EnvRow) => {
    if (row.revealed) {
      setRows((prev) => prev.map((r) => (r.id === row.id ? { ...r, revealed: false } : r)));
      return;
    }
    if (row.is_secret && row.masked) {
      await loadRevealedSecrets();
    }
    setRows((prev) => prev.map((r) => (r.id === row.id ? { ...r, revealed: true } : r)));
  };

  const save = async () => {
    setFormError(null);
    const items: EnvItemInput[] = [];
    const seen = new Set<string>();
    for (const r of dashboardRows()) {
      const key = r.key.trim();
      if (!key && !r.value) continue;
      if (!key) {
        setFormError("Every env var with a value needs a key.");
        return;
      }
      if (!/^[A-Za-z_][A-Za-z0-9_]*$/.test(key)) {
        setFormError(`"${key}" is not a valid environment variable name (letters, digits, underscore; cannot start with a digit).`);
        return;
      }
      if (seen.has(key)) {
        setFormError(`Duplicate env var key "${key}".`);
        return;
      }
      seen.add(key);
      items.push({ key, value: r.value, is_secret: r.is_secret });
    }
    setSaving(true);
    try {
      const updated = await putEnv(appId(), items);
      qc.setQueryData<EnvVar[]>(["env", appId()], updated);
      setDirty(false);
      setRows(toRows(updated));
      toast.success("Environment variables saved");
      void qc.invalidateQueries({ queryKey: ["app", appId()] });
      void qc.invalidateQueries({ queryKey: ["events", appId()] });
    } catch (err) {
      setFormError(errorMessage(err));
      toastError(err, "Could not save env vars");
    } finally {
      setSaving(false);
    }
  };

  const loadImportFile = async (file: File | null) => {
    if (!file) return;
    try {
      const text = await file.text();
      setImportText(text);
      setShowImport(true);
      setImportError(null);
    } catch (err) {
      setImportError(errorMessage(err));
    }
  };

  const runImport = async () => {
    setImportError(null);
    if (!importText().trim()) {
      setImportError("Paste .env content or choose a .env file first.");
      return;
    }
    setImporting(true);
    try {
      const updated = await importEnv(appId(), importText(), importReplace());
      qc.setQueryData<EnvVar[]>(["env", appId()], updated);
      setDirty(false);
      setRows(toRows(updated));
      setImportText("");
      setImportReplace(false);
      setShowImport(false);
      toast.success("Imported .env", "Dashboard env vars were updated. Running apps restart to apply changes.");
      void qc.invalidateQueries({ queryKey: ["app", appId()] });
      void qc.invalidateQueries({ queryKey: ["events", appId()] });
    } catch (err) {
      setImportError(errorMessage(err));
      toastError(err, "Import failed");
    } finally {
      setImporting(false);
    }
  };

  const exportEnv = async () => {
    setExporting(true);
    try {
      await downloadFile(envExportPath(appId()), `${props.app.name}.env`);
      toast.success("Exported .env file", "The download contains real secret values.");
    } catch (err) {
      toastError(err, "Export failed");
    } finally {
      setExporting(false);
    }
  };

  return (
    <Card>
      <CardHeader>
        <div class="card-title">
          <Icon name="key" size={15} />
          Environment variables
          <Show when={envQuery.data}>
            <Badge>{dashboardRows().filter((r) => r.key.trim()).length}</Badge>
          </Show>
        </div>
        <div class="flex flex-wrap items-center gap-1.5">
          <Button size="sm" variant="ghost" icon="upload" onClick={() => setShowImport((v) => !v)}>
            Import .env
          </Button>
          <Button size="sm" variant="ghost" icon="download" loading={exporting()} onClick={() => void exportEnv()}>
            Export .env
          </Button>
        </div>
      </CardHeader>
      <div class="p-4 flex flex-col gap-3">
        <div class="callout callout-info">
          <Icon name="info" size={15} class="mt-0.5 shrink-0" />
          <div class="flex flex-col gap-1">
            <span>
              A <code class="mono">.env</code> file in the data folder (<code class="mono break-all">{props.app.data_dir}/.env</code>) is loaded on every start.
              Dashboard values override it. Secret values are stored encrypted and shown masked.
            </span>
            <span>
              <Badge tone={props.app.env_file_present ? "green" : "default"}>{props.app.env_file_present ? ".env file present" : "no .env file in data folder"}</Badge>
            </span>
          </div>
        </div>

        <Show when={envQuery.isPending}>
          <div class="flex flex-col gap-2">
            <Skeleton style={{ height: "32px" }} />
            <Skeleton style={{ height: "32px" }} />
          </div>
        </Show>
        <Show when={envQuery.isError}>
          <ErrorBox message={errorMessage(envQuery.error)} onRetry={() => void envQuery.refetch()} />
        </Show>

        <Show when={envQuery.data}>
          <>
            <Show when={showImport()}>
              <div class="rounded-xl p-3 flex flex-col gap-2.5" style={{ background: "var(--bg)", border: "1px solid var(--border)" }}>
                <div class="flex flex-wrap items-center justify-between gap-2">
                  <div class="font-semibold text-[13px]">Import .env</div>
                  <div class="flex items-center gap-1.5">
                    <input
                      ref={importFileInput}
                      type="file"
                      accept=".env,text/plain"
                      class="sr-only"
                      onChange={(e) => {
                        void loadImportFile(e.currentTarget.files?.[0] ?? null);
                        e.currentTarget.value = "";
                      }}
                    />
                    <Button size="sm" variant="ghost" icon="file" onClick={() => importFileInput?.click()}>
                      Choose file
                    </Button>
                  </div>
                </div>
                <textarea
                  class="textarea mono-input"
                  rows={5}
                  placeholder={"# Paste .env contents\nDATABASE_URL=postgres://…\nAPI_KEY=secret"}
                  value={importText()}
                  onInput={(e) => setImportText(e.currentTarget.value)}
                  aria-label=".env content to import"
                />
                <div class="flex flex-wrap items-center justify-between gap-2">
                  <label class="inline-flex items-center gap-2 text-[12.5px] cursor-pointer">
                    <input type="checkbox" class="checkbox" checked={importReplace()} onChange={(e) => setImportReplace(e.currentTarget.checked)} />
                    Replace existing dashboard variables (otherwise merge)
                  </label>
                  <div class="flex items-center gap-1.5">
                    <Button size="sm" variant="ghost" onClick={() => setShowImport(false)}>
                      Cancel
                    </Button>
                    <Button size="sm" variant="primary" loading={importing()} onClick={() => void runImport()}>
                      Import
                    </Button>
                  </div>
                </div>
                <Show when={importError()}>
                  <div class="hint" style={{ color: "var(--ctp-red)" }} role="alert">
                    {importError()}
                  </div>
                </Show>
              </div>
            </Show>

            <Show when={dashboardRows().length > 0} fallback={<div class="hint">No dashboard environment variables yet. Add a row or import a .env file.</div>}>
              <div class="table-wrap">
                <table class="table">
                  <thead>
                    <tr>
                      <th>Key</th>
                      <th>Value</th>
                      <th>Secret</th>
                      <th>Source</th>
                      <th style={{ width: "44px" }}>
                        <span class="sr-only">Actions</span>
                      </th>
                    </tr>
                  </thead>
                  <tbody>
                    <Index each={dashboardRows()}>
                      {(row) => (
                        <tr>
                          <td class="min-w-[150px]">
                            <input
                              class="input mono-input"
                              style={{ height: "32px" }}
                              placeholder="KEY"
                              aria-label="Variable key"
                              value={row().key}
                              onInput={(e) => editRow(row().id, { key: e.currentTarget.value })}
                            />
                          </td>
                          <td class="min-w-[190px]">
                            <div class="flex items-center gap-1.5">
                              <input
                                class="input mono-input flex-1 min-w-0"
                                style={{ height: "32px" }}
                                type={row().is_secret && !row().masked && !row().revealed ? "password" : "text"}
                                autocomplete="off"
                                spellcheck={false}
                                placeholder="value"
                                aria-label={`Value for ${row().key || "variable"}`}
                                value={row().value}
                                onInput={(e) => editRow(row().id, { value: e.currentTarget.value })}
                              />
                              <Show when={row().is_secret}>
                                <Button
                                  size="sm"
                                  variant="ghost"
                                  icon={row().revealed ? "eye-off" : "eye"}
                                  loading={revealing() && row().masked && !row().revealed}
                                  aria-label={row().revealed ? `Hide ${row().key || "value"}` : `Reveal ${row().key || "value"}`}
                                  title={row().revealed ? "Hide value" : "Reveal value"}
                                  onClick={() => void toggleReveal(row())}
                                />
                              </Show>
                            </div>
                            <Show when={row().masked && !row().revealed}>
                              <div class="hint text-[11px] mt-0.5">Masked secret — click the eye to reveal/edit, or leave as-is to keep the stored value.</div>
                            </Show>
                            <Show when={row().is_secret && !row().masked && row().revealed}>
                              <div class="hint text-[11px] mt-0.5">Secret visible — click the eye to hide; saving stores it encrypted again.</div>
                            </Show>
                            <Show when={row().is_secret && !row().masked && !row().revealed}>
                              <div class="hint text-[11px] mt-0.5">Secret hidden — click the eye to show it.</div>
                            </Show>
                          </td>
                          <td>
                            <input
                              type="checkbox"
                              class="checkbox"
                              checked={row().is_secret}
                              aria-label={`Mark ${row().key || "variable"} as secret`}
                              onChange={(e) => editRow(row().id, { is_secret: e.currentTarget.checked })}
                            />
                          </td>
                          <td>
                            <Badge tone={row().source === "both" ? "blue" : "default"}>{row().source === "both" ? "dashboard + file" : "dashboard"}</Badge>
                          </td>
                          <td>
                            <Button
                              size="sm"
                              variant="ghost"
                              icon="trash"
                              aria-label={`Remove ${row().key || "variable"}`}
                              title="Remove row"
                              onClick={() => removeRow(row().id)}
                            />
                          </td>
                        </tr>
                      )}
                    </Index>
                  </tbody>
                </table>
              </div>
            </Show>

            <Show when={dataFileRows().length > 0}>
              <div>
                <div class="section-label mb-1.5">From data folder .env (read-only here — edit the file directly)</div>
                <div class="flex flex-col gap-1.5">
                  <For each={dataFileRows()}>
                    {(row) => (
                      <div class="flex flex-wrap items-center gap-2 text-[12.5px] rounded-lg px-2.5 py-1.5" style={{ background: "var(--surface0)", border: "1px solid var(--border)" }}>
                        <span class="mono font-semibold">{row.key}</span>
                        <span class="mono truncate flex-1 min-w-[80px]" style={{ color: "var(--text-muted)" }}>
                          {row.is_secret ? "••••••••" : row.value}
                        </span>
                        <Show when={row.is_secret}>
                          <Badge>secret</Badge>
                        </Show>
                        <Badge tone="yellow">data file</Badge>
                      </div>
                    )}
                  </For>
                </div>
              </div>
            </Show>

            <Show when={formError()}>
              <div class="callout callout-danger" role="alert">
                <Icon name="alert" size={15} class="mt-0.5 shrink-0" />
                <span>{formError()}</span>
              </div>
            </Show>

            <div class="flex flex-wrap items-center gap-2">
              <Button icon="plus" size="sm" onClick={addRow}>
                Add variable
              </Button>
              <div class="flex-1" />
              <Show when={dirty()}>
                <Badge tone="yellow">unsaved changes</Badge>
              </Show>
              <Button
                variant="primary"
                size="sm"
                loading={saving()}
                disabled={!dirty() && !formError()}
                onClick={() => void save()}
              >
                Save env vars
              </Button>
            </div>
            <p class="hint">Saving env vars restarts the app if it is running.</p>
          </>
        </Show>
      </div>
    </Card>
  );
}
