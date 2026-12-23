import { createSignal } from "solid-js";

export type ToastKind = "success" | "error" | "info";

export interface ToastItem {
  id: number;
  kind: ToastKind;
  title: string;
  message?: string;
}

const [toasts, setToasts] = createSignal<ToastItem[]>([]);
export { toasts };

let nextId = 1;

export function dismissToast(id: number): void {
  setToasts((list) => list.filter((t) => t.id !== id));
}

export function pushToast(kind: ToastKind, title: string, message?: string, durationMs = kind === "error" ? 7000 : 4000): number {
  const id = nextId++;
  setToasts((list) => [...list.slice(-4), { id, kind, title, message }]);
  if (durationMs > 0) {
    setTimeout(() => dismissToast(id), durationMs);
  }
  return id;
}

export function toastError(err: unknown, title = "Something went wrong"): void {
  const message = err instanceof Error ? err.message : typeof err === "string" ? err : "Unexpected error";
  pushToast("error", title, message);
}

export const toast = {
  success: (title: string, message?: string) => pushToast("success", title, message),
  error: (title: string, message?: string) => pushToast("error", title, message),
  info: (title: string, message?: string) => pushToast("info", title, message),
};
