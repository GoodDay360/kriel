import { createSignal, For, Show, splitProps, type JSX, type ParentProps } from "solid-js";
import { Portal } from "solid-js/web";
import * as DialogPrimitive from "@kobalte/core/dialog";
import * as AlertDialogPrimitive from "@kobalte/core/alert-dialog";
import * as SwitchPrimitive from "@kobalte/core/switch";
import { Icon, type IconName } from "./icons";
import { dismissToast, toasts } from "../lib/toast";
import { pendingConfirm, resolveConfirm, type ConfirmOptions } from "../lib/confirm";

// ---------------- Button ----------------
type ButtonVariant = "default" | "primary" | "soft" | "ghost" | "danger" | "danger-solid";
type ButtonSize = "sm" | "md" | "lg" | "icon";

export type ButtonProps = ParentProps<JSX.ButtonHTMLAttributes<HTMLButtonElement>> & {
  variant?: ButtonVariant;
  size?: ButtonSize;
  loading?: boolean;
  icon?: IconName;
};

export function Button(props: ButtonProps): JSX.Element {
  const [local, rest] = splitProps(props, ["variant", "size", "loading", "icon", "class", "children", "disabled"]);
  const cls = () => {
    const parts = ["btn"];
    if (local.variant && local.variant !== "default") parts.push(`btn-${local.variant}`);
    if (local.size && local.size !== "md") parts.push(`btn-${local.size}`);
    if (local.class) parts.push(local.class);
    return parts.join(" ");
  };
  return (
    <button
      type="button"
      {...rest}
      class={cls()}
      disabled={local.disabled || local.loading}
    >
      <Show when={local.loading} fallback={<Show when={local.icon}>{(icon) => <Icon name={icon()} size={local.size === "sm" ? 14 : 16} />}</Show>}>
        <span class="spinner" />
      </Show>
      {local.children}
    </button>
  );
}

// ---------------- Card ----------------
export function Card(props: ParentProps<{ class?: string; padded?: boolean; onClick?: (e: MouseEvent) => void; style?: JSX.CSSProperties }>): JSX.Element {
  return (
    <div
      class={`card ${props.padded ? "card-pad" : ""} ${props.class ?? ""}`}
      style={props.style}
      onClick={props.onClick}
      data-ripple={props.onClick ? "host" : undefined}
    >
      {props.children}
    </div>
  );
}

export function CardHeader(props: ParentProps<{ class?: string }>): JSX.Element {
  return <div class={`card-header ${props.class ?? ""}`}>{props.children}</div>;
}

// ---------------- Badge ----------------
export function Badge(props: ParentProps<{ tone?: "default" | "accent" | "green" | "yellow" | "red" | "blue" | "teal" | "peach"; class?: string; title?: string }>): JSX.Element {
  const tone = () => (props.tone && props.tone !== "default" ? `badge-${props.tone}` : "");
  return <span class={`badge ${tone()} ${props.class ?? ""}`} title={props.title}>{props.children}</span>;
}

// ---------------- State chip ----------------
export const STATE_META: Record<string, { label: string; tone: "green" | "yellow" | "red" | "blue" | "teal" | "peach" | "default"; hint: string }> = {
  healthy: { label: "Healthy", tone: "green", hint: "Running and passing health checks" },
  running: { label: "Running", tone: "teal", hint: "Process is running" },
  starting: { label: "Starting", tone: "blue", hint: "Starting up or deploying" },
  asleep: { label: "Asleep", tone: "yellow", hint: "Idle-sleeping; wakes on the next request" },
  stopped: { label: "Stopped", tone: "default", hint: "Stopped" },
  unhealthy: { label: "Unhealthy", tone: "peach", hint: "Running but failing health checks" },
  crashed: { label: "Crashed", tone: "red", hint: "Process exited unexpectedly" },
};

export function StateChip(props: { state: string; label?: string; class?: string }): JSX.Element {
  const meta = () => STATE_META[props.state] ?? { label: props.state, tone: "default" as const, hint: "" };
  return (
    <Badge tone={meta().tone} class={props.class}>
      <span class="status-dot" data-state={props.state} aria-hidden="true" />
      {props.label ?? meta().label}
    </Badge>
  );
}

// ---------------- Form primitives ----------------
export function Field(props: ParentProps<{ label?: string; hint?: string | JSX.Element; error?: string | null; for?: string; class?: string; required?: boolean }>): JSX.Element {
  return (
    <div class={`field ${props.class ?? ""}`}>
      <Show when={props.label}>
        <label class="label" for={props.for}>
          {props.label}
          <Show when={props.required}>
            <span style={{ color: "var(--ctp-red)" }}> *</span>
          </Show>
        </label>
      </Show>
      {props.children}
      <Show when={props.hint}>
        <div class="hint">{props.hint}</div>
      </Show>
      <Show when={props.error}>
        <div class="hint" style={{ color: "var(--ctp-red)" }} role="alert">
          {props.error}
        </div>
      </Show>
    </div>
  );
}

