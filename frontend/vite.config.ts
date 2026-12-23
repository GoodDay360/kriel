import { defineConfig } from "vite";
import solid from "vite-plugin-solid";
import tailwindcss from "@tailwindcss/vite";
import webfontDownload from "vite-plugin-webfont-dl";

export default defineConfig(() => {
  // Dev/preview server only: proxy /api (REST + SSE) to the local Kriel backend.
  // Production reads the API origin from VITE_API_BASE_URL via src/lib/env.ts.
  const proxy = {
    "/api": {
      target: "http://127.0.0.1:8080",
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
