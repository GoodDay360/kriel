import { createSignal, For, Show } from "solid-js";
import { createMutation, createQuery, useQueryClient } from "@tanstack/solid-query";
import {
  checkUpdate,
  createToken,
  getAudit,
  getSettingsEnv,
  getTokens,
  getUpdateInfo,
  installUpdate,
  postPassword,
  revokeToken,
} from "../lib/endpoints";
import { errorMessage } from "../lib/api";
import type { ApiToken, ApiTokenCreated } from "../lib/types";
import { meta, sessionUser } from "../lib/session";
import { confirmDialog } from "../lib/confirm";
import { toast, toastError } from "../lib/toast";
import { PageHeader } from "../components/Layout";
import { Badge, Button, Card, CardHeader, CopyButton, EmptyState, ErrorBox, Field, Skeleton } from "../components/ui";
import { Icon } from "../components/icons";
import { ThemePicker } from "../components/ThemePicker";
import { formatDateTime, timeAgo } from "../lib/format";

function groupForEnvKey(key: string): string {
  const k = key.replace(/^KRIEL_/, "");
  if (/ADDR|PORT|CORS|SERVE_FRONTEND|COOKIE/.test(k)) return "Network & dashboard";
  if (/DATA_DIR|ALLOWED_ROOTS|UPLOAD_SIZE|KEEP_RELEASES|METRICS_RETENTION|LOG_RETENTION|LOG_LEVEL|AUTO_UPDATE|UPDATE_INTERVAL|ENV_FILE/.test(k)) return "Storage & runtime";
  if (/SECRET_KEY|ADMIN/.test(k)) return "Security & admin";
  return "Other";
}

function AccountCard(): any {
  const [current, setCurrent] = createSignal("");
  const [next, setNext] = createSignal("");
  const [confirm, setConfirm] = createSignal("");
  const [error, setError] = createSignal<string | null>(null);

  const mut = createMutation(() => ({
    mutationFn: () => postPassword(current(), next()),
    onSuccess: () => {
      setCurrent("");
      setNext("");
      setConfirm("");
      setError(null);
      toast.success("Password changed", "Sign in with the new password next time.");
    },
    onError: (err) => {
      setError(errorMessage(err));
      toastError(err, "Could not change password");
    },
  }));

  const submit = (e: Event) => {
    e.preventDefault();
    setError(null);
    if (!current() || !next()) {
      setError("Fill in your current and new password.");
      return;
    }
    if (next().length < 8) {
      setError("New password must be at least 8 characters.");
      return;
    }
    if (next() !== confirm()) {
      setError("New passwords do not match.");
      return;
    }
    mut.mutate();
  };

  return (
    <Card>
      <CardHeader>
        <div class="card-title">
          <Icon name="user" size={15} />
          Account
        </div>
        <Badge tone="accent">{sessionUser()?.username}</Badge>
      </CardHeader>
      <div class="p-4">
        <form onSubmit={submit} class="flex flex-col gap-3" novalidate>
          <div class="text-[13px]">
            Signed in as <span class="mono font-semibold">{sessionUser()?.username}</span>
          </div>
          <div class="grid grid-cols-1 md:grid-cols-3 gap-3">
            <Field label="Current password" for="pw-current">
              <input
                id="pw-current"
                type="password"
                class="input"
                autocomplete="current-password"
                value={current()}
                onInput={(e) => setCurrent(e.currentTarget.value)}
              />
            </Field>
            <Field label="New password" for="pw-new" hint="At least 8 characters.">
              <input
                id="pw-new"
                type="password"
                class="input"
                autocomplete="new-password"
                value={next()}
                onInput={(e) => setNext(e.currentTarget.value)}
              />
            </Field>
            <Field label="Confirm new password" for="pw-confirm">
              <input
                id="pw-confirm"
                type="password"
                class="input"
                autocomplete="new-password"
                value={confirm()}
                onInput={(e) => setConfirm(e.currentTarget.value)}
              />
            </Field>
          </div>
          <Show when={error()}>
            <div class="callout callout-danger" role="alert">
              <Icon name="alert" size={15} class="mt-0.5 shrink-0" />
              <span>{error()}</span>
            </div>
          </Show>
          <div class="flex justify-end">
            <Button type="submit" variant="primary" loading={mut.isPending} disabled={mut.isPending}>
              Change password
            </Button>
          </div>
        </form>
      </div>
    </Card>
  );
}

