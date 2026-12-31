import { createSignal, Show } from "solid-js";
import { ApiError } from "../lib/api";
import { postLogin, postSetup } from "../lib/endpoints";
import type { AuthResponse } from "../lib/types";
import { Button, Field } from "../components/ui";
import { Icon } from "../components/icons";

function AuthShell(props: { children: any; title: string; subtitle: string }): any {
  return (
    <div class="auth-shell">
      <div class="auth-bg-grid" />
      <div class="card auth-card">
        <div class="flex items-center gap-3 mb-5">
          <div class="brand-mark" aria-hidden="true">
            K
          </div>
          <div>
            <div class="text-[17px] font-bold tracking-tight leading-tight">Kriel</div>
            <div class="text-[11px] mono" style={{ color: "var(--text-faint)" }}>
              app host dashboard
            </div>
          </div>
        </div>
        <h1 class="text-[20px] font-bold tracking-tight">{props.title}</h1>
        <p class="hint mt-1 mb-5">{props.subtitle}</p>
        {props.children}
      </div>
    </div>
  );
}

export function LoginPage(props: { onDone: (resp: AuthResponse) => void }): any {
  const [username, setUsername] = createSignal("");
  const [password, setPassword] = createSignal("");
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal<string | null>(null);

  const submit = async (e: Event) => {
    e.preventDefault();
    if (!username().trim() || !password()) {
      setError("Enter your username and password.");
      return;
    }
    setBusy(true);
    setError(null);
    try {
      const resp = await postLogin(username().trim(), password());
      props.onDone(resp);
    } catch (err) {
      if (err instanceof ApiError && err.status === 429) {
        setError(`${err.message || "Too many failed attempts."} Wait a few minutes before trying again.`);
      } else if (err instanceof ApiError && err.status === 401) {
        setError("Invalid username or password.");
      } else {
        setError(err instanceof Error ? err.message : "Login failed");
      }
    } finally {
      setBusy(false);
    }
  };

  return (
    <AuthShell title="Sign in" subtitle="Use your Kriel account. Sub-users sign in with the username and password your admin gave you.">
      <form onSubmit={submit} class="flex flex-col gap-3.5" noValidate>
        <Field label="Username" for="login-username">
          <input
            id="login-username"
            class="input"
            autocomplete="username"
            autofocus
            value={username()}
            onInput={(e) => setUsername(e.currentTarget.value)}
            placeholder="admin"
            required
          />
        </Field>
        <Field label="Password" for="login-password">
          <input
            id="login-password"
            type="password"
            class="input"
            autocomplete="current-password"
            value={password()}
            onInput={(e) => setPassword(e.currentTarget.value)}
            placeholder="••••••••"
            required
          />
        </Field>
        <Show when={error()}>
          <div class="callout callout-danger" role="alert">
            <Icon name="alert" size={15} class="mt-0.5 shrink-0" />
            <span>{error()}</span>
          </div>
        </Show>
        <Button type="submit" variant="primary" size="lg" loading={busy()} class="mt-1 w-full">
          Sign in
        </Button>
      </form>
    </AuthShell>
  );
}

export function SetupPage(props: { onDone: (resp: AuthResponse) => void }): any {
  const [username, setUsername] = createSignal("admin");
  const [password, setPassword] = createSignal("");
  const [confirm, setConfirm] = createSignal("");
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal<string | null>(null);

  const submit = async (e: Event) => {
    e.preventDefault();
    if (username().trim().length < 1) {
      setError("Choose a username.");
      return;
    }
    if (password().length < 8) {
      setError("Password must be at least 8 characters.");
      return;
    }
    if (password() !== confirm()) {
      setError("Passwords do not match.");
      return;
    }
    setBusy(true);
    setError(null);
    try {
      const resp = await postSetup(username().trim(), password());
      props.onDone(resp);
    } catch (err) {
      setError(err instanceof Error ? err.message : "Setup failed");
    } finally {
      setBusy(false);
    }
  };

  return (
    <AuthShell
      title="Set up Kriel"
      subtitle="This is a fresh instance. Create the administrator account to get started."
    >
      <form onSubmit={submit} class="flex flex-col gap-3.5" noValidate>
        <Field label="Admin username" for="setup-username">
          <input
            id="setup-username"
            class="input"
            autocomplete="username"
            value={username()}
            onInput={(e) => setUsername(e.currentTarget.value)}
            required
          />
        </Field>
        <Field label="Password" hint="At least 8 characters." for="setup-password">
          <input
            id="setup-password"
            type="password"
            class="input"
            autocomplete="new-password"
            value={password()}
            onInput={(e) => setPassword(e.currentTarget.value)}
            required
          />
        </Field>
        <Field label="Confirm password" for="setup-confirm">
          <input
            id="setup-confirm"
            type="password"
            class="input"
            autocomplete="new-password"
            value={confirm()}
            onInput={(e) => setConfirm(e.currentTarget.value)}
            required
          />
        </Field>
        <Show when={error()}>
          <div class="callout callout-danger" role="alert">
            <Icon name="alert" size={15} class="mt-0.5 shrink-0" />
            <span>{error()}</span>
          </div>
        </Show>
        <Button type="submit" variant="primary" size="lg" loading={busy()} class="mt-1 w-full">
          Create account
        </Button>
      </form>
    </AuthShell>
  );
}
