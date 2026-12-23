import { defineConfig, loadEnv } from "vite";
import solid from "vite-plugin-solid";
import tailwindcss from "@tailwindcss/vite";
import webfontDownload from "vite-plugin-webfont-dl";

export default defineConfig(({ mode }) => {
  // loadEnv is only used here (outside src) for the dev proxy target.
  // The app itself reads env exclusively through src/lib/env.ts.
  const fileEnv = loadEnv(mode, process.cwd(), "VITE_");
  const proxyTarget = fileEnv.VITE_DEV_PROXY_TARGET || "http://127.0.0.1:8080";

  const proxy = {
    "/api": {
      target: proxyTarget,
      changeOrigin: true,
      // Required for SSE streaming through the dev proxy.
      configure: () => {},
    },
  };

  return {
    plugins: [
      solid(),
      tailwindcss(),
      webfontDownload(undefined, {
        // Inline @font-face declarations with hashed local font URLs.
        injectAsStyleTag: true,
        cache: true,
        throwError: false,
      }),
    ],
    server: {
      port: 5173,
      host: true,
      proxy,
    },
    preview: {
      port: 4173,
      proxy,
    },
    build: {
      target: "es2022",
      sourcemap: false,
      chunkSizeWarningLimit: 900,
    },
    test: {
      include: ["src/**/*.test.ts"],
      environment: "node",
    },
  };
});
