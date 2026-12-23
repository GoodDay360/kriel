import { For, type JSX } from "solid-js";
import { ACCENTS, ACCENT_LABELS, FLAVORS, FLAVOR_META, type Accent, type Flavor } from "../lib/theme";
import { setThemeAccent, setThemeFlavor, themeState } from "../lib/themeRuntime";
import { CheckIcon } from "./checkIcon";

export function AccentSwatches(props: { compact?: boolean }): JSX.Element {
  return (
    <div class={`grid ${props.compact ? "grid-cols-7 gap-2" : "grid-cols-7 gap-2.5"}`} role="group" aria-label="Accent color">
      <For each={ACCENTS}>
        {(accent: Accent) => (
          <button
            type="button"
            class="swatch"
            style={{ background: `var(--ctp-${accent})` }}
            aria-label={`${ACCENT_LABELS[accent]} accent`}
            aria-pressed={themeState().accent === accent}
            title={ACCENT_LABELS[accent]}
            onClick={(e) => {
              e.stopPropagation();
              setThemeAccent(accent);
            }}
          />
        )}
      </For>
    </div>
  );
}

export function FlavorPicker(props: { compact?: boolean }): JSX.Element {
  return (
    <div class={`grid ${props.compact ? "grid-cols-2 gap-2" : "grid-cols-2 sm:grid-cols-4 gap-2.5"}`} role="group" aria-label="Theme flavor">
      <For each={FLAVORS}>
        {(flavor: Flavor) => {
          const info = FLAVOR_META[flavor];
          return (
            <button
              type="button"
              class="flavor-card"
              data-selected={themeState().flavor === flavor}
              aria-pressed={themeState().flavor === flavor}
              onClick={(e) => {
                e.stopPropagation();
                setThemeFlavor(flavor);
              }}
            >
              <span class="flavor-preview" style={{ background: info.base, "border-color": `${info.text}22` }}>
                <span style={{ width: "10px", height: "10px", "border-radius": "999px", background: info.accent }} />
                <span style={{ width: "28px", height: "6px", "border-radius": "999px", background: info.mantle, border: `1px solid ${info.text}33` }} />
                <span style={{ width: "14px", height: "6px", "border-radius": "999px", background: info.mantle, border: `1px solid ${info.text}33` }} />
              </span>
              <span class="flex items-center justify-between gap-1">
                <span class="text-[12.5px] font-semibold" style={{ color: "var(--text)" }}>
                  {info.label}
                </span>
                {themeState().flavor === flavor && <CheckIcon size={13} />}
              </span>
            </button>
          );
        }}
      </For>
    </div>
  );
}

/** Full theme picker used on the Settings page. */
export function ThemePicker(): JSX.Element {
  return (
    <div class="flex flex-col gap-5">
      <div>
        <div class="flex items-center justify-between mb-2">
          <span class="section-label">Flavor</span>
          <span class="hint">
            {themeState().followsSystem ? "Following system light/dark" : "Saved on this device"}
          </span>
        </div>
        <FlavorPicker />
      </div>
      <div>
        <div class="section-label mb-2">Accent — {ACCENT_LABELS[themeState().accent]}</div>
        <AccentSwatches />
      </div>
    </div>
  );
}

/** Compact popover content used in the sidebar / mobile top bar. */
export function CompactThemePicker(): JSX.Element {
  return (
    <div class="flex flex-col gap-3.5">
      <div>
        <div class="section-label mb-2">Theme</div>
        <FlavorPicker compact />
      </div>
      <div>
        <div class="section-label mb-2">Accent — {ACCENT_LABELS[themeState().accent]}</div>
        <AccentSwatches compact />
      </div>
    </div>
  );
}
