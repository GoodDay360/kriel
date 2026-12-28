import { createSignal, ErrorBoundary, Match, onCleanup, onMount, Show, Switch } from "solid-js";
import { QueryClientProvider } from "@tanstack/solid-query";
import { ApiError, errorMessage, setUnauthorizedHandler } from "./lib/api";
import { getMe, getMeta, postLogout } from "./lib/endpoints";
import { clearAuth, applyAuth, meta, setMeta } from "./lib/session";
import { queryClient } from "./lib/queryClient";
import { startLiveStream, stopLiveStream } from "./lib/live";
import { listenPopState, location } from "./lib/location";
import type { AppRoute } from "./lib/router";
import type { AuthResponse } from "./lib/types";
import { Layout } from "./components/Layout";
import { ConfirmHost, ErrorBox, Spinner, ToastHost } from "./components/ui";
import { LoginPage, SetupPage } from "./pages/Auth";
import { OverviewPage } from "./pages/Overview";
import { AppDetailPage } from "./pages/AppDetail";
import { NewAppPage } from "./pages/NewApp";
import { NewServicePage } from "./pages/NewService";
import { GameNewPage } from "./pages/GameNew";
import { GameLoaderPage } from "./pages/GameLoader";
import { GameInstallPage } from "./pages/GameInstall";
import { GameDetailPage } from "./pages/GameDetail";
import { SettingsPage } from "./pages/Settings";
import { Link } from "./components/Link";

type Phase = "loading" | "boot-error" | "setup" | "login" | "ready";

function LoadingScreen(): any {
  return (
    <div class="auth-shell">
      <div class="flex flex-col items-center gap-3">
        <div class="brand-mark" aria-hidden="true">
          K
        </div>
        <div class="flex items-center gap-2 hint">
          <Spinner /> Connecting to Kriel…
        </div>
      </div>
    </div>
  );
}

function NotFoundPage(): any {
  return (
    <div class="page">
      <div class="card card-pad flex flex-col items-center text-center gap-2 py-14">
        <div class="mono text-[13px]" style={{ color: "var(--text-faint)" }}>
          404
        </div>
        <h1 class="text-[20px] font-bold">Page not found</h1>
        <p class="hint max-w-sm">That route does not exist. It may have been moved, or the app is gone.</p>
        <Link href="/" class="btn btn-primary mt-2">
          Back to overview
        </Link>
      </div>
    </div>
  );
}

function App(): any {
  const [phase, setPhase] = createSignal<Phase>("loading");
  const [bootError, setBootError] = createSignal<string | null>(null);

  const onAuthenticated = (resp: AuthResponse) => {
    applyAuth(resp.user, resp.csrf_token);
    const m = meta();
    if (m) setMeta({ ...m, setup_required: false, authenticated: true });
    queryClient.clear();
    setPhase("ready");
    startLiveStream();
  };

  const boot = async () => {
    setPhase("loading");
    setBootError(null);
    try {
      const m = await getMeta();
      setMeta(m);
      if (m.setup_required) {
        setPhase("setup");
        return;
      }
      try {
        const me = await getMe();
        applyAuth(me.user, me.csrf_token);
        setPhase("ready");
        startLiveStream();
      } catch (err) {
        if (err instanceof ApiError && err.status === 401) {
          setPhase("login");
        } else {
          throw err;
        }
      }
    } catch (err) {
      setBootError(errorMessage(err));
      setPhase("boot-error");
    }
  };

  const logout = async () => {
    try {
      await postLogout();
    } catch {
      /* clear locally even if the server call failed */
    }
    clearAuth();
    stopLiveStream();
    queryClient.clear();
    setPhase("login");
  };

  onMount(() => {
    const stopPop = listenPopState();
    setUnauthorizedHandler(() => {
      if (phase() !== "ready") return;
      clearAuth();
      stopLiveStream();
      queryClient.clear();
      setPhase("login");
      import("./lib/toast").then(({ toast }) => toast.info("Session expired", "Please sign in again."));
    });
    void boot();
    onCleanup(() => {
      stopPop();
      setUnauthorizedHandler(null);
      stopLiveStream();
    });
  });

  const route = () => location().route;

  return (
    <QueryClientProvider client={queryClient}>
      <Show when={phase() === "loading"}>
        <LoadingScreen />
      </Show>
      <Show when={phase() === "boot-error"}>
        <div class="auth-shell">
          <div class="card auth-card">
            <div class="flex items-center gap-3 mb-4">
              <div class="brand-mark" aria-hidden="true">
                K
              </div>
              <div class="font-bold">Kriel</div>
            </div>
            <ErrorBox title="Cannot reach the backend" message={bootError() ?? "Unknown error"} onRetry={() => void boot()} />
            <p class="hint mt-3">
              Check that the Kriel backend is running and that <code>VITE_API_BASE_URL</code> (or the reverse proxy /api route) points at it.
            </p>
          </div>
        </div>
      </Show>
      <Show when={phase() === "setup"}>
        <SetupPage onDone={onAuthenticated} />
      </Show>
      <Show when={phase() === "login"}>
        <LoginPage onDone={onAuthenticated} />
      </Show>
      <Show when={phase() === "ready"}>
        <Layout onLogout={() => void logout()}>
          <ErrorBoundary
            fallback={(err, reset) => (
              <div class="page">
                <ErrorBox
                  title="Something broke while rendering this page"
                  message={err instanceof Error ? err.message : String(err)}
                  onRetry={reset}
                />
              </div>
            )}
          >
            <Switch>
              <Match when={route().name === "overview"}>
                <OverviewPage />
              </Match>
              <Match when={route().name === "new-service"}>
                <NewServicePage />
              </Match>
              <Match when={route().name === "new-app"}>
                <NewAppPage />
              </Match>
              <Match when={route().name === "game-new"}>
                <GameNewPage />
              </Match>
              <Match when={route().name === "game-loader"}>
                <Show when={route().name === "game-loader" ? (route() as { game: string }).game : undefined} keyed>
                  {(game) => <GameLoaderPage game={game} />}
                </Show>
              </Match>
              <Match when={route().name === "game-install"}>
                <Show when={route().name === "game-install" ? (route() as { game: string; loader: string }) : undefined} keyed>
                  {(r) => <GameInstallPage game={r.game} loader={r.loader} />}
                </Show>
              </Match>
              <Match when={route().name === "game"}>
                <Show when={route().name === "game" ? (route() as { id: string }).id : undefined} keyed>
                  {(id) => <GameDetailPage id={id} />}
                </Show>
              </Match>
              <Match when={route().name === "settings"}>
                <SettingsPage />
              </Match>
              <Match when={route().name === "app"}>
                <Show when={route().name === "app" ? (route() as AppRoute).id : undefined} keyed>
                  {(id) => <AppDetailPage id={id} />}
                </Show>
              </Match>
              <Match when={route().name === "not-found"}>
                <NotFoundPage />
              </Match>
            </Switch>
          </ErrorBoundary>
        </Layout>
      </Show>
      <ConfirmHost />
      <ToastHost />
    </QueryClientProvider>
  );
}

export default App;