export function Toggle(props: { checked: boolean; onChange: (checked: boolean) => void; label?: string; disabled?: boolean; ariaLabel?: string }): JSX.Element {
  return (
    <SwitchPrimitive.Root
      class="switch-root"
      checked={props.checked}
      onChange={props.onChange}
      disabled={props.disabled}
      aria-label={props.ariaLabel ?? props.label}
    >
      <SwitchPrimitive.Input />
      <SwitchPrimitive.Control class="switch-control">
        <SwitchPrimitive.Thumb class="switch-thumb" />
      </SwitchPrimitive.Control>
      <Show when={props.label}>
        <SwitchPrimitive.Label class="text-[13px] font-medium">{props.label}</SwitchPrimitive.Label>
      </Show>
    </SwitchPrimitive.Root>
  );
}

// ---------------- Loading / empty / error ----------------
export function Spinner(props: { size?: number }): JSX.Element {
  return <span class="spinner" style={{ width: `${props.size ?? 16}px`, height: `${props.size ?? 16}px` }} role="status" aria-label="Loading" />;
}

export function Skeleton(props: { class?: string; style?: JSX.CSSProperties }): JSX.Element {
  return <div class={`skeleton ${props.class ?? ""}`} style={props.style} aria-hidden="true" />;
}

export function ErrorBox(props: { message: string; onRetry?: () => void; title?: string }): JSX.Element {
  return (
    <div class="callout callout-danger" role="alert">
      <Icon name="alert" size={18} class="mt-0.5" />
      <div class="flex-1 min-w-0">
        <div class="font-semibold">{props.title ?? "Could not load data"}</div>
        <div class="mt-0.5">{props.message}</div>
        <Show when={props.onRetry}>
          <button type="button" class="btn-link mt-2 text-[12.5px]" onClick={() => props.onRetry?.()}>
            Try again
          </button>
        </Show>
      </div>
    </div>
  );
}

export function EmptyState(props: { icon?: IconName; title: string; description?: string | JSX.Element; action?: JSX.Element; class?: string }): JSX.Element {
  return (
    <div class={`flex flex-col items-center justify-center text-center gap-2 px-4 py-10 ${props.class ?? ""}`}>
      <Show when={props.icon}>
        {(icon) => (
          <div
            class="grid place-items-center w-11 h-11 rounded-xl mb-1"
            style={{ background: "var(--accent-soft)", color: "var(--accent)", border: "1px solid var(--accent-border)" }}
          >
            <Icon name={icon()} size={20} />
          </div>
        )}
      </Show>
      <div class="font-semibold text-[15px]">{props.title}</div>
      <Show when={props.description}>
        <div class="hint max-w-md">{props.description}</div>
      </Show>
      <Show when={props.action}>
        <div class="mt-2">{props.action}</div>
      </Show>
    </div>
  );
}

// ---------------- Copy button ----------------
export function CopyButton(props: { value: string; label?: string; class?: string; size?: "sm" | "md" }): JSX.Element {
  const [copied, setCopied] = createSignal(false);
  const copy = async () => {
    try {
      await navigator.clipboard.writeText(props.value);
    } catch {
      const ta = document.createElement("textarea");
      ta.value = props.value;
      ta.style.position = "fixed";
      ta.style.opacity = "0";
      document.body.appendChild(ta);
      ta.select();
      try {
        document.execCommand("copy");
      } catch {
        /* ignore */
      }
      ta.remove();
    }
    setCopied(true);
    setTimeout(() => setCopied(false), 1600);
  };
  return (
    <button
      type="button"
      class={`btn btn-ghost ${props.size === "sm" || !props.label ? "btn-sm" : ""} ${props.class ?? ""}`}
      onClick={copy}
      aria-label={props.label ? undefined : "Copy to clipboard"}
      title="Copy to clipboard"
    >
      <Icon name={copied() ? "check" : "copy"} size={13} />
      <Show when={props.label}>{copied() ? "Copied" : props.label}</Show>
    </button>
  );
}

export function CodeBlock(props: ParentProps<{ class?: string; copy?: string }>): JSX.Element {
  return (
    <div class={`relative group ${props.class ?? ""}`}>
      <pre class="code-block pr-10">{props.children}</pre>
      <Show when={props.copy}>
        {(copy) => <CopyButton value={copy()} size="sm" class="absolute top-1.5 right-1.5" />}
      </Show>
    </div>
  );
}

