import vue from "@vitejs/plugin-vue";
import { defineConfig, type Plugin } from "vite";
import { resolve } from "path";
import AutoImport from "unplugin-auto-import/vite";
import { NaiveUiResolver } from "unplugin-vue-components/resolvers";
import Components from "unplugin-vue-components/vite";
import viteCompression from "vite-plugin-compression";
import wasm from "vite-plugin-wasm";

const WEB_PORT = 14558;
const SERVER_PORT = 25884;

const crossOriginIsolationHeaders = (): Plugin => ({
  name: "splayer-cross-origin-isolation",
  configureServer(server) {
    server.middlewares.use((req, res, next) => {
      const url = req.url || "";
      const isDesktopLyric =
        url.includes("win=desktop-lyric") ||
        (req.headers.referer && String(req.headers.referer).includes("win=desktop-lyric"));
      if (!isDesktopLyric) {
        res.setHeader("Cross-Origin-Opener-Policy", "same-origin");
        res.setHeader("Cross-Origin-Embedder-Policy", "require-corp");
        res.setHeader("Cross-Origin-Resource-Policy", "cross-origin");
      }
      next();
    });
  },
  configurePreviewServer(server) {
    server.middlewares.use((req, res, next) => {
      const url = req.url || "";
      const isDesktopLyric =
        url.includes("win=desktop-lyric") ||
        (req.headers.referer && String(req.headers.referer).includes("win=desktop-lyric"));
      if (!isDesktopLyric) {
        res.setHeader("Cross-Origin-Opener-Policy", "same-origin");
        res.setHeader("Cross-Origin-Embedder-Policy", "require-corp");
        res.setHeader("Cross-Origin-Resource-Policy", "cross-origin");
      }
      next();
    });
  },
});

export default defineConfig({
  plugins: [
    vue(),
    AutoImport({
      imports: [
        "vue",
        "vue-router",
        "@vueuse/core",
        {
          "naive-ui": ["useDialog", "useMessage", "useNotification", "useLoadingBar"],
        },
      ],
    }),
    Components({
      resolvers: [NaiveUiResolver()],
    }),
    viteCompression(),
    wasm(),
    crossOriginIsolationHeaders(),
  ],
  resolve: {
    alias: {
      "@": resolve(__dirname, "src/"),
      "@emi": resolve(__dirname, "src/types/emi.d.ts"),
      "@shared": resolve(__dirname, "src/types/shared"),
      "@opencc": resolve(__dirname, "vendor/opencc"),
      "@native": resolve(__dirname, "src-tauri/crates"),
      "@windows": resolve(__dirname, "windows"),
    },
  },
  css: {
    preprocessorOptions: {
      scss: {
        silenceDeprecations: ["legacy-js-api"],
      },
    },
  },
  server: {
    port: WEB_PORT,
    strictPort: true,
    proxy: {
      "/api": {
        target: `http://127.0.0.1:${SERVER_PORT}`,
        changeOrigin: true,
        rewrite: (path) => path.replace(/^\/api/, "/api"),
      },
    },
    watch: {
      ignored: ["**/src-tauri/**", "**/server/**"],
    },
  },
  preview: {
    port: WEB_PORT,
  },
  publicDir: "public",
  build: {
    outDir: "dist",
    minify: "terser",
    sourcemap: false,
    terserOptions: {
      compress: {
        pure_funcs: ["console.log"],
      },
    },
    rollupOptions: {
      input: {
        index: resolve(__dirname, "index.html"),
        loading: resolve(__dirname, "web/loading/index.html"),
        "taskbar-lyric": resolve(__dirname, "windows/taskbar-lyric/index.html"),
      },
      output: {
        manualChunks: {
          stores: ["src/stores/data.ts", "src/stores/index.ts"],
        },
      },
    },
  },
});
