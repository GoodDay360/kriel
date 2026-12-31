import { createSignal, For, onCleanup, Show } from "solid-js";
import { createMutation, createQuery, useQueryClient } from "@tanstack/solid-query";
import { createGame, getEasyHorizonVersions, getGameMeta, getMcVersions } from "../lib/endpoints";
import { errorMessage } from "../lib/api";
import { navigate } from "../lib/location";
import { toast, toastError } from "../lib/toast";
import { Link } from "../components/Link";
import { PageHeader } from "../components/Layout";
import { Icon } from "../components/icons";
import { Button, Card, Field } from "../components/ui";
import { isValidAppName, publicPortWarning, validPort } from "../lib/format";
import { meta } from "../lib/session";

export function GameInstallPage(props: { game?: string; loader?: string }): any {
  const qc = useQueryClient();
  const software = () => (props.loader || "fabric").toLowerCase();
  const isEasyHorizon = () => software() === "easy-horizon";
  const metaQ = createQuery(() => ({ queryKey: ["game-meta"], queryFn: getGameMeta }));
  const versionsQ = createQuery(() => ({
    queryKey: ["mc-versions"],
    queryFn: getMcVersions,
    staleTime: 3600000,
    enabled: !isEasyHorizon(),
  }));
  const easyVersionsQ = createQuery(() => ({
    queryKey: ["easy-horizon-versions"],
    queryFn: () => getEasyHorizonVersions(false),
    staleTime: 18_000_000,
    enabled: isEasyHorizon(),
  }));
  const refreshEasyVersionsMut = createMutation(() => ({
    mutationFn: () => getEasyHorizonVersions(true),
    onSuccess: (data) => {
      qc.setQueryData(["easy-horizon-versions"], data);
      toast.success("Easy Horizon versions refreshed", "Fetched the latest releases from GitHub.");
    },
    onError: (err) => toastError(err, "Could not refresh Easy Horizon versions"),
  }));

  const [name, setName] = createSignal("");
  const [root, setRoot] = createSignal("");
  const [rootOpen, setRootOpen] = createSignal(false);
  const [rootFilter, setRootFilter] = createSignal("");
  let rootBlurTimer: number | undefined;
  onCleanup(() => {
    if (rootBlurTimer) window.clearTimeout(rootBlurTimer);
  });
  const [mcVersion, setMcVersion] = createSignal("");
  const [memory, setMemory] = createSignal("2048");
  const [port, setPort] = createSignal("");
  const [motd, setMotd] = createSignal("A Minecraft Server");
  const [eula, setEula] = createSignal(false);
  const [touched, setTouched] = createSignal(false);
  const [submitting, setSubmitting] = createSignal(false);
  const [error, setError] = createSignal<string | null>(null);

  const roots = () => metaQ.data?.roots ?? [];
  const effectiveRoot = () => root() || metaQ.data?.default_root || roots()[0] || "";
  const filteredRoots = () => {
    const f = rootFilter().trim().toLowerCase();
    return roots().filter((r) => !f || r.toLowerCase().includes(f));
  };
  const chooseRoot = (r: string) => {
    setRoot(r);
    setRootOpen(false);
    setRootFilter("");
  };
  const versions = () => versionsQ.data?.versions ?? [];
  const easyVersions = () => easyVersionsQ.data?.versions ?? [];
  const versionList = () => (isEasyHorizon() ? easyVersions() : versions());
  const versionsLoading = () => (isEasyHorizon() ? easyVersionsQ.isPending : versionsQ.isPending);
  const versionsErrored = () => (isEasyHorizon() ? easyVersionsQ.isError : versionsQ.isError);
  const versionsError = () => (isEasyHorizon() ? easyVersionsQ.error : versionsQ.error);
  const effectiveVersion = () =>
    mcVersion() ||
    (isEasyHorizon() ? easyVersionsQ.data?.recommended : versionsQ.data?.recommended) ||
    versionList()[0]?.version ||
    "";
  const selectedVersion = () => versions().find((v) => v.version === effectiveVersion());
  const portRange = () => meta()?.defaults.public_port_range ?? [1, 65535] as [number, number];

  const errors = () => {
    const e: Record<string, string> = {};
    const n = name().trim();
    if (!n) e.name = "Give the server a name.";
    else if (!isValidAppName(n)) e.name = "Use letters, digits, dots, dashes or underscores (max 64 chars, starting with a letter/digit).";
    if (!effectiveRoot()) e.root = "No server root folder is available.";
    if (!effectiveVersion()) e.version = "Choose a Minecraft version.";
    const m = Number(memory());
    if (!Number.isInteger(m) || m < 256 || m > 262144) e.memory = "Memory must be 256–262144 MB.";
    if (port().trim() && !validPort(Number(port()))) e.port = "Port must be 1–65535, or blank to auto-assign.";
    if (!eula()) e.eula = "You must accept the Minecraft EULA to continue.";
    return e;
  };

  const submit = async () => {
    setTouched(true);
    if (Object.keys(errors()).length > 0 || submitting()) return;
    setSubmitting(true);
    setError(null);
    try {
      const created = await createGame({
        game: props.game ?? "minecraft",
        loader: software(),
        name: name().trim(),
        root: effectiveRoot(),
        mc_version: effectiveVersion(),
        memory_mb: isEasyHorizon() ? undefined : Number(memory()),
        public_port: port().trim() ? Number(port()) : undefined,
        accept_eula: eula(),
        motd: motd().trim() || undefined,
      });
      void qc.invalidateQueries({ queryKey: ["games"] });
      toast.success(
        isEasyHorizon() ? `Installing Easy Horizon for Minecraft ${created.mc_version}` : `Installing Minecraft ${created.mc_version}`,
        isEasyHorizon()
          ? "Downloading the Easy Horizon release and preparing the server files. Progress shows on the server page."
          : "Setting up Java, Fabric and the server files. Progress shows on the server page.",
      );
      navigate(`/games/${encodeURIComponent(created.id)}`);
    } catch (err) {
      setError(errorMessage(err));
      toastError(err, "Could not create game server");
    } finally {
      setSubmitting(false);
    }
  };

  const previewDir = () => {
    const r = effectiveRoot().replace(/\/+$/, "");
    const n = name().trim();
    return r && n ? `${r}/${n}` : r ? `${r}/<server-name>` : "—";
  };

  const portWarn = () => (port().trim() ? publicPortWarning(Number(port()), portRange()) : null);

  return (
    <div class="page" style={{ "max-width": "980px" }}>
      <PageHeader
        eyebrow={
          <Link href={`/games/new/${encodeURIComponent(props.game ?? "minecraft")}`} class="inline-flex items-center gap-1.5 text-[12.5px]" style={{ color: "var(--text-muted)" }}>
            <Icon name="arrow-left" size={13} /> Server software
          </Link>
        }
        title={`Install ${isEasyHorizon() ? "Easy Horizon" : "Minecraft Fabric"}`}
        subtitle={
          isEasyHorizon()
            ? `Minecraft ${effectiveVersion() || "version"} with the Rust-based Easy Horizon server. Works on armv7 Linux only right now.`
            : "Pick a Minecraft version. Kriel installs Java, Fabric and the server files, then starts the server."
        }
      />

      <Show when={metaQ.isError || versionsErrored()}>
        <div class="callout callout-danger mb-3" role="alert">
          <Icon name="alert" size={15} class="mt-0.5 shrink-0" />
          <div class="flex flex-col gap-1">
            <span>{errorMessage(metaQ.error ?? versionsError())}</span>
            <button
              type="button"
              class="btn-link text-left text-[12.5px]"
              onClick={() => {
                void metaQ.refetch();
                if (isEasyHorizon()) void easyVersionsQ.refetch();
                else void versionsQ.refetch();
              }}
            >
              Try again
            </button>
          </div>
        </div>
      </Show>

      <Card>
        <div class="p-4 flex flex-col gap-4">
          <div class="grid grid-cols-1 md:grid-cols-2 gap-3.5">
            <Field label="Server name" for="g-name" required error={touched() ? errors().name ?? null : null} hint="Also used as the folder name inside the server root.">
              <input
                id="g-name"
                class="input"
                placeholder="survival"
                value={name()}
                onInput={(e) => setName(e.currentTarget.value)}
              />
            </Field>
            <Show
              when={!isEasyHorizon()}
              fallback={
                <Field
                  label="Minecraft version"
                  for="g-version"
                  required
                  error={touched() ? errors().version ?? null : null}
                  hint="Minecraft versions with a published Easy Horizon Server release. Cached for 5 hours."
                >
                  <div class="flex gap-2">
                    <select
                      id="g-version"
                      class="select flex-1 min-w-0"
                      value={effectiveVersion()}
                      disabled={easyVersionsQ.isPending || easyVersions().length === 0}
                      onChange={(e) => setMcVersion(e.currentTarget.value)}
                    >
                      <Show when={easyVersions().length === 0}>
                        <option value="">{easyVersionsQ.isPending ? "Loading versions…" : "No versions available"}</option>
                      </Show>
                      {easyVersions().map((v) => (
                        <option value={v.version}>
                          {v.version} · {v.latest_release}
                          {v.version === easyVersionsQ.data?.recommended ? " (latest)" : ""}
                        </option>
                      ))}
                    </select>
                    <Button
                      variant="ghost"
                      icon="refresh"
                      loading={refreshEasyVersionsMut.isPending}
                      disabled={refreshEasyVersionsMut.isPending}
                      onClick={() => refreshEasyVersionsMut.mutate()}
                      title="Fetch the latest Easy Horizon releases from GitHub and refresh the cache"
                    />
                  </div>
                </Field>
              }
            >
              <Field label="Minecraft version" for="g-version" required error={touched() ? errors().version ?? null : null} hint="Fabric-supported versions from Fabric meta.">
                <select
                  id="g-version"
                  class="select"
                  value={effectiveVersion()}
                  disabled={versionsQ.isPending || versions().length === 0}
                  onChange={(e) => setMcVersion(e.currentTarget.value)}
                >
                  <Show when={versions().length === 0}>
                    <option value="">{versionsQ.isPending ? "Loading versions…" : "No versions available"}</option>
                  </Show>
                  {versions().map((v) => (
                    <option value={v.version}>
                      {v.version} · Java {v.java_major}{v.version === versionsQ.data?.recommended ? " (latest)" : ""}
                    </option>
                  ))}
                </select>
              </Field>
            </Show>
            <Field label="Server root" for="g-root" required error={touched() ? errors().root ?? null : null} hint="Search and pick an allowed root. Roots come from KRIEL_ALLOWED_ROOTS, or KRIEL_DATA_DIR/game-servers when that is not set.">
              <div class="relative">
                <input
                  id="g-root"
                  class="input mono-input pr-9"
                  role="combobox"
                  aria-expanded={rootOpen()}
                  aria-controls="g-root-listbox"
                  aria-autocomplete="list"
                  autocomplete="off"
                  spellcheck={false}
                  placeholder={effectiveRoot() || "Search roots…"}
                  value={rootOpen() ? rootFilter() : effectiveRoot()}
                  disabled={metaQ.isPending || roots().length === 0}
                  onFocus={() => {
                    if (rootBlurTimer) window.clearTimeout(rootBlurTimer);
                    setRootFilter("");
                    setRootOpen(true);
                  }}
                  onInput={(e) => {
                    setRootFilter(e.currentTarget.value);
                    setRootOpen(true);
                  }}
                  onBlur={() => {
                    if (rootBlurTimer) window.clearTimeout(rootBlurTimer);
                    rootBlurTimer = window.setTimeout(() => {
                      setRootOpen(false);
                      setRootFilter("");
                    }, 120);
                  }}
                  onKeyDown={(e) => {
                    if (e.key === "Escape") {
                      setRootOpen(false);
                      setRootFilter("");
                      e.currentTarget.blur();
                    } else if (e.key === "Enter" && rootOpen()) {
                      const hit = filteredRoots()[0];
                      if (hit) {
                        e.preventDefault();
                        chooseRoot(hit);
                      }
                    } else if (e.key === "ArrowDown") {
                      e.preventDefault();
                      setRootOpen(true);
                    }
                  }}
                />
                <button
                  type="button"
                  tabindex="-1"
                  class="absolute right-2 top-1/2 -translate-y-1/2 grid place-items-center w-6 h-6 rounded"
                  style={{ color: "var(--text-faint)" }}
                  aria-label="Toggle server roots"
                  onMouseDown={(e) => e.preventDefault()}
                  onClick={() => {
                    if (rootBlurTimer) window.clearTimeout(rootBlurTimer);
                    if (rootOpen()) {
                      setRootOpen(false);
                    } else {
                      setRootFilter("");
                      setRootOpen(true);
                    }
                  }}
                >
                  <Icon name={rootOpen() ? "chevron-down" : "chevron-down"} size={14} />
                </button>
                <Show when={rootOpen()}>
                  <div
                    id="g-root-listbox"
                    role="listbox"
                    class="absolute left-0 right-0 mt-1 rounded-xl p-1 overflow-y-auto"
                    style={{
                      top: "100%",
                      "z-index": 60,
                      "max-height": "220px",
                      background: "var(--surface0)",
                      border: "1px solid var(--border)",
                      "box-shadow": "0 10px 30px rgba(0, 0, 0, 0.35)",
                    }}
                    onMouseDown={(e) => e.preventDefault()}
                  >
                    <Show when={filteredRoots().length > 0} fallback={<div class="hint px-2.5 py-2 text-[12px]">No allowed roots match “{rootFilter()}”.</div>}>
                      <For each={filteredRoots()}>
                        {(r) => (
                          <button
                            type="button"
                            role="option"
                            aria-selected={r === effectiveRoot()}
                            class="w-full text-left flex items-center gap-2 px-2.5 py-2 rounded-lg mono text-[12px]"
                            style={{
                              background: r === effectiveRoot() ? "var(--accent-softer)" : "transparent",
                              color: r === effectiveRoot() ? "var(--accent)" : "var(--text)",
                            }}
                            onClick={() => chooseRoot(r)}
                          >
                            <Icon name={r === effectiveRoot() ? "check" : "folder"} size={13} />
                            <span class="min-w-0 break-all">{r}</span>
                          </button>
                        )}
                      </For>
                    </Show>
                  </div>
                </Show>
              </div>
            </Field>
            <Show when={!isEasyHorizon()}>
              <Field label="Memory (MB)" for="g-memory" required error={touched() ? errors().memory ?? null : null} hint="JVM max heap (-Xmx).">
                <input
                  id="g-memory"
                  class="input mono-input"
                  type="number"
                  min="256"
                  step="256"
                  value={memory()}
                  onInput={(e) => setMemory(e.currentTarget.value)}
                />
              </Field>
            </Show>
            <Field label="Public port" for="g-port" error={touched() ? errors().port ?? null : null} hint={`Blank picks the next free port in ${portRange()[0]}–${portRange()[1]}.`}>
              <input
                id="g-port"
                class="input mono-input"
                type="number"
                min="1"
                max="65535"
                placeholder="auto"
                value={port()}
                onInput={(e) => setPort(e.currentTarget.value)}
              />
            </Field>
            <Field label="MOTD" for="g-motd" hint="Message shown in the Minecraft multiplayer server list.">
              <input id="g-motd" class="input" value={motd()} maxlength={120} onInput={(e) => setMotd(e.currentTarget.value)} />
            </Field>
          </div>

          <Show when={portWarn()}>
            {(warn) => (
              <div class="callout callout-warn">
                <Icon name="alert" size={15} class="mt-0.5 shrink-0" />
                <span>{warn()}</span>
              </div>
            )}
          </Show>

          <div class="callout callout-info">
            <Icon name="info" size={15} class="mt-0.5 shrink-0" />
            <div class="flex flex-col gap-1.5 min-w-0">
              <div>
                <span class="font-medium">Server folder:</span> <span class="mono text-[12px] break-all">{previewDir()}</span>
              </div>
              <div class="hint">
                <Show
                  when={isEasyHorizon()}
                  fallback={
                    <>
                      Java runtime: <strong>{metaQ.data?.java_provider ?? "BellSoft Liberica JRE"}</strong>
                      {selectedVersion() ? ` · Java ${selectedVersion()!.java_major}` : ""} ({metaQ.data?.platform ?? "?"}/{metaQ.data?.arch ?? "?"}).
                      Kriel uses system or cached Java when the version matches, and installs Fabric.
                    </>
                  }
                >
                  Runtime: <strong>Rust (no Java)</strong>. Kriel downloads the Easy Horizon Server release for Minecraft{" "}
                  {effectiveVersion() || "?"} and that version's game files, then prepares the server on this machine ({metaQ.data?.platform ?? "?"}/{metaQ.data?.arch ?? "?"}).
                  Easy Horizon currently supports armv7 Linux only.
                </Show>
              </div>
            </div>
          </div>

          <label class="flex items-start gap-2.5 text-[12.5px] cursor-pointer rounded-xl p-3" style={{ background: "var(--bg)", border: `1px solid ${touched() && errors().eula ? "var(--ctp-red)" : "var(--border)"}` }}>
            <input type="checkbox" class="checkbox mt-0.5" checked={eula()} onChange={(e) => setEula(e.currentTarget.checked)} />
            <span>
              I agree to the{" "}
              <a href="https://aka.ms/MinecraftEULA" target="_blank" rel="noopener noreferrer" class="btn-link">
                Minecraft End User License Agreement
              </a>
              .{" "}
              <Show
                when={isEasyHorizon()}
                fallback={<>Kriel writes <code class="mono">eula=true</code> into the server folder.</>}
              >
                Kriel passes <code class="mono">--accept-eula</code> when setting up Easy Horizon.
              </Show>
            </span>
          </label>
          <Show when={touched() && errors().eula}>
            <div class="hint" style={{ color: "var(--ctp-red)" }} role="alert">{errors().eula}</div>
          </Show>

          <Show when={error()}>
            <div class="callout callout-danger" role="alert">
              <Icon name="alert" size={15} class="mt-0.5 shrink-0" />
              <span>{error()}</span>
            </div>
          </Show>

          <div class="flex flex-wrap items-center justify-between gap-2 pt-1">
            <Link href="/games/new" class="btn btn-ghost">
              Cancel
            </Link>
            <Button
              variant="primary"
              icon="rocket"
              loading={submitting()}
              disabled={submitting() || metaQ.isPending || versionsLoading() || versionList().length === 0 || !effectiveRoot()}
              onClick={() => void submit()}
            >
              Install server
            </Button>
          </div>
        </div>
      </Card>
    </div>
  );
}
