import { Show, type JSX, type ParentProps } from "solid-js";
import * as PopoverPrimitive from "@kobalte/core/popover";
import { Icon, type IconName } from "./icons";
import { Link } from "./Link";
import { location } from "../lib/location";
import { CompactThemePicker } from "./ThemePicker";
import { can, meta, sessionUser } from "../lib/session";

interface NavDef {
  name: "overview" | "new-service" | "settings";
  label: string;
  href: string;
  icon: IconName;
}

const NAV: NavDef[] = [
  { name: "overview", label: "Overview", href: "/", icon: "grid" },
  { name: "new-service", label: "New service", href: "/services/new", icon: "plus" },
  { name: "settings", label: "Settings", href: "/settings", icon: "settings" },
];

function isActive(current: string, navName: string): boolean {
  if (current === "app" || current === "game") return navName === "overview";
  if (["new-service", "new-app", "game-new", "game-loader", "game-install"].includes(current)) return navName === "new-service";
  return current === navName;
}

function ThemeButton(props: { placement?: "right-end" | "bottom-end"; compact?: boolean }): JSX.Element {
  return (
    <PopoverPrimitive.Root placement={props.placement ?? "right-end"} gutter={10}>
      <PopoverPrimitive.Trigger class="btn btn-ghost btn-sm w-full justify-start" aria-label="Change theme">
        <span class="flex items-center gap-2 w-full">
          <Icon name="palette" size={16} />
          <span>Theme</span>
        </span>
      </PopoverPrimitive.Trigger>
      <PopoverPrimitive.Portal>
        <PopoverPrimitive.Content class="popover-content" style={{ width: "270px" }}>
          <PopoverPrimitive.Title class="sr-only">Theme settings</PopoverPrimitive.Title>
          <CompactThemePicker />
        </PopoverPrimitive.Content>
      </PopoverPrimitive.Portal>
    </PopoverPrimitive.Root>
  );
}

export function Layout(props: ParentProps<{ onLogout: () => void }>): JSX.Element {
  const routeName = () => location().route.name;
  const username = () => sessionUser()?.username ?? "user";
  const roleLabel = () => (sessionUser()?.role === "admin" ? "admin" : "sub-user");
  const version = () => meta()?.version ?? "";
  const visibleNav = () => NAV.filter((item) => item.name !== "new-service" || can("can_manage_services"));

  return (
    <div class="shell">
      <aside class="sidebar" aria-label="Primary">
        <div class="sidebar-brand">
          <div class="brand-mark" aria-hidden="true">
            K
          </div>
          <div class="min-w-0">
            <div class="text-[15px] font-bold tracking-tight leading-tight">Kriel</div>
            <div class="text-[11px] mono" style={{ color: "var(--text-faint)" }}>
              service host {version() && `· v${version()}`}
            </div>
          </div>
        </div>

        <nav class="flex flex-col gap-1 flex-1" aria-label="Main navigation">
          <div class="section-label px-2.5 pt-2 pb-1">Manage</div>
          {visibleNav().filter((item) => item.name !== "settings").map((item) => (
            <Link
              href={item.href}
              class="nav-item"
              aria-current={isActive(routeName(), item.name) ? "page" : undefined}
              title={item.label}
            >
              <span class="flex items-center gap-2.5 w-full">
                <Icon name={item.icon} size={16} />
                {item.label}
              </span>
            </Link>
          ))}
          <div class="section-label px-2.5 pt-4 pb-1">System</div>
          <Link
            href="/settings"
            class="nav-item"
            aria-current={routeName() === "settings" ? "page" : undefined}
            title="Settings"
          >
            <span class="flex items-center gap-2.5 w-full">
              <Icon name="settings" size={16} />
              Settings
            </span>
          </Link>
        </nav>

        <div class="flex flex-col gap-2 pt-3 mt-3" style={{ "border-top": "1px solid var(--border)" }}>
          <ThemeButton />
          <div class="flex items-center gap-2 px-1">
            <div
              class="grid place-items-center w-8 h-8 rounded-lg text-[12px] font-bold shrink-0"
              style={{ background: "var(--accent-soft)", color: "var(--accent)", border: "1px solid var(--accent-border)" }}
              aria-hidden="true"
            >
              {username().slice(0, 1).toUpperCase()}
            </div>
            <div class="min-w-0 flex-1">
              <div class="text-[12.5px] font-semibold truncate">{username()}</div>
              <div class="text-[11px]" style={{ color: "var(--text-faint)" }}>
                {roleLabel()}
              </div>
            </div>
            <button
              type="button"
              class="btn btn-ghost btn-icon"
              onClick={props.onLogout}
              title="Sign out"
              aria-label="Sign out"
            >
              <Icon name="logout" size={15} />
            </button>
          </div>
        </div>
      </aside>

      <div class="main">
        <header class="mobile-topbar">
          <Link href="/" class="flex items-center gap-2.5" aria-current={undefined}>
            <div class="brand-mark" style={{ width: "30px", height: "30px", "font-size": "15px" }} aria-hidden="true">
              K
            </div>
            <span class="font-bold text-[15px]">Kriel</span>
          </Link>
          <div class="flex items-center gap-1.5">
            <PopoverPrimitive.Root placement="bottom-end" gutter={8}>
              <PopoverPrimitive.Trigger class="btn btn-ghost btn-icon" aria-label="Change theme">
                <span class="grid place-items-center w-full h-full">
                  <Icon name="palette" size={17} />
                </span>
              </PopoverPrimitive.Trigger>
              <PopoverPrimitive.Portal>
                <PopoverPrimitive.Content class="popover-content" style={{ width: "270px" }}>
                  <PopoverPrimitive.Title class="sr-only">Theme settings</PopoverPrimitive.Title>
                  <CompactThemePicker />
                </PopoverPrimitive.Content>
              </PopoverPrimitive.Portal>
            </PopoverPrimitive.Root>
            <button
              type="button"
              class="btn btn-ghost btn-icon"
              onClick={props.onLogout}
              aria-label="Sign out"
              title="Sign out"
            >
              <Icon name="logout" size={17} />
            </button>
          </div>
        </header>

        <main class="flex-1" id="main-content">
          {props.children}
        </main>

        <nav class="mobile-nav" aria-label="Mobile navigation">
          {visibleNav().map((item) => (
            <Link
              href={item.href}
              class="mobile-nav-item"
              aria-current={isActive(routeName(), item.name) ? "page" : undefined}
            >
              <span class="flex flex-col items-center gap-0.5 px-3 py-0.5">
                <Icon name={item.icon} size={19} />
                <span>{item.label}</span>
              </span>
            </Link>
          ))}
        </nav>
      </div>
    </div>
  );
}

export function PageHeader(props: { title: string; subtitle?: string | JSX.Element; actions?: JSX.Element; eyebrow?: JSX.Element }): JSX.Element {
  return (
    <div class="page-header">
      <div class="min-w-0">
        <Show when={props.eyebrow}>
          <div class="mb-1.5">{props.eyebrow}</div>
        </Show>
        <h1 class="page-title">{props.title}</h1>
        <Show when={props.subtitle}>
          <p class="hint mt-1 max-w-2xl">{props.subtitle}</p>
        </Show>
      </div>
      <Show when={props.actions}>
        <div class="flex flex-wrap items-center gap-2">{props.actions}</div>
      </Show>
    </div>
  );
}
