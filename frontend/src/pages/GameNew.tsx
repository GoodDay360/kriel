import { For, Show } from "solid-js";
import { createQuery } from "@tanstack/solid-query";
import { getGameMeta } from "../lib/endpoints";
import { errorMessage } from "../lib/api";
import { navigate } from "../lib/location";
import { Link } from "../components/Link";
import { PageHeader } from "../components/Layout";
import { Icon } from "../components/icons";
import { Card, ErrorBox, Skeleton } from "../components/ui";

export function GameNewPage(): any {
  const metaQuery = createQuery(() => ({ queryKey: ["game-meta"], queryFn: getGameMeta }));
  const games = () => metaQuery.data?.games ?? [];

  return (
    <div class="page" style={{ "max-width": "980px" }}>
      <PageHeader
        eyebrow={
          <Link href="/services/new" class="inline-flex items-center gap-1.5 text-[12.5px]" style={{ color: "var(--text-muted)" }}>
            <Icon name="arrow-left" size={13} /> New service
          </Link>
        }
        title="Game Service"
        subtitle="Pick a game. Kriel handles the runtime, Java, mods and files, and runs everything as a normal process instead of a container."
      />
      <Show when={metaQuery.isPending}>
        <div class="grid grid-cols-1 md:grid-cols-2 gap-3">
          <Skeleton style={{ height: "150px" }} />
          <Skeleton style={{ height: "150px" }} />
        </div>
      </Show>
      <Show when={metaQuery.isError}>
        <ErrorBox message={errorMessage(metaQuery.error)} onRetry={() => void metaQuery.refetch()} />
      </Show>
      <Show when={metaQuery.data}>
        <div class="grid grid-cols-1 md:grid-cols-2 gap-3">
          <For each={games()}>
            {(g) => (
              <button
                type="button"
                disabled={!g.available}
                class="text-left rounded-xl p-4 flex items-start gap-3.5"
                style={{
                  background: "var(--bg)",
                  border: "1.5px solid var(--border)",
                  color: "var(--text)",
                  opacity: g.available ? 1 : 0.55,
                  cursor: g.available ? "pointer" : "not-allowed",
                }}
                onClick={() => g.available && navigate(`/games/new/${g.id}`)}
              >
                <span class="grid place-items-center w-12 h-12 rounded-xl shrink-0" style={{ background: "var(--accent-soft)", color: "var(--accent)", border: "1px solid var(--accent-border)" }}>
                  <span class="font-black text-[15px]">MC</span>
                </span>
                <span class="min-w-0 flex-1">
                  <span class="flex items-center gap-2">
                    <span class="font-semibold text-[15px]">{g.name}</span>
                    <span class="badge">Java Edition</span>
                    <Show when={g.available}>
                      <span class="badge badge-accent">Fabric</span>
                    </Show>
                  </span>
                  <span class="block hint mt-1.5">{g.description}</span>
                  <span class="block hint text-[11.5px] mt-2">
                    Automatic Java via {metaQuery.data?.java_provider} · {metaQuery.data?.platform}/{metaQuery.data?.arch}
                  </span>
                </span>
                <Icon name="chevron-right" size={16} class="mt-1" />
              </button>
            )}
          </For>
          <Show when={games().length === 0}>
            <Card padded>
              <div class="hint">No games are available in this build yet.</div>
            </Card>
          </Show>
        </div>
      </Show>
    </div>
  );
}
