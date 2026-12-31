// @vitest-environment happy-dom
import { afterAll, beforeAll, describe, expect, it, vi } from "vitest";
import { render } from "solid-js/web";
import App from "./App";
import { initThemeRuntime } from "./lib/themeRuntime";

const meta = {
  version: "0.1.0",
  setup_required: false,
  authenticated: true,
  features: {
    platform: "linux",
    arch: "x86_64",
    run_as_user: true,
    resource_limits: true,
    limits_kind: "cgroup_v2",
    systemd_import: true,
    cgroup_v2: true,
  },
  defaults: {
    public_port_range: [8000, 9000],
    internal_port_range: [10000, 11000],
    next_public_port: 8001,
    keep_releases: 5,
    max_upload_size: 100000000,
    idle_timeout_secs: 600,
    start_timeout_secs: 30,
  },
  data_dir: "/var/lib/kriel",
  firewall: {
    public_range_command: "ufw allow 8000:9000/tcp",
    other_commands: [{ name: "Dashboard", command: "ufw allow 8080/tcp" }],
    dashboard_note: "Keep the dashboard port restricted.",
  },
  env_file_path: "/etc/kriel/.env",
};

const summary = {
  id: "app1",
  name: "demo-app",
  public_port: 8001,
  internal_port: 10001,
  proxy_mode: "http",
  idle_sleep: true,
  idle_timeout_secs: 600,
  desired_state: "running",
  health_type: "tcp",
  runtime: {
    state: "healthy",
    reason: null,
    since: Date.now() - 10000,
    pid: 1234,
    started_at: Date.now() - 60000,
    ready_at: Date.now() - 59000,
    uptime_secs: 60,
    cold_start_ms: 123,
    current_release_id: "rel1",
    current_release_version: 1,
    restart_count: 0,
    proxy_error: null,
  },
  public_port_in_range: true,
  port_warning: null,
  requests_per_sec: 1.5,
  memory_bytes: 12345678,
  cpu_pct: 2.5,
  active_connections: 3,
};

const detail = {
  ...summary,
  args_template: "--port {port}",
  env_port_var: "PORT",
  command: null,
  working_dir: null,
  data_dir: "/var/lib/kriel/apps/app1",
  data_dir_env: "KRIEL_APP_DATA_DIR",
  website: "https://example.com",
  health_path: null,
  health_interval_secs: 5,
  health_timeout_secs: 2,
  health_failure_threshold: 3,
  restart_policy: "on-failure",
  start_timeout_secs: 30,
  grace_secs: 10,
  run_as_user: null,
  limits: { memory_mb: null, cpu_quota_pct: null },
  env_file_present: false,
  feature_notes: [],
  created_at: Date.now() - 100000,
  updated_at: Date.now() - 50000,
};

const metricPoint = (ts: number) => ({
  ts,
  resolution: 10,
  req_count: 10,
  err_count: 1,
  bytes_in: 1000,
  bytes_out: 2000,
  active_conns: 2,
  status: { "200": 9, "500": 1 },
  lat_p50: 5,
  lat_p95: 20,
  lat_p99: 50,
  cpu_pct: 12,
  mem_bytes: 1024 * 1024,
  open_fds: 10,
  threads: 4,
  uptime_secs: 100,
  starts: 1,
  cold_start_ms: 100,
  sleep_events: 0,
  wake_events: 0,
});

const hostPoint = (ts: number) => ({
  ts,
  resolution: 10,
  cpu_pct: 15,
  mem_used_bytes: 1000,
  mem_total_bytes: 4000,
  disk_used_bytes: 500,
  disk_total_bytes: 2000,
  load1: 0.4,
  temp_c: 42,
});

function response(data: unknown): Response {
  return new Response(JSON.stringify(data), { status: 200, headers: { "Content-Type": "application/json" } });
}

