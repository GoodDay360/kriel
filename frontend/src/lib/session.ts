import { createSignal } from "solid-js";
import type { Meta, User } from "./types";
import { setCsrfToken } from "./api";

const [sessionUser, setSessionUser] = createSignal<User | null>(null);
const [meta, setMeta] = createSignal<Meta | null>(null);

export { sessionUser, meta, setMeta };

export function applyAuth(user: User, csrfToken: string): void {
  setCsrfToken(csrfToken);
  setSessionUser(user);
}

export function clearAuth(): void {
  setCsrfToken(null);
  setSessionUser(null);
}
