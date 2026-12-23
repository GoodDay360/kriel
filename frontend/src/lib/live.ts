import { createSignal } from "solid-js";
import { connectSse } from "./sse";
import { queryClient } from "./queryClient";
import { streamUrl } from "./endpoints";
import type { AppDetail, AppSummary, DeployEvent, HostLive, SnapshotEvent, StateEvent } from "./types";

const [liveHost, setLiveHost] = createSignal<HostLive | null>(null);
const [streamConnected, setStreamConnected] = createSignal(false);
const [lastSnapshotAt, setLastSnapshotAt] = createSignal<number | null>(null);

export { liveHost, streamConnected, lastSnapshotAt };

let closeFn: (() => void) | null = null;

function applyStateEvent(ev: StateEvent): void {
  queryClient.setQueryData<AppSummary[]>(["apps"], (old) =>
    old?.map((app) =>
      app.id === ev.app_id
        ? { ...app, runtime: { ...app.runtime, state: ev.state, since: ev.at, reason: ev.reason } }
        : app,
    ),
  );
  queryClient.setQueryData<AppDetail>(["app", ev.app_id], (old) =>
    old ? { ...old, runtime: { ...old.runtime, state: ev.state, since: ev.at, reason: ev.reason } } : old,
  );
}

function applyDeployEvent(ev: DeployEvent): void {
  void queryClient.invalidateQueries({ queryKey: ["deploys", ev.app_id] });
  void queryClient.invalidateQueries({ queryKey: ["deploy", ev.app_id, ev.deploy_id] });
  void queryClient.invalidateQueries({ queryKey: ["releases", ev.app_id] });
  void queryClient.invalidateQueries({ queryKey: ["app", ev.app_id] });
  void queryClient.invalidateQueries({ queryKey: ["events", ev.app_id] });
}

function handleEvent(event: string, data: string): void {
  let parsed: unknown;
  try {
    parsed = JSON.parse(data);
  } catch {
    return;
  }
  if (event === "snapshot") {
    const snap = parsed as SnapshotEvent;
    if (snap && Array.isArray(snap.apps)) {
      queryClient.setQueryData<AppSummary[]>(["apps"], snap.apps);
      // Patch currently loaded app details with the fresh summary fields.
      for (const summary of snap.apps) {
        queryClient.setQueryData<AppDetail>(["app", summary.id], (old) => {
          if (!old) return old;
          return {
            ...old,
            ...summary,
            runtime: summary.runtime,
            limits: old.limits,
            env_file_present: old.env_file_present,
            feature_notes: old.feature_notes,
          };
        });
      }
    }
    if (snap?.host) setLiveHost(snap.host);
    setLastSnapshotAt(Date.now());
  } else if (event === "state") {
    const ev = parsed as StateEvent;
    if (ev?.app_id) applyStateEvent(ev);
  } else if (event === "deploy") {
    const ev = parsed as DeployEvent;
    if (ev?.app_id) applyDeployEvent(ev);
  }
}

export function startLiveStream(): void {
  if (closeFn) return;
  closeFn = connectSse(streamUrl(), {
    onOpen: () => setStreamConnected(true),
    onError: () => setStreamConnected(false),
    onReconnect: () => setStreamConnected(false),
    onEvent: (msg) => handleEvent(msg.event, msg.data),
  });
}

export function stopLiveStream(): void {
  closeFn?.();
  closeFn = null;
  setStreamConnected(false);
  setLiveHost(null);
}
