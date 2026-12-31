import { createEffect, createSignal, For, Show } from "solid-js";
import { createMutation, createQuery, useQueryClient } from "@tanstack/solid-query";
import { deleteGame, getEasyHorizonVersions, getMcLoaders, getMcVersions, updateGame, updateHorizonServer } from "../../lib/endpoints";
import type { GameServerDetail } from "../../lib/types";
import { confirmDialog } from "../../lib/confirm";
import { navigate } from "../../lib/location";
import { toast, toastError } from "../../lib/toast";
import { formatDateTime, isValidAppName } from "../../lib/format";
import { can, meta } from "../../lib/session";
import { Badge, Button, Card, Field } from "../../components/ui";
import { Icon } from "../../components/icons";

export function GameSettingsTab(props: { game: GameServerDetail; onChanged: () => void }): any {
  const qc = useQueryClient();
  const isEasyHorizon = () => props.game.loader === "easy-horizon";
  const [serverName, setServerName] = createSignal(props.game.name);
  const [nameError, setNameError] = createSignal<string | null>(null);
  const [mcVersion, setMcVersion] = createSignal(props.game.mc_version);
  const [targetHorizonVersion, setTargetHorizonVersion] = createSignal(props.game.mc_version);
  const [targetHorizonRelease, setTargetHorizonRelease] = createSignal<string | null>(null);
  createEffect(() => {
    setTargetHorizonVersion(props.game.mc_version);
    setTargetHorizonRelease(null);
  });
  const [loaderVersion, setLoaderVersion] = createSignal(props.game.loader_version ?? "");
  const versionsQ = createQuery(() => ({
    queryKey: ["mc-versions"],
    queryFn: getMcVersions,
    staleTime: 3_600_000,
    enabled: !isEasyHorizon(),
  }));
  const easyVersionsQ = createQuery(() => ({
    queryKey: ["easy-horizon-versions"],
    queryFn: () => getEasyHorizonVersions(false),
    staleTime: 18_000_000,
    enabled: isEasyHorizon(),
  }));
  const refreshVersionsMut = createMutation(() => ({
    mutationFn: () => getEasyHorizonVersions(true),
    onSuccess: (data) => {
      qc.setQueryData(["easy-horizon-versions"], data);
      toast.success("Easy Horizon versions refreshed", "Fetched the latest releases from GitHub.");
    },
    onError: (err) => toastError(err, "Could not refresh Easy Horizon versions"),
  }));
  const loadersQ = createQuery(() => ({
    queryKey: ["mc-loaders", mcVersion()],
    queryFn: () => getMcLoaders(mcVersion()),
    staleTime: 3_600_000,
    enabled: !isEasyHorizon() && !!mcVersion(),
  }));
  const currentMcMissing = () => !(versionsQ.data?.versions ?? []).some((v) => v.version === mcVersion());
  type HorizonReleaseOption = { version: string; release: string; latest: boolean };
  const easyReleaseOptions = () => {
    const list = easyVersionsQ.data?.versions ?? [];
    const rows: HorizonReleaseOption[] = [];
    for (const v of list) {
      const releases = v.releases?.length ? v.releases : [v.latest_release];
      for (const release of releases) {
        rows.push({ version: v.version, release, latest: release === v.latest_release });
      }
    }
    const current = props.game.mc_version;
    const installed = props.game.horizon_release;
    if (!list.some((v) => v.version === current)) {
      rows.unshift({ version: current, release: installed || "current", latest: !installed });
    }
    if (installed && !rows.some((r) => r.release === installed)) {
      rows.unshift({ version: current, release: installed, latest: false });
    }
    return rows;
  };
  const latestReleaseFor = (version: string) => {
    const row = (easyVersionsQ.data?.versions ?? []).find((v) => v.version === version);
    return row?.latest_release ?? null;
  };
  const targetHorizonReleaseValue = () => {
    const selected = targetHorizonRelease();
    if (selected) return selected;
    const version = targetHorizonVersion();
    return latestReleaseFor(version) ?? props.game.horizon_release ?? (easyVersionsQ.isPending ? "" : "current");
  };
  const horizonActionLabel = () => {
    if (horizonRunning()) return "Updating Easy Horizon...";
    const version = targetHorizonVersion();
    const release = targetHorizonReleaseValue();
    if (version !== props.game.mc_version) return release && release !== "current" ? `Switch to ${release}` : `Switch to Minecraft ${version}`;
    if (!release || release === "current") return "Update Easy Horizon Server";
    const installed = props.game.horizon_release;
    if (installed && release === installed) return `Reinstall ${release}`;
    const releases = (easyVersionsQ.data?.versions ?? []).find((v) => v.version === version)?.releases ?? [];
    const targetIndex = releases.indexOf(release);
    const installedIndex = installed ? releases.indexOf(installed) : -1;
    if (targetIndex >= 0 && installedIndex >= 0 && targetIndex > installedIndex) return `Switch to ${release}`;
    if (installed) return `Update to ${release}`;
    return `Install ${release}`;
  };
  const loaderOptions = () => {
    const list = loadersQ.data?.versions ?? [];
    const current = loaderVersion();
    return current && !list.some((v) => v.version === current)
      ? [{ version: current, stable: false }, ...list]
      : list;
  };
  const latestLoader = () => {
    const list = loadersQ.data?.versions ?? [];
    return (list.find((v) => v.stable) ?? list[0])?.version;
  };
  const [memory, setMemory] = createSignal(String(props.game.memory_mb));
  const [xms, setXms] = createSignal(String(props.game.xms_mb));
  const [customArgs, setCustomArgs] = createSignal(props.game.custom_args);
  const [publicPort, setPublicPort] = createSignal(String(props.game.public_port));
  const [internalPort, setInternalPort] = createSignal(String(props.game.internal_port));
  const [motd, setMotd] = createSignal(props.game.motd);
  const [error, setError] = createSignal<string | null>(null);
  const [xmsError, setXmsError] = createSignal<string | null>(null);
  const [argsError, setArgsError] = createSignal<string | null>(null);
  const [publicPortError, setPublicPortError] = createSignal<string | null>(null);
  const [internalPortError, setInternalPortError] = createSignal<string | null>(null);

  const saveMut = createMutation(() => ({
    mutationFn: () => {
      const payload = {
        name: serverName().trim(),
        memory_mb: Number(memory()),
        xms_mb: Number(xms()),
        custom_args: customArgs().trim(),
        public_port: Number(publicPort()),
        internal_port: Number(internalPort()),
        motd: motd().trim() || "A Minecraft Server",
        ...(isEasyHorizon() ? {} : { mc_version: mcVersion(), loader_version: loaderVersion() }),
      };
      return updateGame(props.game.id, payload);
    },
    onSuccess: (detail) => {
      setServerName(detail.name);
      qc.setQueryData(["game", props.game.id], detail);
      void qc.invalidateQueries({ queryKey: ["games"] });
      if (detail.install_state === "installing") {
        const label = detail.loader === "easy-horizon" ? "Easy Horizon" : `Fabric ${detail.loader_version ?? ""}`.trim();
        toast.success("Updating server", `Installing Minecraft ${detail.mc_version} with ${label}. Progress shows on this page.`);
      } else if (detail.horizon_update?.state === "running") {
        toast.success(
          "Updating Easy Horizon Server",
          detail.horizon_update.message ?? "Switching Minecraft versions. Progress shows on this page.",
        );
      } else {
        toast.success(
          "Settings saved",
          isEasyHorizon()
            ? "Public port changes apply live. Internal port and MOTD changes apply on the next restart."
            : "Public port changes apply live. Internal port changes restart a running server. Memory and JVM args apply on the next restart.",
        );
      }
      props.onChanged();
    },
    onError: (err) => toastError(err, "Could not save settings"),
  }));

  const horizonStatus = () => props.game.horizon_update;
  const horizonRunning = () => horizonStatus()?.state === "running";
  createEffect(() => {
    if (horizonStatus()?.state === "done") {
      void qc.invalidateQueries({ queryKey: ["easy-horizon-versions"] });
    }
  });
  const horizonTone = () => {
    const state = horizonStatus()?.state;
    if (state === "running") return "blue" as const;
    if (state === "done") return "green" as const;
    if (state === "failed") return "red" as const;
    return "default" as const;
  };
  const updateHorizonMut = createMutation(() => ({
    mutationFn: (target?: { version?: string; release?: string }) =>
      updateHorizonServer(props.game.id, target?.version, target?.release),
    onSuccess: (detail) => {
      qc.setQueryData(["game", props.game.id], detail);
      void qc.invalidateQueries({ queryKey: ["games"] });
      void qc.invalidateQueries({ queryKey: ["easy-horizon-versions"] });
      toast.success(
        "Easy Horizon update started",
        detail.horizon_update?.message ?? "The server stops automatically if running and starts again when the update finishes.",
      );
      props.onChanged();
    },
    onError: (err) => toastError(err, "Could not update Easy Horizon Server"),
  }));

  const confirmHorizonUpdate = async () => {
    const targetVersion = targetHorizonVersion();
    const targetRelease = targetHorizonReleaseValue();
    const sameVersion = targetVersion === props.game.mc_version;
    const sameRelease = targetRelease === props.game.horizon_release;
    const releaseLabel = targetRelease === "current" ? `Minecraft ${targetVersion}` : targetRelease;
    const ok = await confirmDialog({
      title: sameVersion
        ? sameRelease
          ? `Reinstall ${releaseLabel}?`
          : `Install ${releaseLabel}?`
        : `Switch Easy Horizon to Minecraft ${targetVersion}?`,
      description: sameVersion
        ? `Kriel automatically stops the server if it is running, installs ${releaseLabel} for Minecraft ${targetVersion}, rebuilds its game files, then starts it again. This can take a few minutes.`
        : `Kriel automatically stops the server if it is running, backs up worlds, installs ${releaseLabel} for Minecraft ${targetVersion} and rebuilds its game files, then starts the server again. Downgrades can be incompatible with newer world data; the backup is kept.`,
      confirmLabel: sameVersion ? (sameRelease ? "Reinstall server" : "Install release") : "Switch version",
      danger: true,
    });
    if (!ok) return;
    const releaseArg = targetRelease && targetRelease !== "current" ? targetRelease : undefined;
    updateHorizonMut.mutate({
      version: sameVersion ? undefined : targetVersion,
      release: releaseArg,
    });
  };

  const deleteMut = createMutation(() => ({
    mutationFn: () => deleteGame(props.game.id),
    onSuccess: () => {
      toast.success(`${props.game.name} deleted`);
      void qc.invalidateQueries({ queryKey: ["games"] });
      navigate("/");
    },
    onError: (err) => toastError(err, "Could not delete server"),
  }));

  const validate = () => {
    let ok = true;
    const n = serverName().trim();
    if (!n) {
      setNameError("Give the server a name.");
      ok = false;
    } else if (!isValidAppName(n)) {
      setNameError("Use letters, digits, dots, dashes or underscores (max 64 chars, starting with a letter/digit).");
      ok = false;
    } else {
      setNameError(null);
    }
    const m = Number(memory());
    const x = Number(xms());
    if (!Number.isInteger(m) || m < 256 || m > 262144) {
      setError("Memory (Xmx) must be between 256 and 262144 MB.");
      ok = false;
    } else {
      setError(null);
    }
    if (!Number.isInteger(x) || x < 64 || x > 262144) {
      setXmsError("Initial memory (Xms) must be between 64 and 262144 MB.");
      ok = false;
    } else if (Number.isInteger(m) && x > m) {
      setXmsError("Initial memory (Xms) cannot be larger than Memory (Xmx).");
      ok = false;
    } else {
      setXmsError(null);
    }
    const args = customArgs();
    if (args.length > 1024 || /[\r\n\0]/.test(args)) {
      setArgsError("Custom args must be a single line of at most 1024 characters.");
      ok = false;
    } else {
      setArgsError(null);
    }
    const pub = Number(publicPort());
    if (!Number.isInteger(pub) || pub < 1 || pub > 65535) {
      setPublicPortError("Public port must be an integer from 1 to 65535.");
      ok = false;
    } else {
      setPublicPortError(null);
    }
    const internal = Number(internalPort());
    if (!Number.isInteger(internal) || internal < 1 || internal > 65535) {
      setInternalPortError("Internal port must be an integer from 1 to 65535.");
      ok = false;
    } else {
      setInternalPortError(null);
    }
    return ok;
  };

  const launchPreview = () => {
    if (isEasyHorizon()) {
      return `bash easy-server start --name server --accept-eula --port ${internalPort()}`;
    }
    const m = Number(memory()) || 0;
    const x = Number(xms()) || 0;
    const extra = customArgs().trim();
    return `-Xms${x}M -Xmx${m}M${extra ? ` ${extra}` : ""} -jar fabric-server-launch.jar nogui`;
  };

  const confirmDelete = async () => {
    const ok = await confirmDialog({
      title: `Delete ${props.game.name}?`,
      description: `This stops the server and permanently deletes ${props.game.server_dir}, including all worlds, mods and configs. Type the server name to confirm.`,
      confirmLabel: "Delete server",
      danger: true,
      requireText: props.game.name,
    });
    if (ok) deleteMut.mutate();
  };

  return (
    <div class="flex flex-col gap-3">
      <Card>
        <div class="card-header">
          <div class="card-title">
            <Icon name="settings" size={15} /> Server settings
          </div>
        </div>
        <div class="p-4 flex flex-col gap-4">
          <div class="grid grid-cols-1 md:grid-cols-2 gap-3.5">
            <Field
              label="Server name"
              for="gs-name"
              required
              error={nameError()}
              hint="Renaming moves the server folder and restarts a running server."
            >
              <input
                id="gs-name"
                class="input"
                maxlength={64}
                value={serverName()}
                onInput={(e) => setServerName(e.currentTarget.value)}
              />
            </Field>
            <Show when={!isEasyHorizon()}>
              <Field
                label="Minecraft version"
                for="gs-mc-version"
                hint="Changing this reinstalls Minecraft and Fabric. Worlds, mods and configs are kept. A running server stops during the install and starts again after it."
              >
                <select
                  id="gs-mc-version"
                  class="select"
                  value={mcVersion()}
                  onChange={(e) => {
                    setMcVersion(e.currentTarget.value);
                    setLoaderVersion("");
                  }}
                >
                  <Show when={currentMcMissing()}>
                    <option value={mcVersion()}>{mcVersion()}</option>
                  </Show>
                  <For each={versionsQ.data?.versions ?? []}>
                    {(v) => (
                      <option value={v.version}>
                        {v.version} · Java {v.java_major}
                        {v.version === versionsQ.data?.recommended ? " (latest)" : ""}
                      </option>
                    )}
                  </For>
                </select>
              </Field>
              <Field
                label="Fabric loader version"
                for="gs-fabric-version"
                hint={loadersQ.isError ? "Could not load Fabric loader versions." : "Latest picks the newest loader for the selected Minecraft version."}
              >
                <select
                  id="gs-fabric-version"
                  class="select"
                  value={loaderVersion()}
                  onChange={(e) => setLoaderVersion(e.currentTarget.value)}
                >
                  <option value="">Latest{latestLoader() ? ` (${latestLoader()})` : ""}</option>
                  <For each={loaderOptions()}>
                    {(l) => (
                      <option value={l.version}>
                        {l.version}
                        {l.stable ? " · stable" : ""}
                      </option>
                    )}
                  </For>
                </select>
              </Field>
              <Field label="Memory (MB)" for="gs-memory" error={error()} hint="JVM max heap (-Xmx). A restart is required after changing this.">
                <input
                  id="gs-memory"
                  class="input mono-input"
                  type="number"
                  min="256"
                  step="256"
                  value={memory()}
                  onInput={(e) => setMemory(e.currentTarget.value)}
                />
              </Field>
              <Field label="Initial memory (MB)" for="gs-xms" error={xmsError()} hint="JVM initial heap (-Xms). Must not be larger than Memory (Xmx).">
                <input
                  id="gs-xms"
                  class="input mono-input"
                  type="number"
                  min="64"
                  step="64"
                  value={xms()}
                  onInput={(e) => setXms(e.currentTarget.value)}
                />
              </Field>
            </Show>
            <Field
              label="Public port"
              for="gs-public-port"
              error={publicPortError()}
              hint={`Players connect to this port through Kriel's TCP proxy. Default range ${meta()?.defaults.public_port_range?.[0] ?? 4000}–${meta()?.defaults.public_port_range?.[1] ?? 4099}.`}
            >
              <input
                id="gs-public-port"
                class="input mono-input"
                type="number"
                min="1"
                max="65535"
                value={publicPort()}
                onInput={(e) => setPublicPort(e.currentTarget.value)}
              />
            </Field>
            <Field
              label="Internal port"
              for="gs-internal-port"
              error={internalPortError()}
              hint={
                isEasyHorizon()
                  ? `Loopback port passed to Easy Horizon Server with --port. Range ${meta()?.defaults.internal_port_range?.[0] ?? 20000}–${meta()?.defaults.internal_port_range?.[1] ?? 29999}.`
                  : `Loopback port Minecraft binds. Written to server.properties server-port. Range ${meta()?.defaults.internal_port_range?.[0] ?? 20000}–${meta()?.defaults.internal_port_range?.[1] ?? 29999}.`
              }
            >
              <input
                id="gs-internal-port"
                class="input mono-input"
                type="number"
                min="1"
                max="65535"
                value={internalPort()}
                onInput={(e) => setInternalPort(e.currentTarget.value)}
              />
            </Field>
            <Field
              label="MOTD"
              for="gs-motd"
              hint={isEasyHorizon() ? "Updates server.toml motd= when saved. Applies after a restart." : "Updates server.properties motd= when saved."}
            >
              <input id="gs-motd" class="input" maxlength={120} value={motd()} onInput={(e) => setMotd(e.currentTarget.value)} />
            </Field>
            <Show when={!isEasyHorizon()}>
              <Field
                label="Custom JVM args"
                for="gs-args"
                error={argsError()}
                hint="Extra options added before -jar (for example -XX:+UseG1GC -XX:MaxGCPauseMillis=200)."
              >
                <input
                  id="gs-args"
                  class="input mono-input"
                  placeholder="-XX:+UseG1GC -XX:MaxGCPauseMillis=200"
                  value={customArgs()}
                  onInput={(e) => setCustomArgs(e.currentTarget.value)}
                />
              </Field>
            </Show>
          </div>
          <div class="rounded-xl p-3" style={{ background: "var(--bg)", border: "1px solid var(--border)" }}>
            <div class="section-label mb-1">Launch command preview</div>
            <code class="mono text-[11.5px] break-all">{launchPreview()}</code>
          </div>
          <Show when={isEasyHorizon()}>
            <div class="rounded-xl p-4 flex flex-col gap-3" style={{ background: "var(--bg)", border: "1px solid var(--border)" }}>
              <div class="flex flex-wrap items-center justify-between gap-2">
                <div class="min-w-0">
                  <div class="font-semibold text-[13px] flex flex-wrap items-center gap-2">
                    <Icon name="layers" size={14} /> Easy Horizon Server version
                    <Badge tone="accent">Minecraft {props.game.mc_version}</Badge>
                    <Show when={props.game.horizon_release}>
                      {(release) => (
                        <Badge tone="default" title="Installed Easy Horizon release">
                          Installed {release()}
                        </Badge>
                      )}
                    </Show>
                    <Show when={horizonStatus()}>
                      <Badge tone={horizonTone()}>
                        {horizonStatus()!.state === "running"
                          ? "Updating"
                          : horizonStatus()!.state === "done"
                            ? "Updated"
                            : horizonStatus()!.state === "failed"
                              ? "Update failed"
                              : horizonStatus()!.state}
                      </Badge>
                    </Show>
                  </div>
                  <div class="hint mt-0.5">
                    All published Easy Horizon Server releases, newest first. Pick any release to update, switch Minecraft
                    versions or reinstall. Kriel stops the server automatically if it is running, backs up worlds when switching
                    versions or downgrading, installs the matching release and starts the server again.
                  </div>
                </div>
              </div>
              <div class="flex flex-wrap items-end gap-2.5">
                <Field
                  label="Minecraft version / release"
                  for="gs-horizon-version"
                  class="flex-1 min-w-[220px]"
                  hint={
                    easyVersionsQ.isError
                      ? "Could not load Easy Horizon releases; the current version stays available."
                      : "Published Easy Horizon releases from GitHub, newest first. Cached for 5 hours; use Force Refresh to fetch now."
                  }
                >
                  <select
                    id="gs-horizon-version"
                    class="select"
                    value={targetHorizonReleaseValue()}
                    disabled={easyVersionsQ.isPending || horizonRunning() || !can("can_manage_services")}
                    onChange={(e) => {
                      const option = easyReleaseOptions().find((o) => o.release === e.currentTarget.value);
                      if (option) {
                        setTargetHorizonRelease(option.release);
                        setTargetHorizonVersion(option.version);
                      }
                    }}
                  >
                    <For each={easyReleaseOptions()}>
                      {(r) => (
                        <option value={r.release}>
                          {r.version} · {r.release}
                          {r.version === props.game.mc_version && r.release === props.game.horizon_release ? " (installed)" : ""}
                          {r.latest ? " (latest)" : ""}
                        </option>
                      )}
                    </For>
                  </select>
                </Field>
                <Show when={can("can_manage_services")}>
                  <Button
                    variant="primary"
                    icon="download"
                    loading={updateHorizonMut.isPending || horizonRunning()}
                    disabled={updateHorizonMut.isPending || horizonRunning()}
                    onClick={() => void confirmHorizonUpdate()}
                  >
                    {horizonActionLabel()}
                  </Button>
                </Show>
                <Button
                  variant="ghost"
                  icon="refresh"
                  loading={refreshVersionsMut.isPending}
                  disabled={refreshVersionsMut.isPending}
                  onClick={() => refreshVersionsMut.mutate()}
                  title="Fetch the latest Easy Horizon releases from GitHub and refresh the cache"
                >
                  Force Refresh
                </Button>
              </div>
              <Show when={horizonStatus()?.message}>
                <div
                  class={`callout ${horizonStatus()!.state === "failed" ? "callout-danger" : horizonStatus()!.state === "done" ? "callout-success" : "callout-info"}`}
                  role={horizonStatus()!.state === "failed" ? "alert" : undefined}
                >
                  <Show
                    when={horizonStatus()!.state === "running"}
                    fallback={<Icon name={horizonStatus()!.state === "failed" ? "alert" : "check"} size={15} class="mt-0.5 shrink-0" />}
                  >
                    <span class="spinner mt-0.5 shrink-0" style={{ width: "14px", height: "14px" }} />
                  </Show>
                  <span>{horizonStatus()!.message}</span>
                </div>
              </Show>
            </div>
          </Show>
          <Show when={can("can_manage_services")}>
            <div class="flex justify-end">
              <Button
                variant="primary"
                icon="check"
                loading={saveMut.isPending}
                onClick={() => {
                  if (validate()) saveMut.mutate();
                }}
              >
                Save changes
              </Button>
            </div>
          </Show>
        </div>
      </Card>

      <Card>
        <div class="card-header">
          <div class="card-title">
            <Icon name="info" size={15} /> Server details
          </div>
        </div>
        <div class="p-4">
          <dl class="kv">
            <dt>Game</dt>
            <dd>Minecraft Java Edition {props.game.mc_version}</dd>
            <dt>Loader</dt>
            <dd>
              {isEasyHorizon()
                ? "Easy Horizon Server"
                : `Fabric${props.game.loader_version ? ` ${props.game.loader_version}` : ""}`}
            </dd>
            <dt>Java runtime</dt>
            <dd class="mono text-[12px] break-all">
              {isEasyHorizon() ? (
                "Not needed (Rust server)"
              ) : (
                <>
                  {props.game.java_major ? `Liberica JRE ${props.game.java_major}` : "not installed yet"}
                  {props.game.java_path ? ` · ${props.game.java_path}` : ""}
                </>
              )}
            </dd>
            <dt>Server directory</dt>
            <dd class="mono text-[12px] break-all">{props.game.server_dir}</dd>
            <dt>Ports</dt>
            <dd class="mono">public {props.game.public_port} → internal {props.game.internal_port} (TCP)</dd>
            <dt>Launch args</dt>
            <dd class="mono text-[12px] break-all">{launchPreview()}</dd>
            <dt>EULA</dt>
            <dd>{props.game.accept_eula ? "Accepted on creation (eula.txt = true)" : "Not accepted"}</dd>
            <dt>Created</dt>
            <dd>{formatDateTime(props.game.created_at)}</dd>
          </dl>
        </div>
      </Card>

      <Show when={can("can_delete_services")}>
        <Card style={{ "border-color": "color-mix(in srgb, var(--ctp-red) 35%, var(--border))" }}>
          <div class="card-header">
            <div class="card-title" style={{ color: "var(--ctp-red)" }}>
              <Icon name="alert" size={15} /> Danger zone
            </div>
          </div>
          <div class="p-4 flex flex-wrap items-center justify-between gap-3">
            <div class="min-w-0">
              <div class="font-semibold text-[13px]">Delete this game server</div>
              <div class="hint mt-0.5">Stops the server and removes its folder, worlds, jars, mods and database records.</div>
            </div>
            <Button variant="danger-solid" icon="trash" loading={deleteMut.isPending} disabled={deleteMut.isPending} onClick={() => void confirmDelete()}>
              Delete server
            </Button>
          </div>
        </Card>
      </Show>
    </div>
  );
}
