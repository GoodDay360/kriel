import { createSignal, For, Show } from "solid-js";
import { createMutation, createQuery, useQueryClient } from "@tanstack/solid-query";
import {
  createToken,
  getAudit,
  getSettingsEnv,
  getTokens,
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
  if (/DATA_DIR|ALLOWED_ROOTS|UPLOAD_SIZE|KEEP_RELEASES|METRICS_RETENTION|LOG_RETENTION|LOG_LEVEL|ENV_FILE/.test(k)) return "Storage & runtime";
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
      toast.success("Password changed", "Use the new password next time you sign in.");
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
      toast.success("API token created", "Copy it now — it is shown only once.");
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
      setFormError("Give the token a name so you can recognise it later.");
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
                Token “{c().record.name}” created — copy it now
              </div>
              <div class="flex items-start gap-1.5">
                <code class="mono text-[12px] flex-1 break-all rounded px-2 py-1.5" style={{ background: "var(--bg-crust)" }}>
                  {c().token}
                </code>
                <CopyButton value={c().token} label="Copy" />
              </div>
              <div class="hint">This secret is shown only once. Store it in your CI secret store.</div>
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
          read-only — change in backend/.env and restart Kriel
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

export function SettingsPage(): any {
  return (
    <div class="page" style={{ "max-width": "1040px" }}>
      <PageHeader
        title="Settings"
        subtitle="Appearance, account security, API tokens and read-only backend configuration."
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
