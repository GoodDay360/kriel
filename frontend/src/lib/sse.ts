// Fetch-based SSE reader. EventSource cannot send credentials cross-origin or
// target a configurable API base, so we parse the stream ourselves and reconnect
// with exponential backoff.

export interface SseMessage {
  event: string;
  data: string;
  id?: string;
}

/** Parse complete SSE frames from a buffer chunk; returns messages and leftover buffer. */
export function parseSseChunk(buffer: string): { frames: SseMessage[]; rest: string } {
  const frames: SseMessage[] = [];
  const normalized = buffer.replace(/\r\n/g, "\n");
  const parts = normalized.split("\n\n");
  const rest = parts.pop() ?? "";
  for (const block of parts) {
    const msg = parseSseFrame(block);
    if (msg) frames.push(msg);
  }
  return { frames, rest };
}

/** Parse a single SSE event block. Returns null for comment-only / empty blocks. */
export function parseSseFrame(block: string): SseMessage | null {
  let event = "message";
  let id: string | undefined;
  const dataLines: string[] = [];
  let hasField = false;
  for (const line of block.split("\n")) {
    if (!line || line.startsWith(":")) continue;
    const colon = line.indexOf(":");
    const field = colon === -1 ? line : line.slice(0, colon);
    let value = colon === -1 ? "" : line.slice(colon + 1);
    if (value.startsWith(" ")) value = value.slice(1);
    if (field === "event") {
      event = value || "message";
      hasField = true;
    } else if (field === "data") {
      dataLines.push(value);
      hasField = true;
    } else if (field === "id") {
      id = value;
      hasField = true;
    }
  }
  if (!hasField) return null;
  return { event, data: dataLines.join("\n"), id };
}

export interface SseConnectOptions {
  onEvent: (msg: SseMessage) => void;
  onOpen?: () => void;
  onError?: (err: unknown) => void;
  onReconnect?: (attempt: number, delayMs: number) => void;
  signal?: AbortSignal;
  initialRetryDelayMs?: number;
  maxRetryDelayMs?: number;
  /** Injectable for tests. */
  fetchImpl?: typeof fetch;
}

function wait(ms: number, signal?: AbortSignal): Promise<void> {
  return new Promise((resolve) => {
    if (signal?.aborted) return resolve();
    const timer = setTimeout(done, ms);
    function done() {
      signal?.removeEventListener("abort", onAbort);
      clearTimeout(timer);
      resolve();
    }
    function onAbort() {
      done();
    }
    signal?.addEventListener("abort", onAbort, { once: true });
  });
}

/**
 * Open an SSE stream at `url` (already absolute, or path when base is same origin).
 * Returns a close function. Reconnects automatically until closed.
 */
export function connectSse(url: string, opts: SseConnectOptions): () => void {
  const controller = new AbortController();
  const external = opts.signal;
  if (external) {
    if (external.aborted) controller.abort();
    else external.addEventListener("abort", () => controller.abort(), { once: true });
  }
  const initial = opts.initialRetryDelayMs ?? 1000;
  const maxDelay = opts.maxRetryDelayMs ?? 10000;
  const fetchImpl = opts.fetchImpl ?? fetch;
  let closed = false;

  const run = async () => {
    let attempt = 0;
    while (!closed && !controller.signal.aborted) {
      try {
        const res = await fetchImpl(url, {
          method: "GET",
          credentials: "include",
          headers: { Accept: "text/event-stream", "Cache-Control": "no-cache" },
          signal: controller.signal,
        });
        if (!res.ok || !res.body) {
          throw new Error(`SSE connection failed: HTTP ${res.status}`);
        }
        attempt = 0;
        opts.onOpen?.();
        const reader = res.body.getReader();
        const decoder = new TextDecoder();
        let buffer = "";
        while (!closed && !controller.signal.aborted) {
          const { done, value } = await reader.read();
          if (done) break;
          buffer += decoder.decode(value, { stream: true });
          const { frames, rest } = parseSseChunk(buffer);
          buffer = rest;
          for (const frame of frames) {
            if (closed) break;
            onEventSafe(frame);
          }
        }
        // Flush a trailing frame without terminating blank line.
        if (buffer.trim()) {
          const msg = parseSseFrame(buffer.replace(/\r\n/g, "\n"));
          if (msg) onEventSafe(msg);
        }
        if (!closed && !controller.signal.aborted) throw new Error("SSE stream ended");
      } catch (err) {
        if (closed || controller.signal.aborted) break;
        opts.onError?.(err);
      }
      if (closed || controller.signal.aborted) break;
      attempt += 1;
      const delay = Math.min(maxDelay, initial * Math.pow(2, attempt - 1));
      opts.onReconnect?.(attempt, delay);
      await wait(delay, controller.signal);
    }
  };

  const onEventSafe = (frame: SseMessage) => {
    try {
      opts.onEvent(frame);
    } catch {
      /* listener errors must not kill the stream */
    }
  };

  void run();
  return () => {
    closed = true;
    controller.abort();
  };
}