// ---------------- Modal (Kobalte Dialog) ----------------
export function Modal(props: ParentProps<{ open: boolean; onOpenChange: (open: boolean) => void; title: string; description?: string; footer?: JSX.Element; size?: "sm" | "md" | "lg" }>): JSX.Element {
  const width = () => (props.size === "sm" ? "440px" : props.size === "lg" ? "760px" : "560px");
  return (
    <DialogPrimitive.Root open={props.open} onOpenChange={props.onOpenChange}>
      <Portal>
        <DialogPrimitive.Overlay class="overlay" />
        <DialogPrimitive.Content class="dialog-content" style={{ width: `min(${width()}, calc(100vw - 2rem))` }}>
          <div class="flex items-start justify-between gap-4 mb-3">
            <div class="min-w-0">
              <DialogPrimitive.Title class="text-[16px] font-semibold">{props.title}</DialogPrimitive.Title>
              <Show when={props.description}>
                <DialogPrimitive.Description class="hint mt-0.5">{props.description}</DialogPrimitive.Description>
              </Show>
            </div>
            <DialogPrimitive.CloseButton class="btn btn-ghost btn-icon" aria-label="Close dialog">
              <Icon name="x" size={16} />
            </DialogPrimitive.CloseButton>
          </div>
          <div>{props.children}</div>
          <Show when={props.footer}>
            <div class="flex flex-wrap justify-end gap-2 mt-5">{props.footer}</div>
          </Show>
        </DialogPrimitive.Content>
      </Portal>
    </DialogPrimitive.Root>
  );
}

// ---------------- Confirm dialog host (Kobalte AlertDialog) ----------------
export function ConfirmHost(): JSX.Element {
  const opts = (): ConfirmOptions | null => pendingConfirm();
  const [typed, setTyped] = createSignal("");
  const close = (value: boolean) => {
    setTyped("");
    resolveConfirm(value);
  };
  const canConfirm = () => {
    const p = opts();
    if (!p) return false;
    if (p.requireText) return typed() === p.requireText;
    return true;
  };
  return (
    <AlertDialogPrimitive.Root open={!!opts()} onOpenChange={(open) => !open && close(false)}>
      <Portal>
        <AlertDialogPrimitive.Overlay class="overlay" />
        <AlertDialogPrimitive.Content class="dialog-content" style={{ width: "min(460px, calc(100vw - 2rem))" }}>
          <AlertDialogPrimitive.Title class="text-[16px] font-semibold">{opts()?.title}</AlertDialogPrimitive.Title>
          <Show when={opts()?.description}>
            <AlertDialogPrimitive.Description class="hint mt-1.5">{opts()?.description}</AlertDialogPrimitive.Description>
          </Show>
          <Show when={opts()?.requireText}>
            <div class="mt-3">
              <label class="label" for="confirm-require-text">
                Type <span class="mono font-semibold">{opts()?.requireText}</span> to confirm
              </label>
              <input
                id="confirm-require-text"
                class="input mono-input"
                autocomplete="off"
                value={typed()}
                onInput={(e) => setTyped(e.currentTarget.value)}
                placeholder={opts()?.requireText}
              />
            </div>
          </Show>
          <div class="flex flex-wrap justify-end gap-2 mt-5">
            <button type="button" class="btn" onClick={() => close(false)}>
              {opts()?.cancelLabel ?? "Cancel"}
            </button>
            <button
              type="button"
              class={`btn ${opts()?.danger ? "btn-danger-solid" : "btn-primary"}`}
              disabled={!canConfirm()}
              onClick={() => close(true)}
                    >
              {opts()?.confirmLabel ?? "Confirm"}
            </button>
          </div>
        </AlertDialogPrimitive.Content>
      </Portal>
    </AlertDialogPrimitive.Root>
  );
}

// ---------------- Toasts ----------------
export function ToastHost(): JSX.Element {
  return (
    <div class="toast-region" aria-live="polite" aria-atomic="false">
      <For each={toasts()}>
        {(t) => (
          <div class="toast" data-kind={t.kind} role={t.kind === "error" ? "alert" : "status"}>
            <div class="mt-0.5" style={{ color: t.kind === "error" ? "var(--ctp-red)" : t.kind === "success" ? "var(--ctp-green)" : "var(--ctp-blue)" }}>
              <Icon name={t.kind === "error" ? "alert" : t.kind === "success" ? "check" : "info"} size={16} />
            </div>
            <div class="flex-1 min-w-0">
              <div class="font-semibold text-[13px]">{t.title}</div>
              <Show when={t.message}>
                <div class="hint mt-0.5 break-words">{t.message}</div>
              </Show>
            </div>
            <button type="button" class="btn btn-ghost btn-sm" style={{ width: "26px", height: "26px", padding: 0 }} onClick={() => dismissToast(t.id)} aria-label="Dismiss notification">
              <Icon name="x" size={13} />
            </button>
          </div>
        )}
      </For>
    </div>
  );
}

