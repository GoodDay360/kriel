import { createEffect, createSignal, For, onCleanup, Show } from "solid-js";
import { Icon } from "./icons";

export function SearchableSelect(props: {
  id?: string;
  options: string[];
  value: string;
  onChange: (value: string) => void;
  placeholder?: string;
  disabled?: boolean;
  emptyLabel?: string;
  itemIcon?: "folder" | "file";
}): any {
  const [open, setOpen] = createSignal(false);
  const [filter, setFilter] = createSignal("");
  let rootEl: HTMLDivElement | undefined;
  let searchInput: HTMLInputElement | undefined;

  const filtered = () => {
    const q = filter().trim().toLowerCase();
    if (!q) return props.options;
    return props.options.filter((o) => o.toLowerCase().includes(q));
  };
  const choose = (v: string) => {
    props.onChange(v);
    setOpen(false);
    setFilter("");
  };

  createEffect(() => {
    if (!open()) return;
    const onDocDown = (e: MouseEvent) => {
      if (rootEl && !rootEl.contains(e.target as Node)) setOpen(false);
    };
    document.addEventListener("mousedown", onDocDown);
    const t = window.setTimeout(() => searchInput?.focus(), 0);
    onCleanup(() => {
      document.removeEventListener("mousedown", onDocDown);
      window.clearTimeout(t);
    });
  });

  return (
    <div class="relative" ref={rootEl}>
      <button
        type="button"
        id={props.id}
        class="select mono-input text-left"
        role="combobox"
        aria-expanded={open()}
        aria-haspopup="listbox"
        disabled={props.disabled}
        onClick={() => {
          setFilter("");
          setOpen((v) => !v);
        }}
        onKeyDown={(e) => {
          if (e.key === "Escape") setOpen(false);
          if (e.key === "ArrowDown") {
            e.preventDefault();
            setOpen(true);
          }
        }}
      >
        <span class="block truncate">{props.value || props.placeholder || "Select…"}</span>
      </button>
      <Show when={open()}>
        <div
          class="absolute left-0 right-0 mt-1 rounded-xl p-1"
          style={{
            top: "100%",
            "z-index": 60,
            background: "var(--surface0)",
            border: "1px solid var(--border)",
            "box-shadow": "0 10px 30px rgba(0, 0, 0, 0.35)",
          }}
        >
          <div class="p-1">
            <input
              ref={searchInput}
              class="input"
              style={{ height: "32px", "font-size": "12.5px" }}
              type="search"
              autocomplete="off"
              spellcheck={false}
              placeholder="Search…"
              aria-label="Search options"
              value={filter()}
              onInput={(e) => setFilter(e.currentTarget.value)}
              onKeyDown={(e) => {
                if (e.key === "Escape") {
                  setOpen(false);
                } else if (e.key === "Enter") {
                  const hit = filtered()[0];
                  if (hit) {
                    e.preventDefault();
                    choose(hit);
                  }
                }
              }}
            />
          </div>
          <div role="listbox" class="overflow-y-auto" style={{ "max-height": "200px" }}>
            <Show
              when={filtered().length > 0}
              fallback={
                <div class="hint px-2.5 py-2 text-[12px]">
                  {props.emptyLabel ?? `No matches for “${filter()}”.`}
                </div>
              }
            >
              <For each={filtered()}>
                {(o) => (
                  <button
                    type="button"
                    role="option"
                    aria-selected={o === props.value}
                    class="w-full text-left flex items-center gap-2 px-2.5 py-2 rounded-lg mono text-[12px]"
                    style={{
                      background: o === props.value ? "var(--accent-softer)" : "transparent",
                      color: o === props.value ? "var(--accent)" : "var(--text)",
                    }}
                    onClick={() => choose(o)}
                  >
                    <Icon name={o === props.value ? "check" : props.itemIcon ?? "folder"} size={13} />
                    <span class="min-w-0 break-all">{o}</span>
                  </button>
                )}
              </For>
            </Show>
          </div>
        </div>
      </Show>
    </div>
  );
}