function mockFetch(input: RequestInfo | URL): Promise<Response> {
  const url = typeof input === "string" ? input : input instanceof URL ? input.href : input.url;
  const now = Date.now();
  if (url.includes("/api/meta")) return Promise.resolve(response(meta));
  if (url.includes("/api/auth/me"))
    return Promise.resolve(
      response({
        user: {
          username: "admin",
          role: "admin",
          can_manage_users: true,
          can_delete_services: true,
          can_manage_services: true,
          can_manage_game_files: true,
          can_manage_tokens: true,
          can_manage_system: true,
        },
        csrf_token: "csrf",
      }),
    );
  if (url.includes("/api/users")) return Promise.resolve(response([]));
  if (url.includes("/api/stream")) {
    const host = { ...hostPoint(now), uptime_secs: 1234, app_count: 1, running_count: 1 };
    delete (host as Record<string, unknown>).resolution;
    const body = `event: snapshot\ndata: ${JSON.stringify({ host, apps: [summary] })}\n\n`;
    return Promise.resolve(new Response(body, { status: 200, headers: { "Content-Type": "text/event-stream" } }));
  }
  if (/\/api\/apps\/app1\/metrics/.test(url)) {
    return Promise.resolve(
      response({
        app_id: "app1",
        resolution: 10,
        from: now - 60000,
        to: now,
        app: [metricPoint(now - 20000), metricPoint(now - 10000), metricPoint(now)],
        host: [hostPoint(now - 20000), hostPoint(now - 10000), hostPoint(now)],
      }),
    );
  }
  if (/\/api\/apps\/app1\/logs\/stream/.test(url)) {
    const body = `event: ready\ndata: {}\n\nevent: log\ndata: ${JSON.stringify({ seq: 1, ts: now, app_id: "app1", stream: "stdout", line: "hello from smoke test" })}\n\n`;
    return Promise.resolve(new Response(body, { status: 200, headers: { "Content-Type": "text/event-stream" } }));
  }
  if (/\/api\/apps\/app1\/logs/.test(url)) return Promise.resolve(response([]));
  if (/\/api\/apps\/app1\/events/.test(url)) return Promise.resolve(response([]));
  if (/\/api\/apps\/app1\/deploys/.test(url)) return Promise.resolve(response([]));
  if (/\/api\/apps\/app1\/releases/.test(url)) return Promise.resolve(response([]));
  if (/\/api\/apps\/app1\/env/.test(url)) return Promise.resolve(response([]));
  if (/\/api\/apps\/app1/.test(url)) return Promise.resolve(response(detail));
  if (/\/api\/audit/.test(url)) return Promise.resolve(response([]));
  if (/\/api\/settings\/env/.test(url))
    return Promise.resolve(
      response({
        env_file_path: "/etc/kriel/.env",
        restart_note: "Restart Kriel to apply backend settings.",
        values: [
          { key: "KRIEL_SERVER_HOST", value: "127.0.0.1", secret: false, masked: false, description: "Server bind host" },
          { key: "KRIEL_SERVER_PORT", value: "8080", secret: false, masked: false, description: "Server bind port" },
          { key: "KRIEL_SECRET_KEY", value: "••••••••", secret: true, masked: true, description: "Encryption key" },
        ],
      }),
    );
  if (/\/api\/tokens/.test(url)) return Promise.resolve(response([]));
  if (/\/api\/update/.test(url))
    return Promise.resolve(
      response({
        current_version: "0.1.0",
        latest_version: "0.1.0",
        update_available: false,
        can_install: false,
        installing: false,
        asset_name: null,
        asset_size: null,
        release_url: "https://github.com/GoodDay360/kriel/releases/tag/v0.1.0",
        published_at: new Date(now).toISOString(),
        release_notes: "",
        checked_at: now,
        auto_update: "check",
        install_note: null,
        error: null,
      }),
    );
  if (/\/api\/fs\/list/.test(url)) return Promise.resolve(response({ path: null, parent: null, roots: ["/srv"], entries: [] }));
  if (/\/api\/games\/meta/.test(url))
    return Promise.resolve(
      response({
        games: [{ id: "minecraft", name: "Minecraft", description: "Minecraft Java Edition", loader: "fabric", available: true }],
        roots: ["/srv/game-servers"],
        default_root: "/srv/game-servers",
        platform: "linux",
        arch: "x86_64",
        java_provider: "BellSoft Liberica JRE",
        java_note: "Liberica",
      }),
    );
  if (/\/api\/games\/minecraft\/versions/.test(url)) return Promise.resolve(response({ versions: [], recommended: null }));
  if (/\/api\/games(\?|$)/.test(url)) return Promise.resolve(response([]));
  if (/\/api\/apps/.test(url)) return Promise.resolve(response([summary]));
  return Promise.resolve(response({}));
}

async function flush() {
  for (let i = 0; i < 8; i++) await new Promise((r) => setTimeout(r, 10));
}

async function go(path: string) {
  window.history.pushState(null, "", path);
  window.dispatchEvent(new PopStateEvent("popstate"));
  await flush();
}

