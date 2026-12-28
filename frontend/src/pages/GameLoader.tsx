import { createSignal, For, Show } from "solid-js";
import { createQuery } from "@tanstack/solid-query";
import { getGameMeta } from "../lib/endpoints";
import { navigate } from "../lib/location";
import { Modal } from "../components/ui";
import { Icon } from "../components/icons";

interface LoaderOption {
  id: string;
  name: string;
  letter: string;
  badges: string[];
  description: string;
}

const LOADERS: LoaderOption[] = [
  {
    id: "fabric",
    name: "Fabric",
    letter: "F",
    badges: ["Mod loader", "Recommended"],
    description:
      "Lightweight mod loader. Runs on any Minecraft version Fabric supports, installs mods from Modrinth, and Kriel sets up Java and Fabric for you.",
  },
];

export function GameLoaderPage(props: { game: string }): any {
  const metaQuery = createQuery(() => ({ queryKey: ["game-meta"], queryFn: getGameMeta }));
  const game = () => metaQuery.data?.games.find((g) => g.id === props.game);
  const title = () => (game()?.name ? `${game()!.name} server software` : "Server software");
  const goInstall = (loader: string) => navigate(`/games/new/${encodeURIComponent(props.game)}/${encodeURIComponent(loader)}`);

  const [query, setQuery] = createSignal("");
  const filtered = () => {
    const q = query().trim().toLowerCase();
    if (!q) return LOADERS;
    return LOADERS.filter(
      (l) =>
        l.name.toLowerCase().includes(q) ||
        l.description.toLowerCase().includes(q) ||
        l.badges.some((b) => b.toLowerCase().includes(q)),
    );
  };

  return (
    <div class="page" style={{ "max-width": "980px" }}>
      <Modal
        open={true}
        onOpenChange={(open) => {
          if (!open) navigate("/games/new");
        }}
        title={title()}
        description="Choose which server software to install for this game."
      >
        <div class="flex flex-col gap-2.5 mt-1">
          <div class="relative">
            <span class="absolute left-2.5 top-1/2 -translate-y-1/2" style={{ color: "var(--text-faint)" }}>
              <Icon name="search" size={14} />
            </span>
            <input
              class="input pl-8"
              type="search"
              autocomplete="off"
              spellcheck={false}
              placeholder="Search server software…"
              aria-label="Search server software"
              value={query()}
              onInput={(e) => setQuery(e.currentTarget.value)}
            />
          </div>
          <Show
            when={filtered().length > 0}
            fallback={
              <div class="hint text-center py-6">
                No server software matches “{query()}”.
              </div>
            }
          >
            <For each={filtered()}>
              {(loader) => (
                <button
                  type="button"
                  class="text-left rounded-xl p-4 flex items-start gap-3.5"
                  style={{ background: "var(--bg)", border: "1.5px solid var(--border)", color: "var(--text)" }}
                  onClick={() => goInstall(loader.id)}
                >
                  <span
                    class="grid place-items-center w-11 h-11 rounded-xl shrink-0 font-black text-[14px]"
                    style={{ background: "var(--accent-soft)", color: "var(--accent)", border: "1px solid var(--accent-border)" }}
                  >
                    {loader.letter}
                  </span>
                  <span class="min-w-0 flex-1">
                    <span class="flex flex-wrap items-center gap-2">
                      <span class="font-semibold text-[14.5px]">{loader.name}</span>
                      <For each={loader.badges}>
                        {(b, i) => <span class={`badge ${i() === 1 ? "badge-accent" : ""}`}>{b}</span>}
                      </For>
                    </span>
                    <span class="block hint mt-1">{loader.description}</span>
                  </span>
                  <Icon name="chevron-right" size={16} class="mt-1" />
                </button>
              )}
            </For>
          </Show>
        </div>
        <Show when={metaQuery.isError}>
          <div class="hint mt-3" style={{ color: "var(--ctp-red)" }}>
            Could not load game metadata right now.
          </div>
        </Show>
        <div class="hint text-[11.5px] mt-4">
          Paper, Forge, NeoForge and Quilt will come later. Fabric is the only option for now.
        </div>
      </Modal>
    </div>
  );
}
