import { createEffect, createSignal, For, Show } from "solid-js";
import { createMutation, createQuery, useQueryClient } from "@tanstack/solid-query";
import { getLogs, sendGameConsole } from "../../lib/endpoints";
import type { GameServerDetail } from "../../lib/types";
import { errorMessage } from "../../lib/api";
import { can } from "../../lib/session";
import { toastError } from "../../lib/toast";
import { Button, Card } from "../../components/ui";
import { Icon } from "../../components/icons";

export function GameConsoleTab(props: { game: GameServerDetail; reload: () => void }): any {
  const qc = useQueryClient();
  const [command, setCommand] = createSignal("");
  let logBox: HTMLDivElement | undefined;
  let stickToBottom = true;

  const logsQuery = createQuery(() => ({
    queryKey: ["game-logs", props.game.id],
    queryFn: () => getLogs(props.game.id, { limit: 500 }),
    refetchInterval: 2000,
  }));

  createEffect(() => {
    const lines = logsQuery.data;
    if (!lines) return;
    if (stickToBottom && logBox) {
      requestAnimationFrame(() => {
        if (logBox && stickToBottom) logBox.scrollTop = logBox.scrollHeight;
      });
    }
  });

  const sendMut = createMutation(() => ({
    mutationFn: (cmd: string) => sendGameConsole(props.game.id, cmd),
    onSuccess: () => {
      setCommand("");
      props.reload();
      void qc.invalidateQueries({ queryKey: ["game-logs", props.game.id] });
      setTimeout(() => {
        if (logBox) logBox.scrollTop = logBox.scrollHeight;
      }, 250);
    },
    onError: (err) => toastError(err, "Could not send command"),
  }));

  const submit = () => {
    const cmd = command().trim();
    if (!cmd || sendMut.isPending) return;
    sendMut.mutate(cmd);
  };

  const running = () => props.game.runtime.state === "running" || props.game.runtime.state === "healthy" || props.game.runtime.state === "unhealthy";

  return (
    <div class="flex flex-col gap-3">
      <Card>
        <div class="card-header">
          <div class="card-title">
            <Icon name="terminal" size={15} /> Server console
          </div>
          <div class="flex items-center gap-2">
            <Show when={!running()}>
              <span class="badge badge-yellow">server {props.game.desired_state === "running" && props.game.runtime.state === "starting" ? "starting" : "offline"}</span>
            </Show>
            <Button size="sm" variant="ghost" icon="refresh" onClick={() => void logsQuery.refetch()}>
              Refresh
            </Button>
          </div>
        </div>
        <div
          class="log-view"
          ref={logBox}
          style={{ height: "440px", "max-height": "60vh", "overflow-y": "auto", padding: "12px" }}
          aria-label="Server log output"
          onScroll={(e) => {
            const el = e.currentTarget;
            stickToBottom = el.scrollHeight - el.scrollTop - el.clientHeight < 80;
          }}
        >
          <Show when={(logsQuery.data?.length ?? 0) === 0}>
            <div class="hint p-2">
              {running() ? "No log output yet. The server is starting…" : "The server is offline. Start it to see console output here."}
            </div>
          </Show>
          <For each={logsQuery.data ?? []}>
            {(line) => (
              <div class="log-line" data-stream={line.stream}>
                <span class="log-text flex-1 whitespace-pre-wrap break-all">{line.line}</span>
              </div>
            )}
          </For>
        </div>
        <div class="p-3 flex flex-col gap-2" style={{ "border-top": "1px solid var(--border)" }}>
          <form
            class="flex flex-wrap gap-2"
            onSubmit={(e) => {
              e.preventDefault();
              submit();
            }}
          >
            <input
              class="input mono-input flex-1 min-w-[220px]"
              placeholder={running() ? "Type a server command (help, list, say hello…)" : "Start the server to send commands"}
              value={command()}
              disabled={!running() || sendMut.isPending || !can("can_manage_services")}
              onInput={(e) => setCommand(e.currentTarget.value)}
              aria-label="Game server console command"
            />
            <Button type="submit" variant="primary" icon="terminal" loading={sendMut.isPending} disabled={!running() || !command().trim() || !can("can_manage_services")}>
              Send
            </Button>
          </form>
          <div class="hint text-[11.5px]">
            Commands go to the server console. <code class="mono">stop</code> shuts the server down cleanly.
          </div>
        </div>
      </Card>
      <Show when={logsQuery.isError}>
        <div class="callout callout-danger" role="alert">
          <Icon name="alert" size={15} class="mt-0.5 shrink-0" />
          <span>{errorMessage(logsQuery.error)}</span>
        </div>
      </Show>
    </div>
  );
}
