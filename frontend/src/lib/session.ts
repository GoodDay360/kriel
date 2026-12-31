import { createSignal } from "solid-js";
import type { Meta, User, UserPermissions } from "./types";
import { setCsrfToken } from "./api";

const [sessionUser, setSessionUser] = createSignal<User | null>(null);
const [meta, setMeta] = createSignal<Meta | null>(null);

export { sessionUser, meta, setMeta };

export function can(permission: keyof UserPermissions): boolean {
  return sessionUser()?.[permission] === true;
}

export function applyAuth(user: User, csrfToken: string): void {
  setCsrfToken(csrfToken);
  setSessionUser(user);
}

export function clearAuth(): void {
  setCsrfToken(null);
  setSessionUser(null);
}