describe("app smoke", () => {
  let root: HTMLDivElement;
  let dispose: () => void;

  beforeAll(async () => {
    vi.stubGlobal("fetch", mockFetch as unknown as typeof fetch);
    // happy-dom has no canvas implementation; give uPlot a no-op 2D context.
    const ctxStub = new Proxy(
      { canvas: { width: 600, height: 200 } },
      {
        get(target, prop) {
          if (prop in target) return (target as Record<PropertyKey, unknown>)[prop];
          if (prop === "measureText") return () => ({ width: 10 });
          if (prop === "createLinearGradient" || prop === "createRadialGradient") return () => ({ addColorStop() {} });
          if (prop === "getImageData") return () => ({ data: new Uint8ClampedArray(4) });
          return () => undefined;
        },
        set(target, prop, value) {
          (target as Record<PropertyKey, unknown>)[prop] = value;
          return true;
        },
      },
    );
    HTMLCanvasElement.prototype.getContext = (() => ctxStub) as unknown as typeof HTMLCanvasElement.prototype.getContext;
    if (!(globalThis as Record<string, unknown>).Path2D) {
      vi.stubGlobal(
        "Path2D",
        class {
          addPath() {}
          moveTo() {}
          lineTo() {}
          rect() {}
          arc() {}
          closePath() {}
        },
      );
    }
    if (!(globalThis as Record<string, unknown>).ResizeObserver) {
      vi.stubGlobal(
        "ResizeObserver",
        class {
          observe() {}
          unobserve() {}
          disconnect() {}
        },
      );
    }
    window.history.replaceState(null, "", "/");
    initThemeRuntime();
    root = document.createElement("div");
    document.body.appendChild(root);
    dispose = render(() => <App />, root);
    await flush();
  });

  afterAll(() => {
    dispose();
    root.remove();
    vi.unstubAllGlobals();
  });

  it("renders the overview", () => {
    expect(root.textContent).toContain("Overview");
    expect(root.textContent).toContain("demo-app");
    expect(root.textContent).toContain("Host CPU");
  });

  it("renders app detail tabs", async () => {
    await go("/apps/app1");
    expect(root.textContent).toContain("Runtime");
    const site = root.querySelector('a[href="https://example.com"]') as HTMLAnchorElement | null;
    expect(site).not.toBeNull();
    expect(site!.textContent).toContain("https://example.com");
    expect(site!.getAttribute("target")).toBe("_blank");
    await go("/apps/app1?tab=metrics");
    expect(root.textContent).toContain("Requests");
    expect(root.textContent).toContain("Status codes");
    await go("/apps/app1?tab=logs");
    expect(root.textContent).toContain("Pause");
    expect(root.textContent).toContain("hello from smoke test");
    await go("/apps/app1?tab=deploys");
    expect(root.textContent).toContain("Deploy a release");
    expect(root.textContent).toContain("Releases");
    await go("/apps/app1?tab=settings");
    expect(root.textContent).toContain("Configuration");
    expect(root.textContent).toContain("Environment variables");
    expect(root.textContent).toContain("Website");
    const siteInput = root.querySelector('input#s-website') as HTMLInputElement | null;
    expect(siteInput).not.toBeNull();
    expect(siteInput!.value).toBe("https://example.com");
    await go("/apps/app1?tab=events");
    expect(root.textContent).toContain("State history");
    expect(root.textContent).toContain("Audit entries for this app");
  });

  it("switches accent via the theme popover and persists it", async () => {
    window.localStorage.clear();
    const trigger = root.querySelector('button[aria-label="Change theme"]') as HTMLButtonElement | null;
    expect(trigger).not.toBeNull();
    trigger!.dispatchEvent(new MouseEvent("click", { bubbles: true }));
    await flush();
    const swatch = document.querySelector('button[aria-label="Green accent"]') as HTMLButtonElement | null;
    expect(swatch).not.toBeNull();
    swatch!.dispatchEvent(new MouseEvent("click", { bubbles: true }));
    await flush();
    expect(document.documentElement.dataset.accent).toBe("green");
    expect(JSON.parse(window.localStorage.getItem("kriel.theme") ?? "{}")).toMatchObject({ accent: "green" });
    // close popover by pressing Escape
    document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    await flush();
    // restore default accent so later screenshots/tests are deterministic
    window.localStorage.clear();
    const settingsLink = root.querySelector('a[href="/settings"]') as HTMLAnchorElement | null;
    settingsLink?.dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true, button: 0 }));
    await flush();
  });

  it("renders new app and settings pages (removed systemd import page is not found)", async () => {
    // Settings must appear only once in the desktop sidebar (under System, not also under Manage).
    const sidebar = root.querySelector('aside.sidebar');
    const settingsLinks = [...(sidebar?.querySelectorAll('a[href="/settings"]') ?? [])];
    expect(settingsLinks.length).toBe(1);
    await go("/apps/new");
    expect(root.textContent).toContain("New App Service");
    expect(root.textContent).toContain("Single executable");
    await go("/import/systemd");
    expect(root.textContent).toContain("Page not found");
    await go("/settings");
    expect(root.textContent).toContain("Appearance");
    expect(root.textContent).toContain("Kriel updates");
    expect(root.textContent).toContain("Up to date");
    expect(root.textContent).toContain("API tokens");
    expect(root.textContent).toContain("KRIEL_SERVER_HOST");
    expect(root.textContent).toContain("KRIEL_SERVER_PORT");
    expect(root.textContent).toContain("read-only");
  });
});
