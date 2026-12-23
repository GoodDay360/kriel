import { createSignal, For, Show } from "solid-js";
import { createQuery } from "@tanstack/solid-query";
import { listFs } from "../lib/endpoints";
import type { FsEntry, FsListing } from "../lib/types";
import { errorMessage } from "../lib/api";
import { formatBytes } from "../lib/format";
import { Button, ErrorBox, Skeleton } from "./ui";
import { Icon } from "./icons";

export function PathBrowser(props: {
  selected?: string | null;
  onSelect?: (path: string | null) => void;
  mode?: "file" | "any";
  preferDir?: boolean;
  onPickDir?: (path: string) => void;
}): any {
  const [path, setPath] = createSignal<string | null>(null);
  const listing = createQuery(() => ({
    queryKey: ["fs", path()],
    queryFn: () => listFs(path() ?? undefined),
    staleTime: 5000,
  }));

  const data = (): FsListing | undefined => listing.data;

  const pick = (e: FsEntry, ev: MouseEvent) => {
    ev.stopPropagation();
    if (e.is_dir) {
      if (props.preferDir && props.onPickDir) {
        props.onPickDir(e.path);
        props.onSelect?.(e.path);
      } else {
        setPath(e.path);
      }
    } else if (props.mode !== undefined) {
      props.onSelect?.(e.path);
    }
  };

  return (
    <div class="rounded-xl border overflow-hidden" style={{ "border-color": "var(--border)", background: "var(--bg)" }}>
      <div class="flex items-center gap-1.5 p-2 flex-wrap" style={{ "border-bottom": "1px solid var(--border)", background: "var(--bg-mantle)" }}>
        <Button
          size="sm"
          variant="ghost"
          icon="arrow-left"
          disabled={!data()?.parent && !path()}
          onClick={() => {
            const parent = data()?.parent;
            if (path()) {
              setPath(parent ?? null);
            }
          }}
          title="Parent folder"
        >
          Up
        </Button>
        <div class="mono text-[12px] px-2 truncate flex-1 min-w-[120px]" style={{ color: "var(--text-muted)" }} title={path() ?? "Allowed roots"}>
          {path() ?? "Choose a root folder"}
        </div>
        <Button size="sm" variant="ghost" icon="refresh" loading={listing.isFetching} onClick={() => void listing.refetch()} title="Refresh" />
      </div>

      <Show when={data() && data()!.roots.length > 0}>
        <div class="flex flex-wrap gap-1.5 px-2.5 py-2" style={{ "border-bottom": "1px solid var(--border)" }}>
          <span class="text-[11px] self-center" style={{ color: "var(--text-faint)" }}>
            Allowed roots:
          </span>
          <For each={data()!.roots}>
            {(root) => (
              <button
                type="button"
                class={`btn btn-sm ${path() === root ? "btn-soft" : ""}`}
                onClick={() => setPath(root)}
              >
                <Icon name="folder" size={12} />
                <span class="mono text-[11.5px]">{root}</span>
              </button>
            )}
          </For>
        </div>
      </Show>

      <div class="max-h-[280px] overflow-auto">
        <Show when={listing.isPending}>
          <div class="p-3 flex flex-col gap-2">
            <Skeleton style={{ height: "28px" }} />
            <Skeleton style={{ height: "28px" }} />
            <Skeleton style={{ height: "28px" }} />
          </div>
        </Show>
        <Show when={listing.isError}>
          <div class="p-3">
            <ErrorBox message={errorMessage(listing.error)} onRetry={() => void listing.refetch()} />
          </div>
        </Show>
        <Show when={data()}>
          {(d) => (
            <Show
              when={d().entries.length > 0}
              fallback={
                <div class="p-4 text-center hint text-[12.5px]">
                  <Show when={!path()}>Select one of the allowed roots above to browse.</Show>
                  <Show when={path()}>This folder is empty.</Show>
                </div>
              }
            >
              <ul class="divide-y" style={{}} role="listbox" aria-label="Files and folders">
                <For each={d().entries}>
                  {(entry) => {
                    const selected = () => props.selected === entry.path;
                    const canSelect = () => entry.is_dir || props.mode !== undefined;
                    return (
                      <li>
                        <button
                          type="button"
                          role="option"
                          aria-selected={selected()}
                          disabled={!canSelect()}
                          class="w-full flex items-center gap-2.5 px-3 py-2 text-left text-[13px] transition-colors disabled:opacity-45 disabled:cursor-not-allowed"
                          style={{
                            background: selected() ? "var(--accent-soft)" : "transparent",
                            color: selected() ? "var(--accent)" : "var(--text)",
                          }}
                          onClick={(e) => pick(entry, e)}
                        >
                          <Icon name={entry.is_dir ? "folder" : "file"} size={15} class="shrink-0" />
                          <span class="mono truncate flex-1">{entry.name}</span>
                          <Show when={entry.executable && !entry.is_dir}>
                            <span class="badge badge-green text-[10px] py-0">exec</span>
                          </Show>
                          <Show when={entry.is_dir}>
                            <Icon name="chevron-right" size={13} class="shrink-0" />
                          </Show>
                          <Show when={!entry.is_dir}>
                            <span class="text-[11px] mono shrink-0" style={{ color: "var(--text-faint)" }}>
                              {formatBytes(entry.size)}
                            </span>
                          </Show>
                        </button>
                      </li>
                    );
                  }}
                </For>
              </ul>
            </Show>
          )}
        </Show>
      </div>
    </div>
  );
}
