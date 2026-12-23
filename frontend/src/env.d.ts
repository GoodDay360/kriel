import "solid-js";
/// <reference types="vite/client" />

interface ImportMetaEnv {
  readonly VITE_API_BASE_URL?: string;
  readonly VITE_DEFAULT_FLAVOR?: string;
  readonly VITE_DEFAULT_ACCENT?: string;
}

interface ImportMeta {
  readonly env: ImportMetaEnv;
}

declare module "solid-js" {
  namespace JSX {
    interface Directives {
      ripple: boolean | undefined;
    }
  }
}