function TokensCard(): any {
  const qc = useQueryClient();
  const tokensQ = createQuery(() => ({
    queryKey: ["tokens"],
    queryFn: getTokens,
  }));
  const [name, setName] = createSignal("");
  const [created, setCreated] = createSignal<ApiTokenCreated | null>(null);
  const [formError, setFormError] = createSignal<string | null>(null);

  const createMut = createMutation(() => ({
    mutationFn: () => createToken(name().trim(), ["deploy"]),
    onSuccess: (res) => {
      setCreated(res);
      setName("");
      setFormError(null);
      toast.success("API token created", "Copy it now. It is shown only once.");
      void qc.invalidateQueries({ queryKey: ["tokens"] });
    },
    onError: (err) => {
      setFormError(errorMessage(err));
      toastError(err, "Could not create token");
    },
  }));

  const revokeMut = createMutation(() => ({
    mutationFn: (id: string) => revokeToken(id),
    onSuccess: () => {
      toast.success("Token revoked");
      void qc.invalidateQueries({ queryKey: ["tokens"] });
    },
    onError: (err) => toastError(err, "Could not revoke token"),
  }));

  const create = (e: Event) => {
    e.preventDefault();
    if (!name().trim()) {
      setFormError("Enter a name for the token.");
      return;
    }
    createMut.mutate();
  };

  const askRevoke = async (t: ApiToken) => {
    const ok = await confirmDialog({
      title: `Revoke token "${t.name}"?`,
      description: `Any automation using ${t.token_prefix}… will immediately lose access. This cannot be undone.`,
      confirmLabel: "Revoke token",
      danger: true,
    });
    if (ok) revokeMut.mutate(t.id);
  };

  const tokens = () => tokensQ.data ?? [];

  return (
    <Card>
      <CardHeader>
        <div class="card-title">
          <Icon name="key" size={15} />
          API tokens
          <Show when={tokensQ.data}>
            <Badge>{tokens().length}</Badge>
          </Show>
        </div>
      </CardHeader>
      <div class="p-4 flex flex-col gap-3.5">
        <p class="hint">
          Tokens authenticate CI pipelines and scripts with the <code class="mono">deploy</code> scope (upload, deploy, rollback and read apps). Send them as{" "}
          <code class="mono">Authorization: Bearer kriel_…</code>.
        </p>

        <Show when={created()}>
          {(c) => (
            <div class="callout callout-success flex-col gap-2">
              <div class="flex items-center gap-2 font-semibold">
                <Icon name="check" size={15} />
                Token “{c().record.name}” created. Copy it now.
              </div>
              <div class="flex items-start gap-1.5">
                <code class="mono text-[12px] flex-1 break-all rounded px-2 py-1.5" style={{ background: "var(--bg-crust)" }}>
                  {c().token}
                </code>
                <CopyButton value={c().token} label="Copy" />
              </div>
              <div class="hint">This secret is shown only once.</div>
              <div>
                <Button size="sm" variant="ghost" onClick={() => setCreated(null)}>
                  Dismiss
                </Button>
              </div>
            </div>
          )}
        </Show>

        <form onSubmit={create} class="flex flex-wrap items-end gap-2.5">
          <Field label="New token name" for="token-name" class="flex-1 min-w-[200px]">
            <input
              id="token-name"
              class="input"
              placeholder="ci-deploy"
              value={name()}
              onInput={(e) => setName(e.currentTarget.value)}
              maxlength="64"
            />
          </Field>
          <div class="field">
            <span class="label">Scopes</span>
            <span class="inline-flex items-center gap-1.5 h-9 px-2.5 rounded-lg" style={{ border: "1px solid var(--border)", background: "var(--bg)" }}>
              <Badge tone="accent">deploy</Badge>
            </span>
          </div>
          <Button type="submit" variant="primary" icon="plus" loading={createMut.isPending} disabled={createMut.isPending}>
            Create token
          </Button>
        </form>
        <Show when={formError()}>
          <div class="hint" style={{ color: "var(--ctp-red)" }} role="alert">
            {formError()}
          </div>
        </Show>

        <Show when={tokensQ.isPending}>
          <div class="flex flex-col gap-2">
            <Skeleton style={{ height: "34px" }} />
            <Skeleton style={{ height: "34px" }} />
          </div>
        </Show>
        <Show when={tokensQ.isError}>
          <ErrorBox message={errorMessage(tokensQ.error)} onRetry={() => void tokensQ.refetch()} />
        </Show>
        <Show when={tokensQ.data && tokens().length === 0}>
          <div class="hint">No API tokens yet.</div>
        </Show>
        <Show when={tokens().length > 0}>
          <div class="table-wrap">
            <table class="table">
              <thead>
                <tr>
                  <th>Name</th>
                  <th>Prefix</th>
                  <th>Scopes</th>
                  <th>Created</th>
                  <th>Last used</th>
                  <th>Actions</th>
                </tr>
              </thead>
              <tbody>
                <For each={tokens()}>
                  {(t) => (
                    <tr>
                      <td class="font-medium">{t.name}</td>
                      <td class="mono text-[12px]">{t.token_prefix}…</td>
                      <td>
                        <span class="flex flex-wrap gap-1">
                          <For each={t.scopes}>{(s) => <Badge tone="accent">{s}</Badge>}</For>
                        </span>
                      </td>
                      <td class="text-[12.5px] whitespace-nowrap">
                        {formatDateTime(t.created_at)}
                        <div class="hint">{timeAgo(t.created_at)}</div>
                      </td>
                      <td class="text-[12.5px] whitespace-nowrap">
                        {t.last_used_at ? (
                          <>
                            {formatDateTime(t.last_used_at)}
                            <div class="hint">{timeAgo(t.last_used_at)}</div>
                          </>
                        ) : (
                          <span class="hint">never</span>
                        )}
                      </td>
                      <td>
                        <Button size="sm" variant="danger" icon="trash" onClick={() => void askRevoke(t)}>
                          Revoke
                        </Button>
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
  );
}

function BackendConfigCard(): any {
  const envQ = createQuery(() => ({
    queryKey: ["settings-env"],
    queryFn: getSettingsEnv,
  }));

  const groups = () => {
    const data = envQ.data;
    if (!data) return [];
    const map = new Map<string, typeof data.values>();
    for (const v of data.values) {
      const g = groupForEnvKey(v.key);
      if (!map.has(g)) map.set(g, []);
      map.get(g)!.push(v);
    }
    return [...map.entries()];
  };

  return (
    <Card>
      <CardHeader>
        <div class="card-title">
          <Icon name="lock" size={15} />
          Backend configuration
        </div>
        <Badge tone="yellow" title="Kriel never writes backend/.env from the dashboard">
          read-only: change in backend/.env and restart Kriel
        </Badge>
      </CardHeader>
      <div class="p-4 flex flex-col gap-3.5">
        <div class="flex flex-wrap items-center gap-2">
          <span class="hint">Env file:</span>
          <code class="mono text-[12px] rounded px-2 py-1" style={{ background: "var(--bg-crust)", border: "1px solid var(--border)" }}>
            {envQ.data?.env_file_path ?? meta()?.env_file_path ?? "backend/.env"}
          </code>
          <CopyButton
            value={envQ.data?.env_file_path ?? meta()?.env_file_path ?? "backend/.env"}
            size="sm"
            label="Copy path"
          />
        </div>
        <Show when={envQ.data?.restart_note}>
          <div class="callout callout-info">
            <Icon name="info" size={15} class="mt-0.5 shrink-0" />
            <span>{envQ.data!.restart_note}</span>
          </div>
        </Show>

        <Show when={envQ.isPending}>
          <div class="flex flex-col gap-2">
            <Skeleton style={{ height: "34px" }} />
            <Skeleton style={{ height: "34px" }} />
            <Skeleton style={{ height: "34px" }} />
          </div>
        </Show>
        <Show when={envQ.isError}>
          <ErrorBox message={errorMessage(envQ.error)} onRetry={() => void envQ.refetch()} />
        </Show>
        <Show when={envQ.data && groups().length === 0}>
          <EmptyState icon="lock" title="No backend settings reported" description="The backend returned an empty settings list." />
        </Show>

        <For each={groups()}>
          {([group, values]) => (
            <div>
              <div class="section-label mb-1.5">{group}</div>
              <div class="table-wrap">
                <table class="table">
                  <thead>
                    <tr>
                      <th style={{ width: "28%" }}>Key</th>
                      <th style={{ width: "24%" }}>Value</th>
                      <th>Description</th>
                    </tr>
                  </thead>
                  <tbody>
                    <For each={values}>
                      {(v) => (
                        <tr>
                          <td class="mono text-[12px] break-all">{v.key}</td>
                          <td class="mono text-[12px] break-all">
                            <Show when={v.value !== ""} fallback={<span class="hint">(unset)</span>}>
                              {v.value}
                            </Show>
                            <Show when={v.secret}>
                              {" "}
                              <Badge tone="yellow">secret</Badge>
                            </Show>
                          </td>
                          <td class="text-[12.5px]">{v.description}</td>
                        </tr>
                      )}
                    </For>
                  </tbody>
                </table>
              </div>
            </div>
          )}
        </For>
      </div>
    </Card>
  );
}

function FirewallCard(): any {
  const fw = () => meta()?.firewall;
  return (
    <Card>
      <CardHeader>
        <div class="card-title">
          <Icon name="shield" size={15} />
          Firewall setup
        </div>
        <Badge>{meta()?.features.platform ?? "—"} / {meta()?.features.arch ?? "—"}</Badge>
      </CardHeader>
      <div class="p-4 flex flex-col gap-3.5">
        <Show when={fw()}>
          {(f) => (
            <>
              <div>
                <div class="label">Open the public port range</div>
                <div class="flex items-start gap-1.5">
                  <pre class="code-block flex-1">{f().public_range_command}</pre>
                  <CopyButton value={f().public_range_command} size="sm" />
                </div>
              </div>
              <Show when={f().other_commands.length > 0}>
                <div class="flex flex-col gap-2.5">
                  <For each={f().other_commands}>
                    {(cmd) => (
                      <div>
                        <div class="label">{cmd.name}</div>
                        <div class="flex items-start gap-1.5">
                          <pre class="code-block flex-1">{cmd.command}</pre>
                          <CopyButton value={cmd.command} size="sm" />
                        </div>
                      </div>
                    )}
                  </For>
                </div>
              </Show>
              <Show when={f().dashboard_note}>
                <div class="callout callout-info">
                  <Icon name="info" size={15} class="mt-0.5 shrink-0" />
                  <span>{f().dashboard_note}</span>
                </div>
              </Show>
            </>
          )}
        </Show>
        <p class="hint">
          Apps with a public port outside the configured range show a specific firewall command on their card and overview tab.
        </p>
      </div>
    </Card>
  );
}

function AuditCard(): any {
  const auditQ = createQuery(() => ({
    queryKey: ["audit"],
    queryFn: () => getAudit(50),
    refetchInterval: 15000,
  }));
  const entries = () => auditQ.data ?? [];
  return (
    <Card>
      <CardHeader>
        <div class="card-title">
          <Icon name="history" size={15} />
          Recent audit log
          <Show when={auditQ.data}>
            <Badge>{entries().length}</Badge>
          </Show>
        </div>
        <Button size="sm" variant="ghost" icon="refresh" loading={auditQ.isFetching} onClick={() => void auditQ.refetch()} title="Refresh audit log" />
      </CardHeader>
      <div class="p-3">
        <Show when={auditQ.isPending}>
          <div class="flex flex-col gap-2 p-1">
            <Skeleton style={{ height: "32px" }} />
            <Skeleton style={{ height: "32px" }} />
            <Skeleton style={{ height: "32px" }} />
          </div>
        </Show>
        <Show when={auditQ.isError}>
          <ErrorBox message={errorMessage(auditQ.error)} onRetry={() => void auditQ.refetch()} />
        </Show>
        <Show when={auditQ.data && entries().length === 0}>
          <EmptyState icon="history" title="No audit entries yet" description="Logins, deploys, settings changes and token operations are recorded here." />
        </Show>
        <Show when={entries().length > 0}>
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
                <For each={entries()}>
                  {(e) => (
                    <tr>
                      <td class="whitespace-nowrap text-[12.5px]">
                        {formatDateTime(e.at)}
                        <div class="hint">{timeAgo(e.at)}</div>
                      </td>
                      <td class="mono text-[12px]">{e.actor}</td>
                      <td>
                        <Badge>{e.action}</Badge>
                      </td>
                      <td class="mono text-[11.5px] break-all">{e.target}</td>
                      <td class="text-[12.5px] break-words">{e.detail}</td>
                    </tr>
                  )}
                </For>
              </tbody>
            </table>
          </div>
        </Show>
      </div>
    </Card>
  );
}

function UpdateCard(): any {
  const qc = useQueryClient();
  const updateQ = createQuery(() => ({
    queryKey: ["update"],
    queryFn: getUpdateInfo,
  }));
  const info = () => updateQ.data;
  const tone = () => {
    const d = info();
    if (!d) return "default" as const;
    if (d.error) return "red" as const;
    if (d.update_available) return "yellow" as const;
    return "green" as const;
  };
  const modeLabel = () => {
    const mode = info()?.auto_update ?? "check";
    if (mode === "apply") return "Auto apply";
    if (mode === "off") return "Automatic checks off";
    return "Check only";
  };
  const sizeLabel = (bytes: number | null) =>
    bytes ? `${(bytes / (1024 * 1024)).toFixed(1)} MB` : null;
  const notes = () => (info()?.release_notes ?? "").trim();

  const checkMut = createMutation(() => ({
    mutationFn: checkUpdate,
    onSuccess: (res) => {
      qc.setQueryData(["update"], res);
      if (res.error) toast.error("Could not check for updates", res.error);
      else if (res.update_available) toast.info(`Kriel ${res.latest_version} is available`, "Install it from the Kriel updates card.");
      else toast.success("Kriel is up to date");
    },
    onError: (err) => toastError(err, "Could not check for updates"),
  }));

  const installMut = createMutation(() => ({
    mutationFn: installUpdate,
    onSuccess: (res) => {
      toast.success("Update installed", res.message);
      window.setTimeout(() => window.location.reload(), 5000);
    },
    onError: (err) => toastError(err, "Could not install update"),
  }));

  const confirmInstall = async () => {
    const d = info();
    if (!d?.latest_version) return;
    const ok = await confirmDialog({
      title: `Install Kriel ${d.latest_version}?`,
      description:
        "Kriel will download the release, verify its SHA-256 checksum, replace its binary and restart. Running apps and game servers stop briefly during the restart.",
      confirmLabel: "Install and restart",
      danger: true,
    });
    if (ok) installMut.mutate();
  };

  return (
    <Card>
      <CardHeader>
        <div class="card-title">
          <Icon name="refresh" size={15} /> Kriel updates
          <Show when={info()}>
            {(d) => (
              <Badge tone={tone()}>
                {d().error ? "Check failed" : d().update_available ? "Update available" : "Up to date"}
              </Badge>
            )}
          </Show>
        </div>
        <Button
          size="sm"
          variant="ghost"
          icon="refresh"
          loading={checkMut.isPending || updateQ.isFetching}
          disabled={checkMut.isPending || !!info()?.installing}
          onClick={() => checkMut.mutate()}
          title="Check GitHub for a newer release"
        >
          Check now
        </Button>
      </CardHeader>
      <div class="p-4 flex flex-col gap-3.5">
        <Show when={updateQ.isPending}>
          <div class="flex flex-col gap-2">
            <Skeleton style={{ height: "28px" }} />
            <Skeleton style={{ height: "44px" }} />
          </div>
        </Show>
        <Show when={updateQ.isError}>
          <ErrorBox message={errorMessage(updateQ.error)} onRetry={() => void updateQ.refetch()} />
        </Show>
        <Show when={info()}>
          {(d) => (
            <>
              <div class="flex flex-wrap items-center gap-x-4 gap-y-2 text-[13px]">
                <span>
                  Running <span class="mono font-semibold">v{d().current_version}</span>
                </span>
                <Show when={d().latest_version}>
                  <span>
                    Latest published <span class="mono font-semibold">v{d().latest_version}</span>
                  </span>
                </Show>
                <Badge>{modeLabel()}</Badge>
              </div>

              <Show when={d().error}>
                <div class="callout callout-warn">
                  <Icon name="alert" size={15} class="mt-0.5 shrink-0" />
                  <span>Could not check GitHub releases: {d().error}</span>
                </div>
              </Show>

              <Show when={!d().error && d().update_available}>
                <div class="callout callout-info">
                  <Icon name="download" size={15} class="mt-0.5 shrink-0" />
                  <div class="flex flex-col gap-1.5 min-w-0">
                    <div>
                      <span class="font-semibold">Kriel v{d().latest_version} is available.</span>
                      <Show when={d().asset_name}>
                        {(asset) => (
                          <span>
                            {" "}
                            Asset <span class="mono">{asset()}</span>
                            {d().asset_size ? ` (${sizeLabel(d().asset_size)})` : ""}.
                          </span>
                        )}
                      </Show>
                    </div>
                    <Show
                      when={d().can_install && !d().install_note}
                      fallback={
                        <div class="hint">{d().install_note ?? "Automatic install is not available for this platform."}</div>
                      }
                    >
                      <div class="hint">
                        Kriel will download the release, verify its SHA-256 checksum, replace its binary and restart. Running apps and
                        game servers stop briefly during the restart.
                      </div>
                    </Show>
                  </div>
                </div>
              </Show>

              <Show when={!d().error && !d().update_available && d().latest_version}>
                <div class="hint">No newer published release found.</div>
              </Show>

              <Show when={notes()}>
                <div>
                  <div class="section-label mb-1.5">Release notes</div>
                  <div
                    class="rounded-xl p-3 text-[12.5px] whitespace-pre-wrap break-words"
                    style={{
                      background: "var(--bg)",
                      border: "1px solid var(--border)",
                      "max-height": "180px",
                      "overflow-y": "auto",
                    }}
                  >
                    {notes()}
                  </div>
                </div>
              </Show>

              <div class="flex flex-wrap items-center justify-between gap-2">
                <span class="hint text-[11.5px]">
                  Checked {timeAgo(d().checked_at)}. Configure with <code class="mono">KRIEL_AUTO_UPDATE</code> and{" "}
                  <code class="mono">KRIEL_UPDATE_INTERVAL</code>.
                </span>
                <div class="flex items-center gap-2">
                  <Show when={d().release_url}>
                    <a href={d().release_url!} target="_blank" rel="noopener noreferrer" class="btn-link text-[12.5px]">
                      View release
                    </a>
                  </Show>
                  <Show when={d().update_available && d().can_install}>
                    <Button
                      variant="primary"
                      icon="download"
                      loading={installMut.isPending || d().installing}
                      disabled={installMut.isPending || d().installing}
                      onClick={() => void confirmInstall()}
                    >
                      Install update
                    </Button>
                  </Show>
                </div>
              </div>
            </>
          )}
        </Show>
      </div>
    </Card>
  );
}

export function SettingsPage(): any {
  return (
    <div class="page" style={{ "max-width": "1040px" }}>
      <PageHeader
        title="Settings"
        subtitle="Appearance, account security, updates, API tokens and read-only backend configuration."
      />
      <div class="flex flex-col gap-3.5">
        <Card>
          <CardHeader>
            <div class="card-title">
              <Icon name="palette" size={15} />
              Appearance
            </div>
            <span class="hint text-[11.5px]">Catppuccin · saved on this device</span>
          </CardHeader>
          <div class="p-4">
            <ThemePicker />
          </div>
        </Card>

        <AccountCard />
        <UpdateCard />
        <TokensCard />
        <BackendConfigCard />
        <FirewallCard />
        <AuditCard />

        <div class="flex items-center justify-center gap-2 pt-2 text-[11.5px] hint">
          <span class="mono">Kriel v{meta()?.version ?? "?"}</span>
          <span>·</span>
          <span>{meta()?.features.platform}/{meta()?.features.arch}</span>
        </div>
      </div>
    </div>
  );
}
