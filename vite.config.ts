import vue from "@vitejs/plugin-vue";
import { defineConfig, type Plugin } from "vite";
import { resolve } from "path";
import AutoImport from "unplugin-auto-import/vite";
import { NaiveUiResolver } from "unplugin-vue-components/resolvers";
import Components from "unplugin-vue-components/vite";
import viteCompression from "vite-plugin-compression";
import wasm from "vite-plugin-wasm";

const WEB_PORT = 14558;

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
    watch: {
      ignored: ["**/src-tauri/**"],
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
    // 桌面端资源全部内嵌本地加载，无网络下载瓶颈；stores 分块（含 naive-ui/pixi 等共享依赖）
    // 约 2.2MB，按 Vite 默认 500kB 阈值会产生无关告警，这里放宽阈值。
    // 若后续要优化启动解析耗时，可再对大依赖做动态 import 拆分（注意保持 shim 初始化顺序）。
    chunkSizeWarningLimit: 2300,
    terserOptions: {
      compress: {
        pure_funcs: ["console.log"],
      },
    },
    rollupOptions: {
      input: {
        index: resolve(__dirname, "index.html"),
        "taskbar-lyric": resolve(__dirname, "windows/taskbar-lyric/index.html"),
      },
      output: {
        manualChunks: {
          stores: ["src/stores/data.ts", "src/stores/index.ts"],
          // 保证 shim（install.ts）不依赖 stores 分块，避免 store/env 在 shim 安装前求值
          "media-url": ["src/utils/mediaUrl.ts"],
        },
      },
    },
  },
});
