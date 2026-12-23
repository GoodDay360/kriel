import { createSignal } from "solid-js";

export interface ConfirmOptions {
  title: string;
  description?: string;
  confirmLabel?: string;
  cancelLabel?: string;
  danger?: boolean;
  /** Require typing this text to enable the confirm button. */
  requireText?: string;
}

interface PendingConfirm extends ConfirmOptions {
  resolve: (confirmed: boolean) => void;
}

const [pending, setPending] = createSignal<PendingConfirm | null>(null);
export { pending as pendingConfirm };

/** Imperative accessible confirm dialog. Resolves true when confirmed. */
export function confirmDialog(opts: ConfirmOptions): Promise<boolean> {
  return new Promise((resolve) => {
    const prev = pending();
    if (prev) prev.resolve(false);
    setPending({ ...opts, resolve });
  });
}

export function resolveConfirm(value: boolean): void {
  const p = pending();
  if (!p) return;
  setPending(null);
  p.resolve(value);
}
