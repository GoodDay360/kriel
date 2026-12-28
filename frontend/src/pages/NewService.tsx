import { onMount } from "solid-js";
import { Modal } from "../components/ui";
import { Icon } from "../components/icons";
import { navigate } from "../lib/location";

export function NewServicePage(): any {
  const go = (path: string) => navigate(path);
  onMount(() => {
    // focus is handled by the modal; nothing else needed
  });
  return (
    <div class="page" style={{ "max-width": "980px" }}>
      <Modal
        open={true}
        onOpenChange={(open) => {
          if (!open) navigate("/");
        }}
        title="New Service"
        description="Choose the kind of service you want Kriel to host."
      >
        <div class="grid grid-cols-1 sm:grid-cols-2 gap-3 mt-1">
          <button
            type="button"
            class="text-left rounded-xl p-4 flex items-start gap-3 transition-colors"
            style={{ background: "var(--bg)", border: "1.5px solid var(--border)", color: "var(--text)" }}
            onClick={() => go("/apps/new")}
          >
            <span class="grid place-items-center w-10 h-10 rounded-lg shrink-0" style={{ background: "var(--accent)", color: "var(--text-on-accent)" }}>
              <Icon name="rocket" size={19} />
            </span>
            <span class="min-w-0">
              <span class="block font-semibold text-[14px]">App Service</span>
              <span class="block hint mt-1">
                Host a binary, archive or an executable you already have. Kriel handles the proxy (HTTP, WebSocket, TCP or UDP), logs, metrics and restarts.
              </span>
            </span>
          </button>
          <button
            type="button"
            class="text-left rounded-xl p-4 flex items-start gap-3 transition-colors"
            style={{ background: "var(--bg)", border: "1.5px solid var(--border)", color: "var(--text)" }}
            onClick={() => go("/games/new")}
          >
            <span class="grid place-items-center w-10 h-10 rounded-lg shrink-0" style={{ background: "var(--accent-soft)", color: "var(--accent)" }}>
              <Icon name="layers" size={19} />
            </span>
            <span class="min-w-0">
              <span class="block font-semibold text-[14px]">Game Service</span>
              <span class="block hint mt-1">
                Install a game server in one click. Kriel takes care of the runtime, Java, mods, console and files without containers.
              </span>
            </span>
          </button>
        </div>
      </Modal>
    </div>
  );
}
