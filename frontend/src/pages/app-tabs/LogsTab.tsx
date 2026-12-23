import { createEffect, createMemo, createSignal, For, onCleanup, Show } from "solid-js";
import { connectSse } from "../../lib/sse";
import { getLogs, logsDownloadPath, logsStreamUrl } from "../../lib/endpoints";
import { downloadFile } from "../../lib/api";
import { errorMessage } from "../../lib/api";
import type { AppDetail, LogLine } from "../../lib/types";
import { formatTime } from "../../lib/format";
import { toast, toastError } from "../../lib/toast";
import { Badge, Button, EmptyState, ErrorBox } from "../../components/ui";
import { Icon } from "../../components/icons";

const MAX_LINES = 2000;

export function LogsTab(props: { app: AppDetail }): any {
  const [streamFilter, setStreamFilter] = createSignal<"all" | "stdout" | "stderr">("all");
  const [searchInput, setSearchInput] = createSignal("");
  const [appliedSearch, setAppliedSearch] = createSignal("");
  const [paused, setPaused] = createSignal(false);
  const [lines, setLines] = createSignal<LogLine[]>([]);
  const [connected, setConnected] = createSignal(false);
  const [pendingCount, setPendingCount] = createSignal(0);
  const [autoScroll, setAutoScroll] = createSignal(true);
  const [historyError, setHistoryError] = createSignal<string | null>(null);
  const [reloadTick, setReloadTick] = createSignal(0);
  const [downloading, setDownloading] = createSignal(false);
  // The live /api/stream snapshot refreshes the app object every 2s. Reading props.app.id
  // directly inside the effect below would re-run it on every snapshot (clearing the view and
  // reconnecting the log SSE -> visible flicker). A memo keeps the id stable so the effect
  // only reruns when the tab/filter/search/reload actually changes.
  const appId = createMemo(() => props.app.id);

  let logEl!: HTMLDivElement;
  let pending: LogLine[] = [];
  let lastSeq = 0;
  let generation = 0;

  const scrollToBottom = () => {
    requestAnimationFrame(() => {
      if (logEl) logEl.scrollTop = logEl.scrollHeight;
    });
  };

  const appendLive = (incoming: LogLine[]) => {
    if (incoming.length === 0) return;
    setLines((prev) => {
      const next = prev.concat(incoming);
      return next.length > MAX_LINES ? next.slice(next.length - MAX_LINES) : next;
    });
    if (autoScroll() && !paused()) scrollToBottom();
  };

  createEffect(() => {
    const stream = streamFilter() === "all" ? undefined : streamFilter();
    const search = appliedSearch().trim() || undefined;
    const gen = ++generation;
    reloadTick();

    setLines([]);
    setHistoryError(null);
    setConnected(false);
    setPendingCount(0);
    setAutoScroll(true);
    pending = [];
    lastSeq = 0;

    const abort = new AbortController();
    const id = appId();
    getLogs(id, { stream, search, limit: 500 })
      .then((hist) => {
        if (gen !== generation) return;
        const sorted = [...hist].sort((a, b) => a.seq - b.seq);
        const maxHistSeq = sorted.reduce((m, l) => Math.max(m, l.seq), 0);
        lastSeq = Math.max(lastSeq, maxHistSeq);
        setLines((prev) => {
          // Merge any live lines that arrived while history was loading.
          const bySeq = new Map<number, LogLine>();
          for (const l of sorted) bySeq.set(l.seq, l);
          for (const l of prev) bySeq.set(l.seq, l);
          const merged = [...bySeq.values()].sort((a, b) => a.seq - b.seq);
          return merged.slice(-MAX_LINES);
        });
        scrollToBottom();
      })
      .catch((err) => {
        if (gen !== generation) return;
        setHistoryError(errorMessage(err));
      });

    const close = connectSse(logsStreamUrl(id, { stream, search }), {
      signal: abort.signal,
      onOpen: () => {
        if (gen === generation) setConnected(true);
      },
      onReconnect: () => {
        if (gen === generation) setConnected(false);
      },
      onError: () => {
        if (gen === generation) setConnected(false);
      },
      onEvent: (msg) => {
        if (gen !== generation || msg.event !== "log") return;
        let line: LogLine;
        try {
          line = JSON.parse(msg.data) as LogLine;
        } catch {
          return;
        }
        if (typeof line.seq !== "number" || line.seq <= lastSeq) return;
        lastSeq = line.seq;
        if (paused()) {
          pending.push(line);
          if (pending.length > MAX_LINES) pending.splice(0, pending.length - MAX_LINES);
          setPendingCount(pending.length);
          return;
        }
        appendLive([line]);
      },
    });

    onCleanup(() => {
      close();
      abort.abort();
    });
  });

  const togglePause = () => {
    if (paused()) {
      const flush = pending;
      pending = [];
      setPendingCount(0);
      setPaused(false);
      appendLive(flush);
    } else {
      setPaused(true);
    }
  };

  const clearLines = () => {
    pending = [];
    setPendingCount(0);
    setLines([]);
  };

  const applySearch = (e?: Event) => {
    e?.preventDefault();
    setAppliedSearch(searchInput().trim());
  };

  const clearSearch = () => {
    setSearchInput("");
    setAppliedSearch("");
  };

  const onScroll = () => {
    if (!logEl) return;
    const atBottom = logEl.scrollHeight - logEl.scrollTop - logEl.clientHeight < 36;
    setAutoScroll(atBottom);
  };

  const jumpToLatest = () => {
    setAutoScroll(true);
    scrollToBottom();
  };

  const download = async () => {
    setDownloading(true);
    try {
      const stream = streamFilter() === "all" ? undefined : streamFilter();
      const search = appliedSearch().trim() || undefined;
      await downloadFile(logsDownloadPath(appId(), { stream, search }), `${props.app.name}.log`);
      toast.success("Log download started");
    } catch (err) {
      toastError(err, "Could not download logs");
    } finally {
      setDownloading(false);
    }
  };

  return (
    <div class="flex flex-col gap-3">
      <div class="flex flex-wrap items-center gap-2">
        <div class="inline-flex rounded-lg p-0.5" style={{ background: "var(--surface0)", border: "1px solid var(--border)" }} role="group" aria-label="Stream filter">
          <For each={[
            { id: "all", label: "All" },
            { id: "stdout", label: "stdout" },
            { id: "stderr", label: "stderr" },
          ] as const}>
            {(opt) => (
              <button
                type="button"
                class="btn btn-sm"
                aria-pressed={streamFilter() === opt.id}
                onClick={() => setStreamFilter(opt.id)}
                style={{
                  background: streamFilter() === opt.id ? "var(--accent)" : "transparent",
                  color: streamFilter() === opt.id ? "var(--text-on-accent)" : "var(--text-muted)",
                  border: "1px solid transparent",
                  "box-shadow": "none",
                }}
              >
                {opt.label}
              </button>
            )}
          </For>
        </div>

        <form onSubmit={applySearch} class="flex items-center gap-1.5 flex-1 min-w-[180px] max-w-md">
          <div class="relative flex-1">
            <span class="absolute left-2.5 top-1/2 -translate-y-1/2" style={{ color: "var(--text-faint)" }}>
              <Icon name="search" size={14} />
            </span>
            <input
              class="input pl-8"
              placeholder="Search logs…"
              aria-label="Search logs"
              value={searchInput()}
              onInput={(e) => setSearchInput(e.currentTarget.value)}
              onKeyDown={(e) => {
                if (e.key === "Escape") clearSearch();
              }}
            />
          </div>
          <Button type="submit" size="sm" variant="soft">
            Search
          </Button>
          <Show when={appliedSearch() || searchInput()}>
            <Button type="button" size="sm" variant="ghost" icon="x" onClick={clearSearch} title="Clear search" />
          </Show>
        </form>

        <div class="flex items-center gap-1.5 ml-auto">
          <Button
            size="sm"
            variant={paused() ? "primary" : "default"}
            icon={paused() ? "play" : "pause"}
            onClick={togglePause}
          >
            {paused() ? "Resume" : "Pause"}
          </Button>
          <Button size="sm" variant="ghost" icon="trash" onClick={clearLines} title="Clear view" />
          <Button size="sm" variant="ghost" loading={downloading()} icon="download" onClick={() => void download()} title="Download log file">
            Download
          </Button>
        </div>
      </div>

      <div class="flex flex-wrap items-center gap-2 text-[12px]">
        <Badge tone={connected() ? "green" : paused() ? "yellow" : "default"}>
          <span class="status-dot" data-state={connected() && !paused() ? "healthy" : paused() ? "asleep" : "starting"} aria-hidden="true" />
          {paused() ? "Paused" : connected() ? "Live tail" : "Connecting…"}
        </Badge>
        <Show when={paused() && pendingCount() > 0}>
          <span class="badge badge-yellow">{pendingCount()} buffered</span>
        </Show>
        <span class="hint">
          {lines().length} / {MAX_LINES} lines
        </span>
        <Show when={appliedSearch()}>
          <span class="hint">
            matching <code class="mono">{appliedSearch()}</code>
          </span>
        </Show>
        <Show when={streamFilter() !== "all"}>
          <span class="hint">stream: {streamFilter()}</span>
        </Show>
      </div>

      <Show when={historyError()}>
        <ErrorBox message={historyError()!} title="Could not load log history" onRetry={() => setReloadTick((n) => n + 1)} />
      </Show>

      <div class="relative">
        <div
          ref={logEl}
          class="log-view"
          style={{ height: "min(58vh, 560px)" }}
          onScroll={onScroll}
          tabindex="0"
          role="log"
          aria-label={`Logs for ${props.app.name}`}
          aria-live={paused() ? "off" : "polite"}
        >
          <Show when={lines().length > 0} fallback={<EmptyState icon="terminal" title="No log lines yet" description={appliedSearch() ? "No lines match this search. Try clearing the filter." : "Logs appear here as the app writes to stdout or stderr."} />}>
            <For each={lines()}>
              {(line) => (
                <div class="log-line" data-stream={line.stream}>
                  <span class="log-ts">{formatTime(line.ts)}</span>
                  <span class={`log-stream-tag log-tag-${line.stream}`} title={line.stream}>
                    {line.stream === "stdout" ? "OUT" : "ERR"}
                  </span>
                  <span class="log-text flex-1 min-w-0">{line.line}</span>
                </div>
              )}
            </For>
          </Show>
        </div>

        <Show when={!autoScroll() && lines().length > 0}>
          <button
            type="button"
            class="btn btn-primary btn-sm absolute bottom-3 right-4 shadow-lg"
            onClick={jumpToLatest}
          >
            <Icon name="chevron-down" size={13} />
            Jump to latest
          </button>
        </Show>
      </div>
    </div>
  );
}
