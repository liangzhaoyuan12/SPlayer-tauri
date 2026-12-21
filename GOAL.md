# SPlayer Electron → Tauri 2 迁移实施规范（GOAL.md）

- **源项目（唯一行为基准）**：`/home/liangzhaoyuan12/work/SPlayer`
  - 分支 `dev`，提交 `40d9ec60`，版本 `3.1.1`，协议 `AGPL-3.0`
  - 技术栈：Electron 41 + Vue 3 + TypeScript + Naive UI 2 + Pinia + Vite(electron-vite)
- **目标项目**：`/home/liangzhaoyuan12/work/rs/SPlayer-tauri`（当前为 create-tauri-app 的空白 Tauri 2 + Vue3 模板，需整体替换）
- **本文用途**：给后续实现 Agent 的施工图。实现时以**源项目代码为准**，本文列出全部架构决策、文件映射、通道契约、坑点与验收标准。凡本文与源项目不一致处，以“行为与源项目一致 + 网易云 API 内置写死”为准。

---

## 1. 硬性目标与约束

1. **完全照搬行为**：UI、路由、状态管理、设置项、数据格式、快捷键、托盘、缩略图工具栏、桌面歌词、任务栏歌词（Windows）、macOS 状态栏歌词、登录窗口、本地音乐扫描/编辑、缓存、下载、自动混音（Automix）、媒体控件（SMTC/MPRIS/MPNowPlaying）、Discord RPC、MPV 引擎、FFmpeg WASM 引擎、网络代理、更新流程、自定义协议 `orpheus://`、单实例、便携模式等，**全部保持一致**，不新增/删减功能，不改变文案与交互。
2. **网易云 API 直接写死内置**：
   - 不允许任何编译期或运行期环境变量（`.env` 不再需要，不读取 `VITE_API_URL` / `VITE_SERVER_PORT` / `VITE_WEB_PORT`）。
   - 网易云 API 服务随应用无条件启动，端口与地址写死。
   - 不提供“切换到外部 API 地址”的能力。
3. **三平台**：Windows（x64/arm64）、macOS（x64/arm64）、Linux（x64/arm64）。平台专属功能保持原平台限制（任务栏歌词仅 Windows；状态栏歌词仅 macOS）。
4. **依赖/工具**：包管理器 `pnpm`；Rust 工具链；Node.js 22（与 Sidecar 打包脚本一致）。
5. **许可合规**：保留 `LICENSE`（AGPL-3.0）、README 中的版权说明；`about` 页面继续展示原作者信息，不得移除原版权声明。

---

## 2. 调研结论（必须知道的现状）

### 2.1 源项目结构

| 目录 | 作用 |
| --- | --- |
| `src/` | Vue3 渲染层（约 152 个 `.vue` + 126 个 `.ts`；`api/` `stores/` `core/` `composables/` `components/` `views/` `router/` `utils/` `types/` `assets/`） |
| `electron/main/` | Electron 主进程：入口 `index.ts`，`ipc/`（18 个 IPC 模块）、`windows/`（main/load/login/lyric/taskbar-lyric）、`services/`（Mpv/Socket/Cache/MusicCache/Download/LocalMusic/MusicMetadata）、`database/`（CacheDB/LocalMusicDB，better-sqlite3）、`store/`（electron-store）、`tray/`、`thumbar/`、`shortcut/`、`update/`、`workers/audio-analysis.worker.ts`、`logger/`、`utils/` |
| `electron/preload/index.ts` | 暴露 `window.electron`（@electron-toolkit/preload）、`window.api.store`、`window.logger` |
| `electron/server/` | 内嵌 Fastify 服务：`netease/`（`@neteasecloudmusicapienhanced/api` 动态路由 + `/lyric/ttml`）、`qqmusic/`、`unblock/`（netease/kuwo/bodian）、`control/`（HTTP 控制接口）、`index.ts` |
| `native/` | 独立 Rust 原生模块（napi-rs `.node`）：`tools`（扫描/下载/元数据写入/音频分析）、`taskbar-lyric`（Windows 任务栏嵌入）、`external-media-integration`（系统媒体控件 + Discord RPC）、`ferrous-opencc-wasm`（简繁转换 WASM，前端使用） |
| `windows/taskbar-lyric/`、`windows/shared/` | 任务栏歌词独立页面与同步逻辑 |
| `web/loading/` | 启动加载页（静态 HTML/CSS/内联脚本） |
| `public/` | 图标、图片、字体、`wasm/ffmpeg.wasm`、托盘/缩略图图标 |
| `docs/` | API 文档（`api.md`、`socket.md`、`native.md` 等） |

### 2.2 关于“网易云 API 环境变量”的核查结论

- `.env.example` 只有 3 项：`VITE_WEB_PORT=14558`、`VITE_SERVER_PORT=25884`、`VITE_API_URL=/api/netease`。
- **不存在网易云账号/密钥类的编译期环境变量**。
- 关键点在于 `src/utils/request.ts:9`：
  ```ts
  const baseURL = String(isDev ? "/api/netease" : import.meta.env["VITE_API_URL"]);
  ```
  生产构建若没有 `.env`，`VITE_API_URL` 为 `undefined`，`baseURL` 变成字符串 `"undefined"`，所有网易云接口不可用——这就是“构建时要写环境变量才能用网易云 API”的来源。另外 Web 部署（Vercel/Docker）依赖外部 API 地址，也来自这个变量。
- 桌面端原本的能力：
  - Electron 主进程 `electron/main/index.ts:102` 调用 `initAppServer()` 启动内置 Fastify（`electron/server/index.ts`），**监听 `127.0.0.1:25884`**。
  - `/api/netease/*` 动态转发到 `@neteasecloudmusicapienhanced/api`（`electron/server/netease/index.ts`）；动态路由用 `change-case` 的 `pathCase` 匹配模块名，排除 `NON_API_EXPORTS`。
  - `electron/server/netease/ncm-config.ts` 在启动与每次请求前调用包内 `generateConfig()`（注册匿名 token 获取 xeapi 公钥，写入系统临时目录 `xeapi_public_key`），否则 `song/url/v1` 等接口报 `xeapi public key is missing`。
  - 本地开发由 Vite 代理 `/api` → `127.0.0.1:25884`；开发时主窗口加载 Vite dev server（14558）。
  - 生产由同一 Fastify 服务 `@fastify/static` 托管 `renderer` 静态文件，主窗口加载 `http://localhost:25884`，因此 API 是同源相对路径 `/api/netease`。
- **Tauri 迁移后的硬编码规范**：
  - 不创建/不读取 `.env`。端口常量写死：公共 HTTP `25884`、生产静态与 API 同源；Dev Vite `14558`；WebSocket 默认 `25885`。
  - 渲染层 `request.ts` 基址写死为 `"/api/netease"`（开发期由 Vite 代理到 `http://127.0.0.1:25884`；生产由内置服务同源提供）。
  - 内置网易云 API 服务**无条件启动**，地址 `http://127.0.0.1:25884`，启动即预热 `generateConfig()`。不保留外部 API 地址配置项。
  - `/api/unblock`、`/api/qqmusic`、`/api/control`、`/api/netease/lyric/ttml` 继续保留，路径与响应结构与 `docs/api.md` 一致。

### 2.3 为什么采用“Node Sidecar 保留 Fastify 服务”

- `@neteasecloudmusicapienhanced/api`、QQ 音乐解密（TripleDES/Zlib）、波点/酷我解锁均只存在于 Node 生态且逻辑复杂，Rust 重写风险极高、无法保证行为一致。
- 所以**原样保留这套 Node 服务作为随应用分发的 Sidecar 进程**（Fastify + 原包），通过本地内部 HTTP Bridge 与 Tauri 主进程通信。
- 其余 Electron 主进程能力（窗口、IPC、系统集成、SQLite、MPV、扫描/下载/分析、托盘/缩略图、更新、快捷键、WebSocket 等）由 **Tauri Rust 主进程重写**。
- 渲染层加载本地 HTTP 地址（`http://localhost:25884` / 开发 `http://localhost:14558`），保留与 Electron 生产相同的同源模型、Cookie/localStorage、COOP/COEP 与 `SharedArrayBuffer`（FFmpeg WASM 需要），并提供 `window.electron` 兼容桥，使 95% 以上前端代码零改动。

---

## 3. 目标架构

```
┌────────────────────────────────────────────────────────────────────────────┐
│ Tauri 主进程（Rust，src-tauri）                                             │
│  ├─ 窗口：main / load / lyric(桌面歌词) / taskbar-lyric(Win) / login         │
│  ├─ IPC 路由：ipc_invoke(channel,args) / ipc_send(channel,args) → 各模块     │
│  ├─ 事件：向指定窗口发 splayer://ipc/<channel>（compat shim 分发）           │
│  ├─ Store(config.json) / Logger / SQLite(CacheDB, LocalMusicDB)            │
│  ├─ 原生：托盘、Windows 缩略图工具栏、任务栏歌词、系统媒体控件(EMI)、Discord  │
│  ├─ 服务：MPV、下载、本地扫描、音频分析/自动混音、快捷键、深链、单实例、更新  │
│  ├─ 内部 Bridge HTTP(127.0.0.1:随机端口, token) ←→ Node Sidecar            │
│  └─ 启动并守护 Node Sidecar                                                 │
├────────────────────────────────────────────────────────────────────────────┤
│ Node Sidecar（server/，打包为独立可执行文件）                                │
│  └─ Fastify :25884（127.0.0.1）                                             │
│      ├─ 静态托管 dist/（生产；含 COOP/COEP/CORP 头）                          │
│      ├─ /api/netease/*（@neteasecloudmusicapienhanced/api + xeapi 预热）      │
│      ├─ /api/unblock/*、/api/qqmusic/*、/api/control/*、/api                 │
│      ├─ /api/local-file、/api/remote-stream、/api/proxy（新增，见 §7）       │
│      ├─ /__internal/metadata|lyric|cover|local-lyric（Rust 调用，token）      │
│      ├─ /__internal/socket/*（WebSocket 服务控制与事件广播）                  │
│      └─ /__bridge/* 回调 Rust：窗口存在性、发 IPC 事件、取 track-info、读 store │
├────────────────────────────────────────────────────────────────────────────┤
│ WebView（WebView2 / WKWebView / WebKitGTK，origin = localhost:25884 / 14558）│
│  └─ SPlayer 原前端 + electron-compat shim（window.electron/api/logger）      │
└────────────────────────────────────────────────────────────────────────────┘
```

**端口/地址约定（全部硬编码）**
- `HTTP_PORT = 25884`（公共 HTTP / 静态 / API，绑定 `127.0.0.1`）
- `WEB_DEV_PORT = 14558`（Vite 开发服务器，仅开发）
- `WS_PORT_DEFAULT = 25885`（WebSocket API，可被设置项 `websocket.port` 覆盖并持久化）
- 内部 Bridge 端口：启动时随机空闲端口（`127.0.0.1`），不对外暴露；Sidecar 与 Rust 共用随机 token。
- 生产主窗口 URL：`http://localhost:25884`
- 生产加载页：`http://localhost:25884/web/loading/index.html`
- 生产桌面歌词窗口：`http://localhost:25884/?win=desktop-lyric#/desktop-lyric`（注意 `win=desktop-lyric` 查询参数用于跳过 COOP/COEP，保持与 Electron 一致）
- 生产任务栏歌词：`http://localhost:25884/windows/taskbar-lyric/index.html`
- 开发对应 URL 把 `25884` 换成 `14558`（Vite）；开发歌词窗口 `http://localhost:14558/?win=desktop-lyric#/desktop-lyric`

---

## 4. 目标仓库结构与依赖

```
SPlayer-tauri/
├─ index.html                     # 复制源项目（增加 shim 入口脚本）
├─ web/loading/                   # 复制自源项目（内联脚本改模块入口）
├─ windows/                       # 复制自源项目（taskbar-lyric + shared）
├─ src/                           # 复制自源项目 + 新增 src/shims/ + 下列最小补丁
├─ public/                        # 复制自源项目（全部图片、图标、字体、wasm）
├─ vendor/ferrous-opencc-wasm/    # 复制源项目 native/ferrous-opencc-wasm/pkg（或保留 native/ 路径，仅需 pkg）
├─ server/                        # Node Sidecar 源码（由 electron/server 改造）
│  ├─ package.json
│  ├─ tsconfig.json
│  └─ src/...                     # index/fastify、netease/、qqmusic/、unblock/、control/、metadata/、proxy/、bridge/
├─ scripts/
│  ├─ build-sidecar.ts            # 打包 sidecar（含 Node 可执行封装）
│  └─ copy-web.ts（如需要）
├─ src-tauri/
│  ├─ Cargo.toml                  # workspace 或单 crate
│  ├─ tauri.conf.json
│  ├─ build.rs
│  ├─ capabilities/default.json
│  ├─ binaries/                   # splayer-server-<target-triple>[.exe]（构建产物）
│  ├─ resources/                  # dist 副本（供 sidecar 静态托管）、图标资源，构建时生成/复制
│  ├─ icons/                      # 由 public/icons 生成/复制
│  ├─ crates/
│  │  ├─ native-tools/            # 改造自 native/tools（去 napi）
│  │  ├─ native-taskbar-lyric/    # 改造自 native/taskbar-lyric（Windows，cfg 隔离）
│  │  └─ native-emi/              # 改造自 native/external-media-integration（去 napi）
│  └─ src/
│     ├─ main.rs / lib.rs
│     ├─ app.rs                   # 生命周期、启动顺序、退出清理、重启、单实例、深链
│     ├─ paths.rs                 # userDataDir / 便携模式 / 各数据目录
│     ├─ store.rs                 # electron-store 兼容 JSON store
│     ├─ logger.rs                # 文件日志、30 天清理、2MB 轮转、作用域
│     ├─ bridge.rs                # 内部 Bridge HTTP 服务
│     ├─ sidecar.rs               # 启动/健康检查/日志转发/退出
│     ├─ ipc/{mod,store,windows,file,cache,lyric,media,mpv,socket,system,shortcut,protocol,taskbar,update,tray,renderer_log}.rs
│     ├─ windows/{main,load,login,lyric,taskbar_lyric}.rs
│     ├─ services/{mpv,socket,cache_db,local_music_db,local_music,music_cache,download,audio_analysis,updater,tray,thumbar,shortcut,media,discord?,taskbar_lyric,mac_statusbar,fonts,single_instance,deep_link}.rs
│     └─ ...
├─ LICENSE / README.md / package.json / pnpm-workspace.yaml / vite.config.ts / tsconfig*.json
```

### 4.1 依赖划分

**根 `package.json`（前端 + 构建脚本）**
- 复制源 `package.json` 的元信息（`name: splayer`、`productName: SPlayer`、`version: 3.1.1`、`description`、`author`、`home`、`github`、`blog`、`license: AGPL-3.0`）。
- 依赖：
  - 渲染层依赖原样保留：`@applemusic-like-lyrics/core`、`@applemusic-like-lyrics/lyric`、`@imsyy/color-utils`、`@material/material-color-utilities`、`@pixi/*`（7 个）、`@vueuse/core`、`@vueuse/integrations`、`axios`、`axios-retry`、`dayjs`、`file-saver`、`fuse.js`、`github-markdown-css`、`js-cookie`、`jss`、`jss-preset-default`、`localforage`、`lodash-es`、`marked`、`md5`、`naive-ui`、`pinia`、`pinia-plugin-persistedstate`、`plyr`、`sortablejs`、`vue`、`vue-router`。
  - 新增：`@tauri-apps/api` ^2。
  - 移除所有 `electron*`、`@electron-toolkit/*`、`better-sqlite3`、`electron-store`、`electron-updater`、`font-list`、`music-metadata`、`fastify`、`@fastify/*`、`change-case`、`get-port`、`p-limit`、`ws`、`@neteasecloudmusicapienhanced/api`（这些移入 `server/` 或由 Rust 取代）。
- devDependencies：`vite`、`@vitejs/plugin-vue`、`typescript`、`vue-tsc`、`sass`、`terser`、`unplugin-auto-import`、`unplugin-vue-components`、`vite-plugin-wasm`、`vite-plugin-compression`、`@types/*`（保留源项目用到的类型包）、`tsx`、`@tauri-apps/cli` ^2、`eslint` 及插件（可选保留 lint）、`prettier`。
- 脚本：
  ```json
  {
    "dev:web": "vite --port 14558 --strictPort",
    "build:web": "vue-tsc --noEmit && vite build",
    "build:sidecar": "tsx scripts/build-sidecar.ts",
    "dev": "tauri dev",
    "build": "tauri build",
    "tauri": "tauri",
    "lint": "eslint . --max-warnings=0",
    "format": "prettier --write ."
  }
  ```

**`server/package.json`（Sidecar）**
- `type: module`（或统一 tsx→esbuild 打包为 cjs）。
- dependencies：`@neteasecloudmusicapienhanced/api`（`^4.34.3`，与源项目一致）、`fastify`、`@fastify/cookie`、`@fastify/multipart`、`@fastify/static`、`axios`、`change-case`、`music-metadata`、`fast-glob`、`p-limit`、`ws`。
- 运行时仅可依赖 Node 22；`ws`、`music-metadata` 保持在 sidecar 内（WebSocket 服务由 sidecar 持有，见 §6/§7 决策）。

**Rust workspace / Cargo.toml**
- `tauri = { version = "2", features = ["tray-icon", "image-png", "devtools"] }`（按 Tauri 2 实际 feature 名调整，确保 release 下 `open_dev_tools` 可用）。
- 插件：`tauri-plugin-single-instance`、`tauri-plugin-deep-link`、`tauri-plugin-global-shortcut`、`tauri-plugin-dialog`、`tauri-plugin-opener`（保留）、`tauri-plugin-shell`（可选，若用其 sidecar 管理；也可用 std::process 自行管理）、`tauri-plugin-updater`（见 §7.11 更新方案）。
- 其他 crates：`serde`/`serde_json`、`tokio`、`reqwest`（rustls）、`rusqlite`（bundled）、`lofty`、`jwalk`、`rayon`、`symphonia`、`rustfft`、`num-complex`、`dashmap`、`once_cell`、`image`、`md5`、`sha2`/`crypto` 等（沿用原 `native/*/Cargo.toml` 依赖，按需合并）。
- 平台依赖沿用源 `Cargo.toml`：Windows `windows 0.62`（Media_Playback、Storage_Streams、Win32 UI/System/Graphics 等）、Linux `mpris-server`、macOS `objc2` 系列、`discord-rich-presence`。
- 原 `native/tools`、`native/taskbar-lyric`、`native/external-media-integration` 改造为 `rlib`（去掉 `napi`/`napi-derive`/`napi-build`，回调改 Rust channel/闭包），算法与常量原样保留；`taskbar-lyric` 仅 `cfg(windows)` 编译进应用，其他平台保留空实现。

---

## 5. 前端迁移方案（渲染层）

### 5.1 复制与构建配置

- 原样复制：`src/`（除下文新增与补丁）、`windows/`、`web/`、`public/`、`native/ferrous-opencc-wasm/pkg`（置于 `vendor/opencc` 或保留原相对路径）、`index.html`。
- Vite 配置（`vite.config.ts`）对齐原 `electron.vite.config.ts`：
  - 插件：`vue()`、`AutoImport({ imports: [vue, vue-router, @vueuse/core, { "naive-ui": [useDialog,useMessage,useNotification,useLoadingBar] }] })`、`Components({ resolvers: [NaiveUiResolver()] })`、`viteCompression()`、`wasm()`。
  - 别名：`@`→`src/`，`@emi`→`src/types/emi.d.ts` 或迁移后的 `src/types`（若前端仅做类型导入，建议复制原 `native/external-media-integration/index.d.ts` 到 `src/types/emi.d.ts`，或用 path alias 指向 `src-tauri/crates/native-emi/types.d.ts`；确保 `import type { ... } from "@emi"` 编译通过）、`@shared`→`src/types/shared`、`@opencc`→`vendor/opencc`、`@native/*`→（若前端引用，保留映射；检查 `grep -rn "@native" src windows`——目前仅 Electron 侧引用，前端无）、`@windows/*`→`windows/*`。
  - `server`: `port: 14558`, `strictPort: true`, `proxy: { "/api": { target: "http://127.0.0.1:25884", changeOrigin: true, rewrite: p => p.replace(/^\/api/, "/api") } }`, 并配置 `headers` / 自定义中间件为除 `win=desktop-lyric` 外的请求加：
    ```
    Cross-Origin-Opener-Policy: same-origin
    Cross-Origin-Embedder-Policy: require-corp
    Cross-Origin-Resource-Policy: cross-origin
    ```
    （`win=desktop-lyric` 请求跳过，保证透明桌面歌词；该逻辑必须与 Electron main 的 `webRequest.onHeadersReceived` 一致，因为 FFmpeg WASM 依赖 `crossOriginIsolated` + `SharedArrayBuffer`。）
  - `build`:
    - `outDir: "dist"`, `minify: "terser"`, `terserOptions: { compress: { pure_funcs: ["console.log"] } }`, `sourcemap: false`。
    - `rollupOptions.input`: `index.html`、`web/loading/index.html`、`windows/taskbar-lyric/index.html`（保持目录输出 `dist/index.html`、`dist/web/loading/index.html`、`dist/windows/taskbar-lyric/index.html`）。
    - `manualChunks: { stores: ["src/stores/data.ts", "src/stores/index.ts"] }`。
    - scss: `silenceDeprecations: ["legacy-js-api"]`。
    - `publicDir: "public"`。
  - TS 配置合并原 `tsconfig.web.json` 与 Vue 需要；包含 `src/**/*`、`windows/**/*`、`vite/client` 类型。
- 移除所有 `electron`/`electron-vite` 配置、`auto-eslint.mjs` 可在 lint 流程重建；`auto-imports.d.ts`、`components.d.ts` 由 unplugin 重新生成（原文件可先保留再更新）。

### 5.2 Electron 兼容层（关键设计）

新增 `src/shims/install.ts`（建议同时放 `src/shims/ipc.ts`），在任何业务模块**之前**执行，注入：

```ts
window.electron = {
  ipcRenderer: {
    send(channel, ...args),        // → invoke("ipc_send", { channel, args })
    invoke(channel, ...args),      // → invoke("ipc_invoke", { channel, args })
    on(channel, listener),         // 监听 Tauri 事件 splayer://ipc/<channel>
    once(channel, listener),       // 可选实现（当前未使用）
    removeListener(channel, fn),
    removeAllListeners(channel),
    sendSync(channel),             // 不实现/抛错，已用补丁替换仅有的 2 处调用
  },
};
window.api = {
  store: {
    get: (key) => window.electron.ipcRenderer.invoke("store-get", key),
    set: (key, value) => window.electron.ipcRenderer.invoke("store-set", key, value),
    has: (key) => window.electron.ipcRenderer.invoke("store-has", key),
    delete: (key) => window.electron.ipcRenderer.invoke("store-delete", key),
    reset: (keys) => window.electron.ipcRenderer.invoke("store-reset", keys),
    export: (data) => window.electron.ipcRenderer.invoke("store-export", data),
    import: () => window.electron.ipcRenderer.invoke("store-import"),
  },
};
window.logger = {
  info: (message, ...args) => window.electron.ipcRenderer.send("renderer-log", "info", message, args),
  warn: ..., error: ..., debug: ...,
};
```

实现要点：
- **仅在 Tauri 运行时存在时注入**（检查 `window.__TAURI_INTERNALS__` 存在）。这样普通浏览器打开时 `window.electron` 未定义，`isElectron` 仍为 false，Web 端分支不被破坏。
- `isElectron`（`src/utils/env.ts`）**不要修改**，只要 shim 在 `window.electron` 上存在即自动为 true。
- 事件通道：Rust 发往窗口的 Tauri 事件名统一 `splayer://ipc/<channel>`（只含合法字符；现有 channel 只含字母、数字、`:`、`-`），payload 为 `{ args: unknown[] }`。前端 listener 调用形式为 `listener({}, ...args)`，兼容原代码 `(_event, ...args)` 签名（event 传 `{}` 占位对象即可，现有代码不读取事件属性）。每个 channel 可以注册多个监听；`removeListener` / `removeAllListeners` 按原语义维护本地回调表；首次为某 channel 添加 listener 时 `listen()` 订阅 Tauri 事件（异步注册，注意启动早期事件的时序：`useNowPlayingSync` 等都是在挂载后注册并依赖随后 IPC；如遇早期事件丢失，用全局 single listener 缓存方式或对已知早发事件预订阅）。
- `invoke` 解析/编码二进制：
  - Rust 返回或接收的二进制字段采用统一标记 `{ "__splayer_bytes__": "<base64>" }`（`Uint8Array`/`ArrayBuffer`/Node `Buffer` 检测）。
  - shim 在 `invoke` 参数中把 `Uint8Array`/`ArrayBuffer` 递归转成该标记；在结果中把该标记递归还原为 `Uint8Array`。
  - 覆盖通道：`cache-put` 的 data、`cache-get` 的 data、`get-music-cover` 的 data、`get-music-metadata` 中 `common.picture[].data`（以及任何嵌套 Buffer）。
- `window.open` 行为：Electron 主窗口 `setWindowOpenHandler` 会将 `http(s)` 外链交给系统浏览器并拒绝新建窗口。shim 覆盖 `window.open(url, target)`：若为 `http(s)` 则 `invoke("open-external", { url })`（Rust 用 opener 插件 `open_url`），返回 `null`；其他情况原样。同时 Rust 窗口层设置导航/新窗口处理器（拒绝页面内跳转，外部 http/https 交给系统浏览器）。
- `document.title` 同步：Electron 页面标题变更会更新窗口标题（任务栏显示）。shim 用 `MutationObserver` 监听 `<title>` 或 patch setter，调用 `invoke("win-set-title", title)`（Rust 设置主窗口 `set_title`）；`PlayerController` 里 `window.document.title = "${playTitle} | SPlayer"` / `"SPlayer"` 逻辑不变。
- 窗口拖拽：Electron 使用 CSS `-webkit-app-region: drag/no-drag`。Tauri 不保证支持该私有属性，需要：
  - 给模板中拖拽区域加 `data-tauri-drag-region`（见 §5.4 补丁），或将 shim 中的指针处理接到 `getCurrentWindow().startDragging()`；
  - 必须验证三个位置：顶部 `Nav`（`Nav.vue` 的 `.nav`/`.nav-drag`）、全屏播放器顶部 `PlayerMenu.vue` 的 `.drag-dom`；按钮/输入框/搜索框等交互区不得触发拖拽。
- DevTools：`open-dev-tools` 调用 `webview.open_devtools()`；确保 release 构建启用 devtools feature。

**加载顺序**（重要）：
- `index.html`：在 `<script type="module" src="/src/main.ts">` **之前**加入 `<script type="module" src="/src/shims/install.ts"></script>`（模块脚本按文档顺序执行，保证 shim 先于 `main.ts` 及其依赖中的 `isElectron` 求值）。
- `windows/taskbar-lyric/index.html`：同理在 `./main.ts` 前加 shim 脚本。
- `web/loading/index.html`：把内联 `<script>` 迁移为 `web/loading/main.ts`（内容原样复制），第一行 `import "@/shims/install";`，HTML 改为 `<script type="module" src="./main.ts"></script>`；Vite 输入保持不变（HTML 入口自动发现）。
- 所有窗口（main/load/taskbar/lyric）都运行在 `http://localhost:25884`（dev 14558）同源下，所以 Tauri capability 必须允许该远程 origin 使用 IPC（见 §9）。

### 5.3 前端最小补丁清单（除 shim 外只允许这些改动）

| # | 文件 | 改动 | 原因 |
| --- | --- | --- | --- |
| 1 | `src/utils/request.ts` | `baseURL` 写死 `"/api/netease"`，删除 `import.meta.env["VITE_API_URL"]` 与 `isDev` 分支引用 | 网易云 API 写死同源 |
| 2 | `src/utils/request.ts`（及 `src/api/lastfm.ts`） | 对绝对 URL 请求（`api/other.ts` 的 GitHub、`lastfmClient`）走本地 `/api/proxy?url=<encoded>`：可在 axios request interceptor 中把 `baseURL+url+params` 合成完整 URL，改写为同源代理地址并清空 `baseURL/params`；或为 lastfm 单独加 interceptor | WebView 有 CORS，Last.fm 等第三方接口不保证 ACAO；代理后同源且行为一致 |
| 3 | `src/api/streaming/{subsonic,jellyfin,emby}.ts` | 所有 `fetch(url)` 走 `proxiedFetch(url, init)`（内部请求 `/api/proxy?url=`）；`getStreamUrl`/封面 URL 可继续返回原始地址（`<img>` 不受 CORS 限制；音频加载由引擎边界统一代理） | 用户自建 Subsonic/Jellyfin/Emby 通常无 CORS |
| 4 | `src/utils/color.ts` | `getCoverColor` 中创建 `Image` 前，用 `fetch("/api/proxy?url="+encodeURIComponent(coverUrl))` 取 blob，再用 `URL.createObjectURL(blob)` 作为图片源（blob 同源，canvas 可 `getImageData`） | 原 `image.crossOrigin="anonymous"` 在 WebView 需要远程 ACAO，否则 canvas 污染导致主色提取失败 |
| 5 | `src/core/player/MediaSessionManager.ts` | 获取封面字节的 `fetch(metadata.coverUrl)` 改走 `/api/proxy?url=` | CORS & 完整行为一致 |
| 6 | `src/stores/local.ts:83`（fetch coverUrl）、`src/components/Setting/AboutSetting.vue`（GitHub contributors，可选） | fetch 改走代理（GitHub API 支持 CORS，但统一代理更稳） | 同上 |
| 7 | `src/core/audio-player/AudioElementPlayer.ts`、`src/core/audio-player/ffmpeg-engine/FFmpegAudioPlayer.ts` | 新增 `src/utils/tauriUrl.ts` 的 `toPlayableUrl(url)`：`file://` → `http://localhost:25884/api/local-file?path=<encodeURIComponent(path)>`；`http(s)://` 且非 `localhost:25884` → `http://localhost:25884/api/remote-stream?url=<encoded>`；在 `AudioElementPlayer.load`、`FFmpegAudioPlayer.load`/`loadSrc` 入口对字符串 URL 调用一次（避免二次代理） | WebView 不能 fetch `file://`；`<audio crossOrigin="anonymous">` 与 FFmpeg fetch 需要 CORS；`file://` 替换也保证 Range 流式播放与 seek |
| 8 | `src/components/Modal/SongInfoEditor.vue` | 选择本地图片后的预览不要用 `file://`（WebView 禁止 http 页面加载 file），用 `http://localhost:25884/api/local-file?path=...` 仅作预览；保存时仍传真实本地路径（去掉预览 URL 或保存原始 path） | 本地图片预览 |
| 9 | `src/components/Layout/Nav.vue` | 两处 `window.electron.ipcRenderer.sendSync("win-state")` 改为 `await window.electron.ipcRenderer.invoke("win-state")`（`maxOrRes` 与 `onMounted` 改 async）；窗口拖拽区域适配（`data-tauri-drag-region` 或 shim 拖动） | Tauri 无同步 IPC |
| 10 | 拖拽区域：`Nav.vue`、`PlayerMenu.vue` | 将 `-webkit-app-region: drag` 区域接入 Tauri 拖动（加 `data-tauri-drag-region`；交互子元素保持可点击） | 无边框窗口拖动 |
| 11 | `src/main.ts` / `web/loading/index.html` / `windows/taskbar-lyric/index.html` | 引入 shim（见 §5.2） | 注入兼容层 |
| 12 | `src/utils/fileUrl.ts` | **不要改**（保持 `file://`，Automix 等逻辑解析依赖它）；只在音频引擎边界转换 | 最小侵入 |

> 其余文件一律不改。特别注意：`isElectron` 分支全部保留并会在 Tauri 下自动生效（`Toast/设置/菜单/媒体控件/缓存/下载/更新/歌词等`）。

### 5.4 其它前端行为确认项

- 资产路径：`/images/song.jpg?asset`、`/icons/...`、`/fonts/...`、`/wasm/ffmpeg.wasm` 均由 `public/` 复制并由同源服务提供；`?asset` 查询参数在当前实现中只是静态字面量，Vite/Fastify 会忽略 query 返回文件，无需改造。
- `SvgIcon.vue` 使用 `import.meta.glob("../../assets/icons/*.svg", { query: "?raw", eager: true })`，Vite 支持。
- `@opencc`：保留 `src/utils/opencc.ts` 逻辑，确保 `vendor/opencc` 含 `ferrous_opencc_wasm.js`、`.wasm` 及 package.json；Vite `vite-plugin-wasm` 处理 `import("@opencc")` 与 `await wasmModule.default()`。
- `useCustomCode` 注入自定义 CSS/JS 行为不变（属于用户设置）。
- 字体：`public/fonts/font.css` + `logo.woff2` 同源加载；系统字体枚举见 `get-all-fonts`。

---

## 6. Node Sidecar 详细规格（`server/`）

### 6.1 源文件映射

从 `/home/liangzhaoyuan12/work/SPlayer/electron/server/` 复制并按下列方式改造：

| 源文件 | 目标 | 改造要点 |
| --- | --- | --- |
| `index.ts` | `server/src/index.ts` | 去掉 `../main/logger`、`../main/utils/config`（Electron app）等依赖；改为 CLI 参数解析（`--port`、`--renderer-dir`、`--dev`、`--bridge-url`、`--bridge-token`，token 也可用 env）；注册 fastifyCookie/fastifyMultipart/fastifyStatic（仅非 dev）；新增 `onSend` 钩子加 COOP/COEP/CORP 头（`win=desktop-lyric` 跳过）；注册所有 API 路由与新增路由；绑定 `127.0.0.1`；启动失败记日志并退出码非 0；提供 `/__internal/health`；收到 SIGTERM/SIGINT 优雅退出 |
| `netease/ncm-config.ts` | 同结构 | 原样保留 `NON_API_EXPORTS`、`generateConfig`、`ensureNcmConfig`、`xeapi_public_key` 逻辑；logger 换为独立 logger |
| `netease/index.ts` | 同结构 | 原样保留 `ensureNcmConfig` 预热与每请求等待；动态路由查询参数/请求体/cookies 合并方式不变（`{...req.query, ...req.body, cookie: req.cookies}`）；错误状态 400/301/500 返回体形状不变；`/netease/lyric/ttml` 的 store 读取改为 `bridge.storeGet("amllDbServer")`，默认值 `https://amlldb.bikonoo.com/ncm-lyrics/%s.ttml`，非 200 返回 `null` |
| `qqmusic/{index,qrc,tripledes}.ts` | 同结构 | 基本原样；`serverLog` 换独立 logger；`initSession` 预初始化、请求头/参数/解密逻辑保持不变（含 `tripledes.ts` 427 行、`qrc.ts` 64 行） |
| `unblock/{index,match,bodian,kuwo,unblock.d.ts,kwDES.js}` | 同结构 | 原样；`/unblock/netease` 调 `music-api.gdstudio.xyz/api.php`，kuwo/bodian 逻辑保持；`buildMatchInfo` 规则保持 |
| `control/index.ts` | 同结构 | 原样路由与文案；窗口发送与存在性通过 Bridge：`mainWindowAlive()`、`emitToMain(channel, ...args)`、`getTrackInfo()`；`/status` 保留字段结构（见下）；`/song-info` 走 bridge track-info（2s 超时语义保持：原 `utils/track-info.ts` 超时 2000ms 返回 error "获取播放信息超时"；主窗口不存在 "主窗口未找到"） |
| `main/services/MusicMetadataService.ts` | `server/src/metadata/service.ts` | 搬入 sidecar（保留 `music-metadata`、`fast-glob`、`p-limit` 与所有返回字段结构）；`setMetadata` 不需要（由 Rust `tools::write_music_metadata` 完成）；`getMetadata/getLyric/getCover/readLocalLyric/scanDirectory` 保留（`scanDirectory` 未被前端直接使用，可保留备用）；`getFileID/getFileMD5/metaDataLyricsArrayToLrc` 一并复制（getMetadata 的 md5） |
| `main/services/CacheService.ts`、`main/services/MusicCacheService.ts` | **不搬入**，由 Rust 实现（见 §7.8） | — |
| `main/services/SocketService.ts` + `ipc/ipc-socket.ts` | `server/src/socket/service.ts` | 搬入 sidecar；去掉直接依赖 Electron main 的 store/window：端口由参数传入；发事件到主窗口通过 Bridge；收 track-info 通过 Bridge；入站 control 命令通过 Bridge emit 到主窗口（错误文案/响应结构保持） |
| `main/services/DownloadService.ts`、`LocalMusicService.ts`、数据库 | **不搬入**，由 Rust 实现（§7.7） | — |

### 6.2 Sidecar 启动参数与内部接口

- 启动参数（由 Rust 传入，token 通过环境变量更安全）：
  - `--port 25884`
  - `--renderer-dir <path>`（生产：Tauri 资源里复制的 `dist` 目录；dev 不托管静态）
  - `--dev`（开发模式：不托管静态文件，仅 API）
  - `--bridge-url http://127.0.0.1:<port>`
  - env `SPLAYER_BRIDGE_TOKEN=<random>`
- **Bridge 调用（Sidecar → Rust，内部 HTTP，带 `X-SPlayer-Token`）**：
  - `POST /__bridge/emit` `{ to: "main" | "lyric" | "taskbar", channel, args: [] }` → `{ok: boolean, error?: string}`；主窗口不存在时 `ok:false`（供 control API 返回“主窗口未找到/应用程序未找到或已销毁”）。
  - `POST /__bridge/track-info` `{}` → `{ok:true,data}` 或 `{ok:false,error}`；Rust 向主窗口发 `request-track-info`，等待 `return-track-info`（2s 超时）。
  - `POST /__bridge/store-get` `{key}` → `{ok:true,value}`（目前仅 `amllDbServer`）。
- **Rust 调用（Rust → Sidecar，内部 HTTP，同 token）**：
  - `POST /__internal/metadata` `{path}` → `getMetadata(path)` JSON（Buffer 字段如 `common.picture[].data` 用 `__splayer_bytes__` base64 标记）
  - `POST /__internal/lyric` `{path}` → `getLyric(path)` JSON
  - `POST /__internal/cover` `{path}` → `getCover(path)` JSON（`data` 用标记）或 `null`
  - `POST /__internal/local-lyric` `{lyricDirs, id}` → `readLocalLyric` JSON
  - `POST /__internal/socket/start` `{port}` → `{success,data:{port}}` / `{success:false,message}`（内部先 `testPort` 再 `start(port, true)`）
  - `POST /__internal/socket/stop` → `{success:true,data:null}` / 失败
  - `GET  /__internal/socket/status` → `{running, port}`
  - `POST /__internal/socket/test-port` `{port}` → `{ok:boolean}`
  - `POST /__internal/socket/emit` `{channel, args}` → 按原 `ipc-socket.ts` 监听逻辑广播（见 §7.7 事件映射）
- **新增公共路由（Sidecar 对 WebView 提供，同源）**：
  - `GET/HEAD /api/local-file?path=<abs path>`：读取本地文件，支持 `Range`（206/416、`Content-Range`、`Accept-Ranges: bytes`）、`Content-Length`、`Content-Type`（按扩展名映射 mp3/flac/wav/m4a/aac/ogg/opus/jpg/png/webp/gif/svg 等）；`HEAD` 返回头信息；不存在 404；仅限本机。
  - `GET/HEAD /api/remote-stream?url=<encoded>`：转发到外部音频 URL（校验 `http/https`），透传 `Range`、`If-Range` 等请求头，透传状态码 200/206/416、`Content-Type/Content-Length/Accept-Ranges/Content-Range`，流式返回（支持大文件不落盘）。
  - `GET/POST/... /api/proxy?url=<encoded>`（也支持 `HEAD`）：通用 HTTP 代理，用于 Last.fm/GitHub/流媒体 API 等。只转发白名单请求头（`Content-Type`、`Accept`、`Authorization`、`Range`、`If-None-Match`、`User-Agent`、自定义 `X-Emby-*`/`X-MediaBrowser-*` 等认证头），**不得转发本应用 Cookie**；请求体（JSON/text/binary/multipart）透传；响应透传状态码与关键头（`Content-Type`、`Content-Length`、`Content-Range`、`Accept-Ranges` 等）与响应体；超时/网络错误返回 502/504 JSON，让前端 axios/fetch 按原错误路径处理；禁止 `file://` 等非 http(s) 协议；限制只监听本机且校验 token 不需要（同源页面调用即可）。
- **`/api`、`/api/control/status` 的兼容字段**：
  - `/api` 返回结构与源一致（name/description/author/list）。
  - `/api/control/status` 保留 `version.app`（3.1.1）、`version.name`（"SPlayer"）、`environment.{platform,arch,nodeVersion,electronVersion,chromeVersion,v8Version}`、`connected: true`、`window: "available"`。Tauri 下：`platform=process.platform`、`arch=process.arch`、`nodeVersion=process.versions.node`、`v8Version=process.versions.v8`、`electronVersion=""`（或由 Rust 传入的 Tauri 版本字符串，统一约定写 `""` 并在文档注明）、`chromeVersion=""`。字段名与类型不变。
- **静态资源与 headers**：
  - fastifyStatic root = `--renderer-dir`；`index.html` 默认服务；确保 `.wasm` MIME 为 `application/wasm`。
  - 所有响应（静态与 API）`onSend` 加 COOP/COEP/CORP；若请求 URL 查询参数 `win=desktop-lyric`（出现在 main index.html 请求或相关资源请求）跳过；其余响应加：
    `Cross-Origin-Opener-Policy: same-origin`、`Cross-Origin-Embedder-Policy: require-corp`、`Cross-Origin-Resource-Policy: cross-origin`。
  - 注意：Electron 的 `webRequest.onHeadersReceived` 对**所有**请求生效（含外部 CDN 图片/音频请求）——迁移后在 Tauri 下只有同源请求经过 sidecar；外部资源直接由 WebView 加载或经 `/api/proxy`，不要再依赖 COOP 于外部资源（COEP `require-corp` 要求跨域资源带 CORP/CORS，若外部图片 `<img>` 无 CORP 在 COEP 下会被阻止！见 §5 重要风险：生产环境主页面响应带 `COEP: require-corp` 时，所有跨域 `<img>`/媒体都需 `crossorigin` 或代理；因此建议把列表中的所有外部图片/音频也走本地代理，或研究将 COEP 只作用于必要资源。实现时务必实测封面/音频加载；稳妥方案：在 Electron 中 `Cross-Origin-Resource-Policy: cross-origin` + COEP require-corp 对 `<img>` 无 `crossorigin` 是允许还是阻止需验证；若阻止，需将 `<img>` 资源统一代理或调整响应头策略（保持 `crossOriginIsolated=true` 且资源可加载，优先保证功能一致）。）
  - **必须实测**：`self.crossOriginIsolated === true` 且 FFmpeg WASM 引擎可用、封面（Netease CDN、本地 blob）、音频播放、桌面歌词透明窗口正常。

### 6.3 Sidecar 打包（构建脚本 `scripts/build-sidecar.ts`）

1. `tsc`/esbuild 将 `server/src/index.ts` 打包为单文件 CJS（`outDir=server/dist/index.cjs`，`platform=node`，`target=node22`，保留 `createRequire`/动态依赖；若 esbuild 处理 `@neteasecloudmusicapienhanced/api` 动态 require 有问题，则退回“复制 server 代码 + `node_modules` 到 resources，并分发 Node 可执行文件”的方案，测试通过为准）。
2. 生成可执行 Sidecar：
   - 主方案 Node SEA：按目标平台/架构下载对应 Node 22 二进制，`node --experimental-sea-config sea-config.json` 生成 blob，`postject` 注入，输出到 `src-tauri/binaries/splayer-server-<rust-target-triple>[.exe]`，并 `chmod +x`。
   - 备选 `@yao-pkg/pkg` / Bun compile；只要最终可执行且能运行 Fastify/网易云 API。
3. Tauri `bundle.externalBin: ["binaries/splayer-server"]`；Rust 通过 `tauri-plugin-shell` sidecar 或 `std::process::Command`（解析可执行文件同目录/资源路径）启动，设置 env token，接收 stdout/stderr 转写日志（前缀 `[server]`），退出时先结束 sidecar。
4. 开发模式：`tauri dev` 前 `build-sidecar` 生成 `server/dist/index.cjs`，Rust 开发模式用 `node <repo>/server/dist/index.cjs --dev --port 25884 ...` 启动（需本机 Node）；或统一用构建出的调试 sidecar。生产必须用随包二进制，不依赖系统 Node。

---

## 7. Tauri Rust 主进程详细规格

### 7.1 路径与便携模式（`paths.rs`）

按 Electron 的习惯定义应用级基础目录（**必须优先于 Tauri 默认 `app_data_dir`**，以保持数据布局兼容）：

- 若环境变量 `PORTABLE_EXECUTABLE_DIR` 存在：`userDataDir = <PORTABLE_EXECUTABLE_DIR>/UserData`（存在则创建；对应 Electron `index.ts:25-33`）。
- 否则按平台模拟 Electron `app.getPath("userData")`：
  - Windows：`%APPDATA%\SPlayer`
  - macOS：`~/Library/Application Support/SPlayer`
  - Linux：`$XDG_CONFIG_HOME/SPlayer`（默认 `~/.config/SPlayer`）
  - 实现时统一以 `SPlayer` 名称为准（与 Electron productName 一致）。
- 子目录：
  - `config.json`：主进程 store 文件（**electron-store 兼容格式**，见 §7.4）
  - `logs/`：`YYYY-MM-DD.log`（dev 为 `logs/dev/YYYY-MM-DD.log`），`logs/external-media-integration/`
  - `DataCache/`：默认 `cachePath`；`DataCache/cache.db`、`DataCache/music/`、`DataCache/local-data/library.db`、`library.json`、`local-data/covers/<md5>.jpg`
  - `WebViewData/`：Tauri WebView 数据目录（通过 `WebviewWindowBuilder::data_directory` 指定，保证可移植模式生效；若平台不支持则至少保证主数据目录正确）
- 日志清理：启动时删除 `logs` 下修改时间早于 30 天的文件；单文件 2MB 上限（按日期分文件，写满轮转/截断行为与原 electron-log 接近即可）。
- 主页目录映射：`get-default-dir` 的 `documents/downloads/pictures/music/videos` 使用系统对应目录（Tauri path API）。

### 7.2 启动与生命周期

按原 `electron/main/index.ts` 与 IPC 初始化顺序实现：

1. 设置（仅 Tauri 需要）关闭 webview 组合安全相关配置前，先解析便携目录。
2. 单实例插件初始化（`tauri-plugin-single-instance`）：第二个实例启动时把 `argv/cwd` 传给首实例，触发 `attempt_protocol_from_args`（见 §7.10），并 `show/focus` 主窗口；首实例未拿到锁则立即退出。
3. 初始化日志、Store（`config.json`）。
4. 初始化原生能力：EMI 初始化（`logs/external-media-integration/` 日志目录、注册事件回调 → 向主窗口发 `media-event`、`enableSystemMedia()`）；托盘；MPV 服务状态；快捷键注册由渲染层触发（见 useInit）。
5. 启动内部 Bridge HTTP（随机端口、token）。
6. 启动 Sidecar（传 `--port 25884`、`--renderer-dir`、dev 标志、bridge URL、token）；等待健康检查（`http://127.0.0.1:25884/api` 或 `/__internal/health` 可访问，带超时与重试）；失败写日志（原逻辑会抛错；尽量弹错误日志/退出）。
7. 注册全部 IPC 路由（`ipc_invoke` / `ipc_send`）。
8. 创建加载窗口（hidden，ready-to-show 显示）和主窗口（hidden，按 store `window` 尺寸/边框设置加载）。
9. 创建托盘（主窗口句柄/发送事件）。
10. 若 `store.websocket.enabled`，尝试自动启动 WebSocket（见 §7.7），失败则置 `websocket.enabled=false`。
11. 主窗口 URL 就绪并渲染层挂载后会发送 `win-loaded`（见 §7.5）：销毁加载窗口 → 恢复 `window.maximized` → 应用 `window.zoomFactor` → `show()` + `focus()` → 首次启动 `set_always_on_top(true)` 100ms 后取消并 focus → 初始化 Windows 缩略图工具栏 → 首次处理启动参数中的 `orpheus://`（只处理一次）。
12. 应用运行期间：处理 deep-link、单实例、托盘点击（`show`）与菜单事件、`Reopen`（macOS Dock 点击显示主窗口）。
13. 退出清理（`quit-app`、托盘退出、`before-quit` 语义、系统退出）：
    - 标记 `app_quitting=true`（避免任务栏歌词关闭时把 `windowStates.taskbarLyric.visible` 写 false）
    - 注销全部全局快捷键
    - 关闭 EMI（`shutdown`）
    - 关闭任务栏歌词窗口（停止 watcher/service、恢复任务栏）
    - 停止并终止 MPV 进程
    - 停止 WebSocket 服务（sidecar 停止）
    - 终止 sidecar 子进程
    - 退出（退出码 0）
14. `win-restart` / `restart-app`：先停止 MPV（原 `win-restart` 逻辑；`restart-app` 仅 `app.relaunch(); app.exit(0)`），执行上述清理，然后重启当前可执行文件（保持参数；`tauri::AppHandle::restart()` 或 spawn 新进程后退出；保证单实例锁不阻塞新实例）。
15. 主窗口关闭事件：若未处于退出流程，拦截关闭并 `hide()`（对应 `main-window.ts` close 逻辑）；`quit-app`/托盘退出才真正退出。非 macOS 所有窗口被销毁时退出（Electron `window-all-closed` 语义）。

### 7.3 窗口系统（`windows/*.rs`）

所有窗口通过 `WebviewWindowBuilder` 编程创建（app.windows 可留空）。标签（label）统一：`main`、`load`、`lyric`、`taskbar-lyric`、`login`。

**主窗口（main）**
- 尺寸/位置：读取 store `window`（默认 `{width:1280,height:800,useBorderless:true}`）；`minWidth: 800, minHeight: 600`；`useBorderless` 决定 `decorations(!useBorderless)`（Electron `frame: !useBorderless`，`titleBarStyle` 在 Tauri 无对应，保持无边框模式一致；macOS 需验证无边框与拖拽/按钮）。
- 显示流程：初始 `visible(false)`；`show:false` + `win-loaded` 流程如 §7.2。
- 事件与持久化（对应 `main-window.ts`）：
  - `resized`/`moved`（Linux 用 `resized` 持续事件也可）→ 若未全屏、未退出流程，保存 `window` bounds（`x,y,width,height`）与 `maximized`。Electron 的 `Event::Moved/Resized` 需注意用逻辑坐标（DIP）转换，保存值与原 `getBounds()` 单位一致（Electron 是 DIP；Tauri 物理像素需除以 scaleFactor）。只在 `Resized`/`Moved` 完成后（或在移动/缩放结束时）写；对应 `focus`、`maximize`、`unmaximize` 也触发保存。保存方法：读当前 `window` 对象合并写入 `{...windowConfig, x,y,width,height, maximized}`（不要丢失 `useBorderless/zoomFactor` 等字段）。
  - `maximize` → 保存并发送 `win-state-change`（arg `true`）到主窗口；`unmaximize` → 保存并发送 `false`。
  - 全屏时（`is_fullscreen`）不保存 bounds。
  - 关闭请求拦截/隐藏（除非 quitting）。
  - 启动应用时 `store.window.maximized` 为 true 则在 `win-loaded` 后 `maximize()`；`window.zoomFactor` 则在 `win-loaded` 后设置缩放。
  - 窗口缩放 API：`set-zoom-factor(factor)` 限制 0.5–2.0，应用 `webview.set_zoom(safe)`，写 `store.window.zoomFactor=safe`，返回 true；`get-zoom-factor` 返回当前缩放（无窗口返回 1.0）。同时禁用 WebView 自带缩放快捷键干扰（Tauri 配置/初始化脚本），保证行为由应用自己控制。
  - 外链处理：拦截导航与新窗口；`http://`/`https://` 用系统浏览器打开；图片扩展名（`.png .jpg .jpeg .gif .webp .svg .bmp .ico`，忽略 query）导航时阻止并触发下载（保持原 `will-navigate` 逻辑，可通过 `on_navigation` + 下载 API 或前端 `<img>` 正常加载不受影响）。
  - 主窗口显示时向主窗口发 `lyricsScroll`（原 `show` 事件），使歌词滚动定位重新计算。
- 窗口标题：初始 `SPlayer`，随文档标题更新（`win-set-title`）。

**加载窗口（load）**
- 800×560 固定不可调整、最大化/最小化/全屏禁用、`alwaysOnTop: true`、`skipTaskbar: true`、`decorations: false`（沿用全局默认 frame:false）、初始隐藏，页面加载完成后显示。
- URL：生产 `http://localhost:25884/web/loading/index.html`；dev `http://localhost:14558/web/loading/index.html`。
- 收到 `win-loaded` 即销毁（若存在）。加载页“直接启动”按钮也发送 `win-loaded`（shim 生效）。

**桌面歌词窗口（lyric）**
- 创建参数（对应 `lyric-window.ts`）：宽度/高度读取 `store.lyric`（`width||800`、`height||180`，默认存储 `x=主屏工作区宽/2-400`, `y=工作区高-90`, `width=800`, `height=136`, `config=defaultLyricConfig`）；`minWidth:640,minHeight:140,maxWidth:1400,maxHeight:360`；`x/y` 存在则定位；透明 `transparent:true`、无阴影 `shadow:false`、`decorations:false`、`alwaysOnTop:true`、`skipTaskbar:true`、`resizable:true`、`minimizable:false/maximizable:false/fullscreenable:false`；初始隐藏（ready-to-show 后 `show_inactive`）；缩放强制 1.0（创建与加载后）。
- URL：`<origin>/?win=desktop-lyric#/desktop-lyric`（`win=desktop-lyric` 必须保留，用于跳过严格 COOP/COEP 头）。
- 标题：加载完成后设为 `SPlayer - 桌面歌词`。
- 事件：`resized` 保存 `lyric.width/height`；关闭事件向主窗口发送 `desktop-lyric:close`；`alwaysOnTop` 级别在显示时 `screen_saver`（Tauri 若只支持 bool，则 `set_always_on_top(true)`；macOS 视需要设置 NSWindow level）。
- 锁定状态/鼠标穿透：见 §7.6 歌词 IPC。

**登录窗口（login）**
- 1280×800，有边框，parent=main，独立持久化 Cookie/Storage（Electron 用 `session.fromPartition("persist:login")`，每次打开前清空 cookies/localStorage）：Tauri 通过 `WebviewWindowBuilder::data_directory(userDataDir.join("login-webview"))` 或独立 profile 实现隔离，并在创建前清空该目录下的 cookies/localStorage 数据（或使用平台 CookieManager 清理）。
- 加载 `https://music.163.com/#/login/`；页面加载完成后显示；每 1 秒轮询该窗口 Cookie 中的 `MUSIC_U`（需要各平台读取 WebView Cookie：Windows WebView2 `CookieManager`、macOS `WKHTTPCookieStore`、Linux WebKitGTK `CookieManager`；因为 `MUSIC_U` 可能为 HttpOnly，不能只靠 JS）。
- 读取到 `MUSIC_U` 后：停止轮询，向主窗口发送 `send-cookies` 事件，参数为 `MUSIC_U=<value>;`（包含末尾分号），销毁登录窗口，置空状态。
- 阻止新窗口创建；窗口被用户关闭时停止定时器。同时设置页面标题为 `登录网易云音乐（ 若遇到无响应请关闭后重试 ）`（原逻辑通过 executeJavaScript 每秒设置，保持近似效果即可）。

**任务栏歌词窗口（taskbar-lyric，仅 Windows）**
- 非 Windows：不创建窗口；`taskbar:*` IPC 仍注册（启动恢复逻辑会调用创建函数并记录“仅支持 Windows”日志）；on non-macOS（含 Linux）启用这些 channel（同原逻辑 initTaskbarIpc 在 !isMac 分支）。
- Windows 创建流程（对应 `taskbar-lyric-window.ts`）：
  - 加载 native taskbar-lyric（改造为进程内 Rust 调用，不再 `.node`）。
  - 创建 `TaskbarService(layout_callback)`；窗口属性：初始 `width=3000,height=200`（超大初始尺寸原因见源注释：Chromium layered window 视口只收缩不扩大，需保持足够大）、`minWidth:0,minHeight:0`、`type=toolbar`、`title="Taskbar Lyric"`、`frame:false`、透明、无阴影、不可 resize/move、不可最小化/最大化/全屏、`skipTaskbar:true`、`show:false`、背景透明 `#00000000`、独立 partition `persist:taskbar-lyric`（Tauri 可设置独立 data_directory 或忽略 partition 差异但需保证页面存储隔离）。
  - URL：dev `http://localhost:14558/windows/taskbar-lyric/index.html`；生产 `http://localhost:25884/windows/taskbar-lyric/index.html`（原 Electron 生产用 `loadFile`，Tauri 改用同源 HTTP，页面行为等价）。
  - 监听 F12 按键切换 detached devtools（可选保留）。
  - ready-to-show 后：取窗口原生 HWND（Tauri Windows `HWND`）校验非 0/n 转换（64 位安全），调用 TaskbarService `embed_window_by_ptr(hwnd as usize)`，`service.update(resolveLyricWidth())`（`store.taskbarLyric.maxWidth`，无效则 400）；启动 4 个 watcher：`RegistryWatcher("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Advanced", onLayoutChange)`、`RegistryWatcher("Software\\Microsoft\\Windows\\CurrentVersion\\Personalize", onLayoutChange)`、`UiaWatcher(onLayoutChange)`、`TrayWatcher(onLayoutChange)`；再启动 `TaskbarCreatedWatcher(onExplorerRestart)`。创建失败只 warn 不中断。
  - `onLayoutChange` → `service.update(resolveLyricWidth())`。
  - `onExplorerRestart` → 停止 4 个布局 watcher，`service.reinit()`，重新启动 4 个布局 watcher（注意不要再重建 TaskbarCreatedWatcher）。
  - 布局回调 `applyLayout(layout: JsTaskbarLayout)` 完全照搬源逻辑：
    - `pickSpace`：按 `taskbarLyric.position`（`auto|left|right`）选择 left/right 空间；auto 且 isCentered 选宽的一侧，否则选 right 非空优先。
    - DPI：`primaryDisplay.scaleFactor`（物理→DIP，round）；若 `availWidth < 120` 隐藏窗口；否则 `windowWidth = autoMaxWidth ? availWidth : min(maxWidth, availWidth)`；`windowX = anchor=="right" ? availX+availWidth-windowWidth : availX`；`set_bounds(DIP x,y,width,height)`；首次布局成功才 `show_inactive()`，之后若不可见则 `show_inactive()`；向任务栏窗口发 `taskbarLyric:layout` payload `{isCentered, systemType, isLight, anchor}`。
    - 不足/为空时隐藏窗口（避免残影）。
  - 窗口关闭事件：清空全局引用、清理 watcher/service、`tray.setTaskbarLyricShow(false)`；若 `!app_quitting` 写 `windowStates.taskbarLyric.visible=false`。
  - 创建成功/打开时 `tray.setTaskbarLyricShow(true)` 且写 `windowStates.taskbarLyric.visible=true`。
  - 启动时若 `store.windowStates.taskbarLyric.visible == true` 自动恢复创建窗口（在 IPC 注册时执行，对应 ipc-taskbar init）。
  - `taskbar:set-visible(visible)`、`taskbar:set-option(option, pushToWindow=true)`、`taskbar:sync-state`、`taskbar:sync-tick`、`taskbar:request-data`、`taskbar:get-option` 行为见 §7.6 / §7.7。

### 7.4 Store（`store.rs`，electron-store 兼容）

- 文件：`<userData>/config.json`；JSON 对象；点路径访问（`a.b.c`）；默认值如下（来自 `electron/main/store/index.ts`，**逐字段一致**）：
  ```json
  {
    "window": { "width": 1280, "height": 800, "useBorderless": true },
    "lyric": {
      "x": "<primaryWorkArea.width/2 - 400>",
      "y": "<primaryWorkArea.height - 90>",
      "width": 800, "height": 136,
      "config": "<默认 src/assets/data/lyricConfig.ts>"
    },
    "taskbarLyric": {
      "position": "auto", "autoMaxWidth": true, "maxWidth": 400, "colorMode": "taskbar",
      "doubleLine": true, "showTranslation": true, "showCover": true, "wordByWord": true,
      "fontSize": 14, "fontFamily": ""
    },
    "windowStates": { "taskbarLyric": { "visible": false } },
    "macos": { "statusBarLyric": { "enabled": false } },
    "proxy": "",
    "amllDbServer": "https://amlldb.bikonoo.com/ncm-lyrics/%s.ttml",
    "cachePath": "<userData>/DataCache",
    "cacheLimit": 10,
    "websocket": { "enabled": false, "port": 25885 },
    "downloadThreadCount": 8,
    "enableDownloadHttp2": true
  }
  ```
  - `lyric.x/y` 默认按主屏工作区（DIP）计算；读取不到显示器时回退到 1920×1080 计算得 x=560,y=990。
  - `lyric.config` 默认值来自 `src/assets/data/lyricConfig.ts`，同步一份到 Rust（或序列化到 JSON 资源）确保一致。
- `store-get(key)`、`store-set(key,value)`、`store-has(key)`、`store-delete(key)`、`store-reset(keys?)`：返回 true / 值；electron-store 的 `reset(keys?)` 恢复这些键默认值（或删除后回落默认），无参数重置全部为默认；每次 set/delete/reset 立即落盘（先写临时文件再 rename，避免损坏）。
- `store-export(rendererData)`：
  - 保存对话框 title "导出设置"，默认文件名 `${appName}_Settings_v${appVersion}_${timeStr}.json`（`timeStr = ISOString.replace(/[:.]/g, "-").slice(0,19)`，appName "SPlayer"，appVersion "3.1.1"），filters SPlayer Config json。
  - 写入 `{meta:{appName,version,timestamp,date}, electron: <store.store 完整对象>, renderer: rendererData}`，2 空格缩进 UTF-8。
  - 返回 `{success:true,path}`；取消 `{success:false,error:"cancelled"}`；异常 `{success:false,error:String(error)}`。
- `store-import()`：
  - 打开对话框 title "导入设置"，filters json，openFile。
  - 读取 JSON；解析失败 `{success:false,error:"invalid_json"}`；非对象 `{success:false,error:"invalid_format"}`。
  - 若 `settings.electron` 存在：`store.store = { ...store.store, ...settings.electron }`（**保留源码行为：整对象合并，不过滤 window**；这是原实现 quirk，不要“修正”，除非另行说明）；否则若 `!settings.renderer && !settings.meta`（旧版纯 electron-store 导出）：`store.store = settings`。
  - 返回 `{success:true,data:settings}`；取消 `{success:false,error:"cancelled"}`；异常 `{success:false,error:String(error)}`。
- 渲染层 `src/components/Setting/config/general.ts` 负责在成功导入后把 `data.renderer["setting-store"]`、`shortcut-store` 写回 localStorage 并刷新页面；保持该行为。

### 7.5 IPC 兼容层（Rust 侧）

- Tauri command：
  - `ipc_invoke(app, from_label, channel: String, args: Vec<Value>) -> Result<Value, String>`
  - `ipc_send(app, from_label, channel: String, args: Vec<Value>) -> Result<(), String>`
  - `win_set_title(app, title: String)`、`open_external(app, url: String)`（用于 shim）
  - `ipc_invoke` 的错误以可读字符串返回（前端 `invoke` reject）。原 Electron `ipcMain.handle` 抛错即 reject；保持。
- 事件发送：`emit_to_window(label, channel, payload_args)` → `app.emit_to(label, format!("splayer://ipc/{}", channel), json!({"args": payload_args}))`（注意 Tauri 2 `emit_to` 目标需使用 `EventTarget::webview_window(label)`；确保只发到目标窗口）。发送前检查窗口存在。
- 来源窗口 `from_label` 用于：
  - `win-*` 类通道作用于发起者窗口（`win-min`/`win-max`/`win-restore`/`win-hide`/`win-show`/`win-reload`），但 `win-show-main`/`win-loaded` 固定主窗口。
  - `choose-path`/`choose-image`/对话框父窗口使用发起者窗口。
  - `local-music-sync`/`download`/事件推送返回给发起窗口（原 `event.sender` 语义；一般主窗口）。
- **需要注意的通道冲突**：`download-progress` 同时用于更新器进度与下载器进度，原样保留：
  - 下载服务发 `{ id, percent(0..1), transferredBytes, totalBytes }`（`DownloadService.ts`）。
  - 更新器发 `{ percent(0..100), bytesPerSecond, transferred, total, delta }`（electron-updater 形状，渲染层只读 `progress.percent`）。
- `return-track-info`：渲染层响应主窗口 `request-track-info` 时通过 `send("return-track-info", payload)` 发送（`initIpc.ts`）。Rust 在发送 `request-track-info` 前注册 oneshot/等待者，收到 `return-track-info` 后完成 Bridge 请求（不需要保护多个并发可用队列，按原 `ipcMain.once` 语义一次一请求；2s 超时）。
- **完整 IPC 通道路由清单**（全部必须实现；参数/返回与源主进程一致）：

#### A. Store
| 通道 | 类型 | 行为 |
| --- | --- | --- |
| `store-get` | invoke(key)→Value | 取 store 值（含默认） |
| `store-set` | invoke(key,value)→true | 点路径写入并落盘 |
| `store-has` | invoke(key)→bool | 点路径存在（含默认） |
| `store-delete` | invoke(key)→true | 删除并落盘 |
| `store-reset` | invoke(keys?)→true | 清 keys/patch 默认或整体重置，落盘 |
| `store-export` | invoke(rendererData)→{success,path?/error?} | §7.4 |
| `store-import` | invoke()→{success,data?/error?} | §7.4 |

#### B. 窗口/系统/杂项（发送型）
| 通道 | 参数 | 行为 |
| --- | --- | --- |
| `win-loaded` | 无 | §7.2/7.3 显示主窗、销毁加载窗、恢复最大化/缩放、置顶闪烁、初始化 thumbar、处理启动协议 |
| `win-state` | invoke()→bool | 主窗口是否最大化（替代 sendSync） |
| `win-min` / `win-max` / `win-restore` / `win-hide` / `win-show` / `win-reload` | 无 | 作用于发送者窗口；show=show+focus；reload=重新加载页面 |
| `win-show-main` | 无 | 显示并聚焦主窗口 |
| `win-restart` | 无 | 停 MPV + 清理 + 重启应用（保留启动参数） |
| `win-set-title` | (shim) title | 设置发送者窗口标题 |
| `open-external` | (shim) url | 系统浏览器打开 http(s) |
| `send-to-main-win` | (eventName, ...args) | 向主窗口转发事件 `eventName` 及参数（歌词/任务栏窗口控制主窗口） |
| `win-state-change` | 事件(主窗口) bool | 最大化状态变化 |
| `set-zoom-factor` | invoke(factor)→true/undefined | 0.5–2.0 clamp，设置发送窗口缩放并写 `window.zoomFactor` |
| `get-zoom-factor` | invoke()→number | 发送窗口当前缩放，无窗口 1.0 |
| `prevent-sleep` | (val:boolean) | 阻止息屏（仅显示休眠阻止，对应 powerSaveBlocker "prevent-display-sleep"）：Windows `SetThreadExecutionState(ES_DISPLAY_REQUIRED|ES_CONTINUOUS)`，macOS `IOPMAssertion`（PreventUserIdleDisplaySleep），Linux D-Bus `org.freedesktop.ScreenSaver.Inhibit`/`org.gnome.SessionManager.Inhibit`；false 释放；重复 true 不重复创建/保存 ID |
| `quit-app` | 无 | 清理并退出应用 |
| `restart-app` | 无 | 重启（清理后重启；原逻辑直接 relaunch） |
| `open-dev-tools` | 无 | 打开主窗口 devtools（生产需启用 devtools feature） |
| `open-login-web` | 无 | 打开登录窗口 |
| `open-setting` | (type: SettingType, scrollTo?: string) | 显示/聚焦主窗口并向主窗口发 `openSetting` 事件带参数（注意该通道同时是 `ipc_send("open-setting", ...)` 的场景；主窗口 `initIpc` 监听 `openSetting` 事件） |
| `open-folder` | (path) | 解析路径并校验存在后在文件管理器中显示该项（opener reveal） |
| `open-log-file` | 无 | 在文件夹中显示当前日志文件（`logs/YYYY-MM-DD.log` 或 dev 路径） |
| `renderer-log` | (level, message, args[]) | 写作用域 `renderer` 日志；有 args 时附带输出 |
| `reset-setting` | 无 | `store.reset()` 全部恢复默认并写盘 |
| `set-proxy` | ({protocol, server, port}) | `proxyRules = "${protocol}://${server}:${port}"`；写 `store.proxy`；对 WebView 应用代理（见 §7.12；无法原生应用时记录并在代理层生效/提示） |
| `remove-proxy` | 无 | `store.proxy=""`；清除 WebView 代理 |
| `test-proxy` | invoke({protocol,server,port})→bool | 用该代理请求 `https://www.baidu.com`，HTTP 200 返回 true，否则/异常 false |
| `get-all-fonts` | invoke()→string[] | 枚举系统字体（`fontdb`/系统 API，等价 `font-list({disableQuoting:true})`；失败返回 `[]`） |
| `set-bar-progress` | (number\|"none") | 进度 = number/100；"none" 清除；更新主窗口任务栏进度条 |
| `set-bar-mode` | ("normal"\|"paused"\|"error"\|"indeterminate") | 设置进度条模式并刷新 |
| `set-bar` | (number\|"none"\|"indeterminate"\|"error"\|"paused"\|{progress,mode}) | 兼容旧版状态机（原 ipc-window.ts 逻辑：object → 保存；"indeterminate" → currentProgress=2 且 mode=indeterminate；"error"/"paused" 改模式；number=val/100；"none" 清除）后刷新 |
| `register-protocol` | (protocol) | 注册默认协议处理器（`orpheus`）；见 §7.10 |
| `unregister-protocol` | (protocol) | 取消默认协议注册 |

#### C. 快捷键 / 更新 / 协议
| 通道 | 类型 | 行为 |
| --- | --- | --- |
| `is-shortcut-registered` | invoke(accelerator)→bool | 查询全局快捷键是否已注册 |
| `register-all-shortcut` | invoke(allShortcuts)→string[]\|false | 主窗口不存在或参数为空返回 false；先注销全部；遍历对象每个含 `globalShortcut` 的项注册，回调向主窗口发送事件名（对象的 key，如 `playOrPause`、`openPlayer`）并带无参数；返回注册失败快捷键字符串数组 |
| `unregister-all-shortcut` | send | 注销全部全局快捷键 |
| `check-update` | (showTip:boolean) | 触发更新检查（见 §7.11）；showTip=false 时无更新不发通知 |
| `start-download-update` | send | 开始下载更新 |
| `install-update` | send | 安装并退出/重启 |
| 事件 `update-available`(主窗) | `UpdateInfoType` | `{tag?,version,files:[{url,sha512,size}],path,sha512,releaseDate,releaseName,releaseNotes,prerelease}`（UpdateApp 使用 version/releaseNotes；预发布由 version 正则判断） |
| 事件 `update-not-available`(主窗) | info | 仅 showTip 时发送；跳过/无结果时也发（版本 0.0.0 等）以结束 loading |
| 事件 `download-progress`(主窗) | `{percent,...}` | 0–100 |
| 事件 `update-downloaded`(主窗) | info | 下载完成 |
| 事件 `update-error`(主窗) | error | 发送错误消息/对象 |
| `protocol-url`(主窗事件) | url:string | 收到 `orpheus://` 链接后发送给主窗口（渲染层 `handleProtocolUrl`） |

#### D. 文件 / 本地音乐 / 下载 / 分析
| 通道 | 类型 | 参数 → 返回/行为 |
| --- | --- | --- |
| `file-exists` | invoke(path)→bool | 路径存在（access）返回 true；否则 false |
| `save-file` | invoke({targetPath,fileName,ext,content,encoding?})→{success:true} | 递归 `mkdir(targetPath)`，写入 `join(targetPath, fileName+"."+ext)`，默认 encoding "utf-8"；支持 `"utf-8"｜"gbk"｜"utf-16"｜"iso-8859-1"`（用 encoding_rs 转换）；失败抛错 |
| `get-default-dir` | invoke(type:"documents"\|"downloads"\|"pictures"\|"music"\|"videos")→string | 系统对应目录 |
| `local-music-sync` | invoke(dirs:string[])→{success,message?} + 事件流 | 调本地扫描：进度事件 `music-sync-progress` `{current,total}`（batches 每 50 个/每 50 文件及开始 `current:0,total`）；`music-sync-tracks-batch` 每次 1000 条处理后的 track（`processMusicList`：`name=title`，`cover` 转可加载 URL，`quality=bitrate??0`，保留 `track_number` 等原始字段）；结束后 `music-sync-complete {success:true}`；扫描锁冲突错误 "SCAN_IN_PROGRESS" → 直接返回 `{success:false,message:"扫描正在进行中，请稍候"}` 且**不发** complete；其他异常向发起窗口发 `music-sync-complete {success:false,message}` 并返回 `{success:false,message}` |
| `get-downloaded-songs` | invoke(dirPath)→Track[] | 扫描指定目录（ignoreDelete=true，仅更新数据库，不删除库中其他路径），返回 `getTracksInPath(dirPath)` 经 `processMusicList`；异常返回 `[]` |
| `get-music-metadata` | invoke(path)→Metadata | 经 sidecar `/__internal/metadata`：`{fileName, fileSize(MB=bytes/1024/1024 数值), common(music-metadata CommonTagsResult 形状，含 title/artist/album/albumartist/genre/year/track.no/disk.no/comment[{text}]/picture[{data(Buffer→字节标记),format}]/lyrics...), lyric(内置歌词 LRC 字符串), format(IFormat[codec,duration(秒),bitrate(bps),sampleRate,...]), md5(文件内容 MD5 hex), replayGain{trackGain,trackPeak,albumGain,albumPeak}}` |
| `set-music-metadata` | invoke(path, metadata)→true | 用 native-tools `write_music_metadata(path, SongMetadata, coverPath)` 写标签与封面；字段映射：`name→title||"未知曲目"`, `artist||"未知艺术家"`, `album||"未知专辑"`, `lyric||""`, `alia→description||""`, `albumArtist,genre,year,trackNumber,discNumber`；`cover` 为本地路径（非空才传）；失败抛错 |
| `get-music-lyric` | invoke(musicPath)→{lyric,format,external?,embedded?} | 经 sidecar `/__internal/lyric`（同源实现）：同目录外部歌词按 `ttml→yrc→lrc` 优先、大小写不敏感同名 `${baseName}.${ext}`，非空即用；否则解析内置标签歌词（`syncText` 转 LRC 或纯文本）；默认 `{lyric:"",format:"lrc"}` |
| `get-music-cover` | invoke(path)→{data:bytes,format:string}\|null | 经 sidecar `/__internal/cover`：首个内嵌 picture；否则尝试同路径同名 `.jpg` 返回 `image/jpeg`；否则 null；出错 reject |
| `read-local-lyric` | invoke(lyricDirs:string[], id:number)→{lrc,ttml} | 经 sidecar `/__internal/local-lyric`：对每个目录 glob `**/{,*.}${id}.ttml` 与 `.lrc`（不区分大小写），取首个存在的读取，二者都找到提前结束；失败忽略返回空串 |
| `delete-file` | invoke(path)→bool | resolve；不存在时内部抛错被 catch 返回 false；`unlink` 成功 true，失败 false（写日志） |
| `choose-image` | invoke()→string\|null | 打开文件对话框（图片 jpg/jpeg/png），返回首路径或 null |
| `choose-path` | invoke(title?, multiSelect=false)→string\|string[]\|null | 打开目录选择对话框（openDirectory+createDirectory，多选追加 multiSelections）；title 默认 "选择文件夹"；默认路径 downloads；确认按钮 "选择文件夹"；多选返回数组，单选返回首个；取消/异常 null（注意参数：有的调用只传无参，有的传 `(title,true)`） |
| `download-file` | invoke(url, options)→{status,message?} | 选项 `{fileName,fileType,path,downloadMeta?,downloadCover?,downloadLyric?,saveMetaFile?,lyric?,albumArtists?,songData?,skipIfExist?,threadCount?,referer?,enableDownloadHttp2?}`；完整复刻 `DownloadService.ts`：路径 resolve 并自动创建；`fileName+("." + fileType)`；`skipIfExist` 存在则 `{status:"skipped",message:"文件已存在"}`；临时目录 `downloadPath/.splayer_temp` 下载后再 rename 到最终文件；元数据由 songData 构建（artists 兼容数组/字符串，coverUrl 取 `coverSize.l||cover` 当 downloadCover）；进度回调发 `download-progress {id: songData?.id, percent(0..1), transferredBytes, totalBytes}`；`threadCount = options.threadCount||store.downloadThreadCount||8`；`enableHttp2 = options.enableDownloadHttp2 ?? store.enableDownloadHttp2`（布尔）；启用且 url http:// 时升级 https://；先尝试 Rust 下载器（多线程 Range/流式、重试、进度节流，保持 native-tools 行为）；成功后若 `lyric && saveMetaFile && downloadLyric` 写 `${fileName}.lrc`；错误若 message 含 "cancelled" 或 code Cancelled → `{status:"cancelled",message:"下载已取消"}`，否则 `{status:"error",message}`；成功后返回 `{status:"success"}`（原代码返回对象无 path 字段——DownloadManager 里用 `downloadResult.path || config.path`，`config.path` 为目录；保留）；活动任务按 `songData?.id` 记录供取消 |
| `cancel-download` | invoke(songId)→bool | 取消对应下载任务 token（找不到返回 false） |
| `check-if-same-path` | invoke(localFilesPath[], selectedDir)→bool | 都 resolve 后存在完全相等路径则 true |
| `check-if-subfolder` | invoke(localFilesPath[], selectedDir)→bool | resolve 后对每项 `relative(existing, selectedDir)` 非空、不以 `..` 开头且非绝对路径 → true |
| `analyze-audio` | invoke(filePath, options?:{maxAnalyzeTimeSec?:number})→AudioAnalysis\|null | 按源 `ipc-file.ts:366-442`：stat 不存在 null；`maxTime=options?.maxAnalyzeTimeSec ?? 60`；`CURRENT_VERSION`（见 §13 缺陷说明）；`normalizeKey=resolve 且 Win 下小写`；候选缓存键 `{fileKey, filePath}`（Win 额外加正反斜杠小写变体）；命中条件 `mtime===fileStat.mtimeMs && size===fileStat.size`，解析缓存 JSON 校验 `version===CURRENT_VERSION && data.analyze_window && abs(analyze_window-maxTime)<1.0`，命中且键不一致时回写缓存；未命中做同请求去重（`requestKey="${fileKey}|${maxTime}"`）后台线程执行 native tools `analyze_audio_file(path,maxTime)`；成功写入 `audio_analysis` 表 key=fileKey 且 data=JSON、mtime、size；返回数据或 null；异常 null |
| `analyze-audio-head` | invoke(filePath, options?)→AudioAnalysis\|null | 同上但 key=`${fileKey}|head|${maxTime}`；缓存命中条件仅 `mtime/size/version/analyze_window`（不校验 analyze_window≈maxTime）；调用 `analyze_audio_file_head`；日志记录开始/命中/完成；异常 null |
| `suggest-transition` | invoke(currentPath,nextPath)→TransitionProposal\|null | 两文件 stat 均存在才调用 native `suggest_transition`；否则 null；异常 null |
| `suggest-long-mix` | invoke(currentPath,nextPath)→AdvancedTransition\|null | 同上调用 `suggest_long_mix` |

#### E. 缓存（Rust，SQLite 与文件布局完全兼容）
| 通道 | 返回/行为 |
| --- | --- |
| `cache-list` | invoke(type)→{success:true,data:CacheListItem[]} 或 `{success:false,message}`；type: `music|lyrics|local-data|list-data`；DB 类型条目 `{key,size,atime,mtime}`；文件类型读取目录文件 `{key:文件名,size,atime:atimeMs,mtime:mtimeMs}` |
| `cache-get` | invoke(type,key)→{success,data:Buffer\|null}（byte marker）或 error；DB 类型读 `kv_cache`（需校验 entry.type===type，并更新 atime），文件类型安全路径校验后读文件并更新 atime（`utimes`） |
| `cache-put` | invoke(type,key,data)→{success,data:null} 或 error；支持 Buffer/Uint8Array/ArrayBuffer/string；写入前执行 `checkAndCleanCache()`（10 分钟节流、超 `cacheLimit` GB 时按 music→lyrics→list-data→local-data 顺序、按 atime 最久未用清理，至少腾出超出量+100MB；`cacheLimit<=0` 不限制）；DB 类型写入 `kv_cache(key,type,data,size,mtime,atime)`（INSERT OR REPLACE）；文件类型确保父目录存在、写文件并更新大小统计 |
| `cache-remove` | invoke(type,key)→{success,data:null}；DB 按 key 删除（原实现不校验 type）；文件安全路径删除并减大小 |
| `cache-clear` | invoke(type)→{success,data:null}；DB `DELETE WHERE type=?`；文件目录递归删除后重建、大小归零 |
| `cache-clear-all` | invoke()→{success,data:null}；`DELETE FROM kv_cache` + `VACUUM`，清空并重建 `music`、`local-data` 目录，大小归零（“软清空”保留 DB 文件） |
| `cache-size` | invoke()→{success:data:number}；文件大小统计 + `cache.db`/`-wal`/`-shm` 实际大小 |
| `music-cache-check` | invoke(id,quality?,md5?)→ string(path)\|null（异常返回 null）；完全按 `MusicCacheService.hasCache`：key `${id}_${quality}.sc`；指定 quality 只查该文件；未指定按音质权重（qualityPriority: master100,dolby95,spatial90,surround85,hi-res80,sq70,hq60,mq50,lq40,standard40，同权重按 mtime 新优先）遍历 `music` 目录匹配 `${id}_*.sc`；提供 expectedMD5 时计算文件 MD5 校验，不匹配删除文件并继续下一个候选（指定 quality 直接返回 null）；无 expectedMD5 直接返回首个候选路径 |
| `music-cache-download` | invoke(id,url,quality?)→{success:true,path}\|{success:false,message}；key `${id}_${quality||"standard"}.sc`；同 key 下载任务合并复用；写入 `${filePath}.tmp` → 校验存在且非空 → rename 到目标 → 更新缓存大小；失败清理 `.tmp` 返回 message；下载用 native DownloadTask（4 线程、无元数据、无进度、enableHttp2=store.enableDownloadHttp2??true） |

**CacheService 初始化细节**（`init()` 幂等，启动时由 cache IPC 触发）：
- 确保 `cachePath` 存在；打开/创建 `cachePath/cache.db`（SQLite WAL；表 `kv_cache(key TEXT PRIMARY KEY,type TEXT NOT NULL,data BLOB,size INTEGER,mtime INTEGER,atime INTEGER)`；索引 `idx_type(type)`、`idx_atime(atime)`）。
- 对 `music`、`local-data`：目录不存在则创建；存在则清理其中 `.tmp` 文件；计算初始目录总大小。
- 若存在旧的 `lyrics`、`list-data` 目录（旧文件缓存）则递归删除。
- 初始化后触发一次 `checkAndCleanCache()`（异步，不阻塞）。
- 路径安全校验：`resolve(dir,key)` 必须位于 `resolve(dir)` 之内，否则错误 "非法的缓存 key"。

#### F. 桌面歌词（lyric IPC）
Rust 必须完整复刻 `electron/main/ipc/ipc-lyric.ts` 与 `lyric-window.ts`：

| 通道 | 类型 | 行为 |
| --- | --- | --- |
| `desktop-lyric:toggle` | send(val:boolean) | true：若窗口不存在则创建（初始位置、缩放 1.0、绑定主窗口 move/resize 监听、若锁定则 `ignore_mouse_events(true, forward)`），已存在则 `show_inactive`；`set_always_on_top(true, screen-saver 级别)`；false：解绑监听并关闭窗口 |
| `desktop-lyric:update-data` | send(data) | 若歌词窗口存活则直接转发给歌词窗口（payload 透传；主窗口还会在收到 `desktop-lyric:request-data` 后发送完整快照数据到该通道，由歌词窗口接收） |
| `desktop-lyric:set-option` | send(option, callback=false) | 读取旧 `store.lyric.config`，与 option 浅合并（旧存在则 `{...prev,...option}`，否则 option）写入 `lyric.config`；若 `callback` 为 true 且歌词窗口存活，向其发 `desktop-lyric:update-option`（newOption）；若主窗口存活，也向主窗口发 `desktop-lyric:update-option`（newOption） |
| `desktop-lyric:get-option` | invoke()→config | 返回 `store.lyric.config`；若歌词窗口存活额外向歌词窗口发 `desktop-lyric:update-option` |
| `play-status-change` | send(status) | 若歌词窗口存活发 `desktop-lyric:update-data {playStatus: status}`（该通道同时被托盘/缩略图/WebSocket 监听，处理可合并） |
| `play-lyric-change` | send(lyricData) | 若 lyricData 为 truthy 且歌词窗口存活，向歌词窗口发 `desktop-lyric:update-data`（lyricData）；同时供 WebSocket 广播 |
| `desktop-lyric:get-bounds` | invoke()→{x,y,width,height} | 歌词窗口存活则返回其逻辑坐标 bounds，否则 `{}` |
| `desktop-lyric:get-screen-size` | invoke()→{width,height} | 主屏**工作区**尺寸（DIP；`workAreaSize`，排除任务栏） |
| `desktop-lyric:get-virtual-screen-bounds` | invoke()→{minX,minY,maxX,maxY} | 所有显示器工作区（DIP）的外接包围盒（支持负坐标）；Tauri monitor 需换算 DIP |
| `desktop-lyric:move` | send(x,y,width,height) | 设置歌词窗口 bounds（逻辑坐标），并写 `lyric.x/y/width/height` |
| `desktop-lyric:resize` | send(width,height) | 设置 bounds `{width,height}` 并写 `lyric.width/height` |
| `desktop-lyric:set-height` | send(height) | 读当前宽度，设置 bounds height，写 `lyric.height` |
| `desktop-lyric:toggle-fixed-size` | send({width,height,fixed}) | fixed=true → 设置最大尺寸 `(width,height)`；false → 恢复最大尺寸 `(1400,360)` |
| `desktop-lyric:request-data` | send | 若歌词窗口与主窗口都存活，向主窗口发 `desktop-lyric:request-data`（主窗口回发完整数据到 update-data） |
| `desktop-lyric:close` | send | 若歌词窗口存活则关闭窗口（触发其关闭事件→向主窗发 `desktop-lyric:close`） |
| `desktop-lyric:toggle-lock` | send({lock,temp}) | 更新模块内 `isLocked`（temp=false 时）；若歌词窗口存活：lock→`ignore_mouse_events(true, forward)`，否则 `ignore_mouse_events(false)`；temp=true 直接返回；否则写 `lyric.config.isLock=lock` 并向主窗口发 `desktop-lyric:update-option(config)` |
| 事件 `desktop-lyric:update-option`(主窗/歌词窗) | config | 设置/开关变化同步 |
| 事件 `desktop-lyric:update-data`(歌词窗) | data | 歌词/播放/加载数据（渲染层 `DesktopLyric/index.vue` 监听，含 `sendTimestamp` 等字段合并处理） |
| 事件 `desktop-lyric:close`(主窗) | 无 | 歌词窗口被关闭时通知主窗口把 `showDesktopLyric` 置 false |
| 事件 `desktop-lyric:request-data`(主窗) | 无 | 歌词窗口请求全量数据 |

**歌词窗口鼠标穿透注意事项**：
- 锁定状态 `isLocked` 初始来自 `store.lyric.config.isLock ?? false`（模块加载时读取一次）；`set-option` 仅更新 store，锁定行为变更依赖 `desktop-lyric:toggle-lock`（设置界面/托盘/歌词页均走 toggle-lock），保持该语义。
- Electron `setIgnoreMouseEvents(true, {forward: true})` 允许鼠标移动事件继续进入页面（悬停显示解锁按钮）；且主窗口 move/resize 期间临时改为不放行（`onMoveOrResize` 立即 `false` 并在 300ms 去抖后恢复 `true`；`moved/resized` 结束立即恢复；Linux 无 moved/resized 事件仅 move/resize 防抖）。Tauri `set_ignore_cursor_events(true)` 不支持 forward 参数；需按平台实现等价行为（Windows/macOS 可用原生 hit-test/鼠标转发 hook，Linux 视平台能力降级；至少保证锁定后点击穿透、悬停/主窗口操作期间不穿透的行为接近；GOAL 验收允许以手动验证为准，若无法完全 forward，记录已知平台差异并在实现中尽量模拟）。默认 transport 需在实现时验证。

#### G. 媒体控件 / Discord（EMI）
- 初始化：主进程启动即 `initialize(logDir=userData/logs/external-media-integration)`、注册事件回调（回调中向主窗口发 `media-event`，payload 为 `SystemMediaEvent`：`{type, positionMs?, rate?, volume?}`，`type` 取值 `'Play'|'Pause'|'Stop'|'NextSong'|'PreviousSong'|'ToggleShuffle'|'ToggleRepeat'|'SetRate'|'SetVolume'|'Seek'`）、`enableSystemMedia()`。
- 通道（send）：

| 通道 | 行为 |
| --- | --- |
| `media-update-metadata` | payload `MetadataParam {songName,authorName,albumName,coverData?:bytes,originalCoverUrl?,ncmId?,duration?}` → EMI `update_metadata`（Discord + 系统媒体控件） |
| `media-update-play-state` | `{status:"Playing"\|"Paused"}` |
| `media-update-playback-rate` | `{rate}` |
| `media-update-volume` | `{volume}`（0..1） |
| `media-update-timeline` | `{currentTime,totalTime,seeked?}`（毫秒） |
| `media-update-play-mode` | `{isShuffling,repeatMode:'None'\|'Track'\|'List'}` |
| `discord-enable` | 启用 Discord RPC（注意前端随后立即发 discord-update-config） |
| `discord-disable` | 禁用 Discord RPC |
| `discord-update-config` | `{showWhenPaused,displayMode:'Name'\|'State'\|'Details'}` |
| 事件 `media-event`(主窗) | 系统媒体按键回调，由 `MediaSessionManager` 处理（play/pause/next/prev/seek/rate/volume/shuffle/repeat 等） |

#### H. MPV（端口与进程管理与源 `MpvService.ts` 完全一致）
- 进程参数（顺序/字面量一致）：`--idle=yes`、`--input-ipc-server=<socket>`、`--no-video`、`--no-terminal`、`--cache=yes`、`--demuxer-max-bytes=120MiB`、`--demuxer-readahead-secs=120`、`--audio-device=<currentAudioDevice>`、`--audio-channels=auto`、`--demuxer-lavf-o=fflags=+discardcorrupt`；`autoPlay=false` 追加 `--pause=yes`；有 `title` 追加 `--force-media-title=<title>`。
- socket 路径：Windows `\\.\pipe\mpv-socket`（用命名管道客户端），其他 `${userData}/mpv-socket`（启动前删除旧 socket）。
- 连接重试 20 次×500ms；连接成功后 `observe_property`：id 1 `time-pos`、2 `pause`、3 `volume`、4 `metadata`、5 `duration`；命令队列在未连接时排队；连接后应用 `pendingInitialVolume`。
- JSON IPC 按行解析；事件转发给主窗口：
  - `mpv-property-change` payload `{name,value}`（来源 property-change 事件或带 id 的响应）
  - `mpv-file-loaded`（无参数；同时 `get_property pause`）
  - `mpv-playback-restart`（无参数）
  - `mpv-ended` payload `reason`
- `play(url,title?,autoPlay=true)`：新请求覆盖旧 pending；等待 `file-loaded` 15s 超时 reject "等待 MPV file-loaded 超时"；每次播放重启进程；停止时先 `quit` 等退出，2s 超时 `SIGKILL`；`terminate` 销毁客户端、kill 500ms 后强杀、清空队列/pending。
- URL 规范化保持源 `normalizeMpvLoadTarget`：非 file:// 也走 normalizeLocalPath（Win 下 `//`→`\\`、盘符 `/`→`\\`）；file:// 解析 UNC/百分号解码后本地路径。
- 通道：
  - `mpv-check-installed` invoke→`{installed:boolean}`（win `where.exe mpv`，其他 `which mpv`）
  - `mpv-start` invoke→`{success}`/`{success:false,error}`
  - `mpv-play` invoke(url,title?,autoPlay=true)→`{success}`/`{success:false,error}`
  - `mpv-stop`、`mpv-pause`、`mpv-resume`、`mpv-seek(seconds)`、`mpv-set-volume(volume 0..100)`、`mpv-set-rate(rate)` send
  - `mpv-get-audio-devices` invoke→`{success:true,devices:[{id,description}]}`/`{success:false,error,devices:[]}`（执行 `mpv --audio-device=help` 解析 `^\s*'([^']+)'\s*\((.+)\)\s*$`）
  - `mpv-set-audio-device` invoke(deviceId)→`{success}`/`{success:false,error}`（保存 currentAudioDevice，如已连接则 `set_property audio-device`）
  - `mpv-get-current-audio-device` invoke→`{success:true,deviceId}`/`{success:false,error}`（默认 `"auto"`）

#### I. WebSocket 服务（Sidecar 持有实现，Rust 代理 IPC；协议见 `docs/socket.md`）
- IPC：`socket-start` invoke→`{success:true,data:{port}}` / `{success:false,message}`；检查 store.websocket.port 存在性（默认 25885）先 testPort 不可用报错 `端口 ${port} 不可用，请先测试并保存可用端口`；启动成功后写 `store.websocket={enabled:true,port}`。`socket-stop` invoke→停止并写 `websocket.enabled=false`，返回 `{success:true,data:null}` 或错误结果。`socket-status` invoke→`{success:true,data:{running:boolean,port:number|null}}`。`socket-test-port` invoke(port)→`{success:true,data:null}` 或 `{success:false,message:"端口 ${port} 不可用"}`。
- 自动启动：启动流程中若 `store.websocket.enabled` 为 true，尝试 start（同 IPC 逻辑）；成功写回 `{enabled:true,port}`；失败写 `websocket.enabled=false`（对应 `SocketService.tryAutoStart`）。
- 服务行为（保持 `SocketService.ts` + `SocketService` 客户端协议）：
  - 连接即发 `{type:"welcome",data:{message:"欢迎连接到 SPlayer WebSocket 服务",timestamp:Date.now()}}`。
  - 文本消息 `PING`（trim 后大写）→ 回复纯文本 `PONG`。
  - JSON 解析失败 → `{type:"error",data:{message:"消息格式错误，请发送有效的 JSON 格式消息",received: message.substring(0,100)}}`；根非对象 → `{type:"error",data:{message:"消息格式错误，根对象必须是对象类型"}}`；缺 `type` → `{type:"error",data:{message:"消息格式错误，缺少 type 字段"}}`；未知类型 → `{type:"error",data:{message:"未知的消息类型: <type>"}}`。
  - `control`：`data.command` 映射 `toggle→playOrPause`、`play→play`、`pause→pause`、`next→playNext`、`prev→playPrev`；成功响应 `{type:"control-response",data:{success:true,command,message:"<命令名>命令已执行"}}`（命令名映射：播放/暂停切换、播放、暂停、下一曲、上一曲）；主窗口不可用 → `{type:"error",data:{message:"应用程序未找到或已销毁"}}`；缺 command → `{type:"error",data:{message:"缺少 command 参数"}}`；未知命令 → `{type:"error",data:{message:"未知的控制命令: <cmd>"}}`；执行失败 → `{type:"error",data:{message:"执行<命令名>命令失败"}}`。
  - `get-song-info` → 通过 Bridge track-info 回复 `{type:"song-info",data:trackInfo}`；失败 `{type:"error",data:{message:"获取当前播放信息失败"}}`。
- 广播：Rust 在收到这些 `ipc_send` 通道时转发给 sidecar `/__internal/socket/emit`：
  - `play-status-change` (status bool) → `{type:"status-change",data:{status,timestamp}}`
  - `play-lyric-change` (lyricData) → 若 `lrcData` 与 `yrcData` 都假值则不广播；否则 `{type:"lyric-change",data:{lrcData,yrcData,timestamp}}`
  - `play-song-change` (options) → `{type:"song-change",data:{...options,timestamp}}`
  - `set-progress` ({currentTime,duration}) → 二者任一 undefined 不广播；否则 `{type:"progress-change",data:{currentTime,duration,timestamp}}`
- 绑定 `127.0.0.1`；仅当先 `testPort` 可用才启动；关闭时关闭所有客户端并清理。

#### J. 托盘 / 缩略图 / 歌词状态同步（非 IPC 或内部通道）

**托盘（`electron/main/tray/index.ts` 全量行为）**
- 图标：Windows `public/icons/tray/tray.ico` 缩放到 20×20；macOS `tray-light.png`（模板图，19×19，`setTemplateImage(true)`，失败回退资源 icon）；Linux `tray@32.png` 缩放 20×20。
- 菜单（顺序、文案、图标随明暗主题切换，图标 `public/icons/tray/{icon}-{light|dark}.png`，16×16；无图标则回退 `-dark`）：
  1. `id:"name"`, label=playName（默认 "未播放歌曲" 截断：`setPlayName` 若长度 >20 截断+`...`；初始 `playName` 在托盘初始化为 "未播放歌曲"，`setPlayName` 前 `setTitle(appName)` 设置托盘标题/提示为 "SPlayer"），icon `music`，点击 show+focus 主窗口
  2. 分隔线
  3. `id:"toggle-like-song"`，label 依据 `likeSong`：`"从我喜欢中移除"`/`"添加到我喜欢"`，icon `like`/`unlike`，点击向主窗发 `toggle-like-song`
  4. `id:"shuffle"`，label `shuffleMode==="heartbeat"?"心动模式":"随机播放"`，icon `shuffle`，checkbox checked=`shuffleMode!=="off"`，点击向主窗发 `toggleShuffle`
  5. `id:"repeatMode"`，label：one→"单曲循环"、off→"不循环"、list→"列表循环"；icon `repeat-once`/`repeat`；子菜单 radio：列表循环(`changeRepeat","list"`)、单曲循环(`"one"`)、关闭循环(`"off"`)（分别向主窗发事件）
  6. 分隔线
  7. `id:"playNext"` label "上一曲" icon `prev` → 主窗 `playPrev`
  8. `id:"playOrPause"` label=`playState==="pause"?"播放":"暂停"`，icon=`play`/`pause`，点击向主窗发 `play` 或 `pause`
  9. `id:"playNext"`（源码重复 id，保留）label "下一曲" icon `next` → 主窗 `playNext`
  10. 分隔线
  11. `id:"toggle-desktop-lyric"` label `${desktopLyricShow?"关闭":"开启"}桌面歌词` icon `lyric` → 主窗 `desktop-lyric:toggle`
  12. `id:"toggle-desktop-lyric-lock"` label `${desktopLyricLock?"解锁":"锁定"}桌面歌词` icon `lock`/`unlock`，visible=desktopLyricShow；点击：更新 `store.lyric.config.isLock = !desktopLyricLock`，取新 config 向歌词窗口发 `desktop-lyric:update-option`（注意这里不向主窗发；同时图标与 state `desktopLyricLock` 由后续 renderer 的 `desktop-lyric:toggle-lock` 同步？`desktopLyricLock` 初始 false，由 ipc 通道更新；保留原实现）
  13. `id:"toggle-taskbar-lyric"` label `${(isMac?isMacosLyricEnabled:taskbarLyricShow)?"关闭":"开启"}${isMac?"状态栏":"任务栏"}歌词` icon `lyric`，visible=`isWin||isMac` → 主窗 `toggle-taskbar-lyric`
  14. 分隔线
  15. `id:"setting"` label "全局设置" icon `setting` → 主窗 show+focus 并发送 `openSetting`（无参数）
  16. 分隔线
  17. `id:"exit"` label "退出" icon `power` → 退出应用（走清理流程）
- 托盘状态（由 IPC 通道更新，见 §7.5 事件）：`play-status-change` 更新 playState ("play"/"pause") 并重建菜单；`play-song-change` 更新 currentSongTitle/title/playName（`play-song-change` 参数可能为 `null`（`music.ts` 清空时发 `null`），需容错：title 默认 appName "SPlayer"）；`play-mode-change` 更新 repeat/shuffle；`like-status-change` 更新 likeSong；`desktop-lyric:toggle` 更新 desktopLyricShow；`desktop-lyric:toggle-lock` 更新 desktopLyricLock。
- 另外托盘 IPC 模块 `ipc-tray.ts` 收到 `play-status-change` 时若歌词窗口存活会向歌词窗口转发 `play-status-change`（歌词窗口页面未监听但保留）；`play-song-change` 在 macOS 且状态栏歌词启用时不更新托盘标题（只 `setPlayName`）；`play-status-change` 参数是布尔状态（`statusStore`/player 发送 bool），`setPlayState` 映射 `status ? "play" : "pause"`。注意原 `tray.setPlayState` 类型有 `"loading"` 但未用到。
- 托盘点击（左键单击）→ `win.show()`（不 focus，保持原行为；亦可 show+focus 视平台一致性要求，尽量与原一致仅 show）。
- 主题变化（系统明暗切换）→ 重建菜单图标。
- 托盘标题/提示：`setTitle(title)` 同时 `set_title` 与 `set_tooltip`（Windows 对 title 支持见平台；尽量调用 Tauri tray `set_title` 与 `set_tooltip`）。

**Windows 缩略图工具栏（thumbar）**
- 仅 Windows 生效；主窗口显示后初始化（`win-loaded` 时）。按钮：prev、play/pause（按当前播放状态切换图标）、next；tooltip "上一曲/播放/暂停/下一曲"；图标随系统主题 `public/icons/thumbar/{prev,next,play,pause}-{light|dark}.png`；点击分别向主窗口发 `playPrev`、`play`/`pause`、`playNext`。
- `play-status-change` IPC 更新 thumbar 状态并刷新；主题变化刷新按钮图标；使用 Win32 `ITaskbarList3::ThumbarButtons_Add`（自建 COM 隐藏消息窗口接收按钮点击）实现；窗口销毁/退出清理。

**任务栏歌词 IPC（`ipc-taskbar.ts`）**
| 通道 | 行为 |
| --- | --- |
| `taskbar:get-option` | invoke→`store.taskbarLyric` 完整对象 |
| `taskbar:set-option` | send(option, pushToWindow=true)：仅允许写入 `DEFAULT_TASKBAR_LYRIC_SETTINGS` 中存在的键（白名单）；逐键 `store.set("taskbarLyric."+key,value)`；若 key 为 `position`/`autoMaxWidth`/`maxWidth` 标记 layoutAffected；若 pushToWindow 向任务栏窗口发 `taskbarLyric:configChange` 带完整 config；若 layoutAffected 则 `apply_taskbar_lyric_layout()`（service.update(宽度)） |
| `taskbar:set-visible` | send(visible:bool)：true→创建窗口；false→关闭窗口 |
| `taskbar:sync-state` | send(payload)：向任务栏窗口转发 `taskbar:sync-state`（在 Windows）；macOS 走状态栏歌词逻辑（见下） |
| `taskbar:sync-tick` | send(payload tuple [currentTime,duration,offset])：向任务栏窗口转发（Windows）；macOS 走状态栏逻辑 |
| `taskbar:request-data` | send：若主窗口存活向主窗口发 `taskbar:request-data`；并调用 `apply_taskbar_lyric_layout()` |
| 事件 `taskbarLyric:layout`(任务栏窗) | `{isCentered,systemType,isLight,anchor}`（见 §7.3 applyLayout） |
| 事件 `taskbarLyric:configChange`(任务栏窗) | 完整 `TaskbarLyricSettings` |
| 事件 `taskbar:request-data`(主窗) | 主窗口 `initIpc` 监听并组装 `full-hydration` 等回推（见前端 `initIpc.ts`、`windows/shared/useNowPlayingSync.ts`，前端逻辑原样保留；Rust 只需转发即可） |
| 事件 `taskbar:sync-state` / `taskbar:sync-tick`(任务栏窗) | 原样转发主窗口发出的 payload（`SyncStatePayload` / `[number,number,number]`） |

注意 Windows 分支（`!isMac`）下 `initTaskbarIpc` 注册上述通道；macOS 分支由 `initMacStatusBarIpc` 注册 `macos-lyric:toggle` 和 `taskbar:sync-state`/`sync-tick`/`request-data`（不注册 Windows 的转发/设置通道）。Linux 走 `!isMac` 分支（注册 `taskbar:*` 通道，但窗口仅 Windows 创建，点击开启/关闭不报错）。

**macOS 状态栏歌词（`ipc-mac-statusbar.ts` 全量逻辑移植到 Rust）**
- 初始读取 `store.macos.statusBarLyric.enabled ?? false`；禁用时托盘标题恢复 `currentSongTitle`。
- `macos-lyric:toggle(show)`：写 `store.macos.statusBarLyric.enabled=show`；托盘 `initTrayMenu()` 刷新；主窗口存活时发 `setting:update-macos-lyric-enabled`(show)，show=true 时还发 `taskbar:request-data`；show=false 时托盘标题恢复当前歌名并停止插值计时器，清空/停止状态保持。
- 监听 SYNC_STATE：
  - `lyrics-loaded`：更新 `macLyricLines = payload.data.lines`（注意任务栏歌词只传主歌词，bg 过滤在渲染层 `sendTaskbarLyrics`）；`macLastLyricIndex=-1`；强制刷新显示。
  - `playback-state`：更新 `macIsPlaying`；若为 false 停止插值计时器并强制刷新一次。
  - `full-hydration`：从 `payload.data.lyrics.lines`、`payload.data.playback.isPlaying`、`playback.tick [currentTime,duration,offset]` 同步状态；强制刷新；若播放中启动插值。
- 监听 SYNC_TICK `[currentTime, duration, offset]`：若 currentTime 定义且 `!(abs(currentTime-macCurrentTime)<=100 && macIsPlaying)` 则校准 `macCurrentTime=currentTime; macLastUpdateTime=now`；offset 定义则更新；强制刷新显示；播放中确保插值计时器运行。
- 监听 REQUEST_DATA：向主窗口转发 `taskbar:request-data`。
- 算法完全照搬：`findCurrentLyricIndex`（`targetTime=currentTime-offset+300`，从后往前找第一个 `startTime<=targetTime` 的行，找不到 -1）；`updateMacStatusBarLyric(force=false)`：若功能未启用或 lyricLines 为空 → tray.setTitle(getCurrentSongTitle())；计算 index，非 force 且 index 未变跳过；currentLyric = index!=-1 ? 该行 words 拼接 trim : 当前歌名；tray.setTitle(currentLyric)。
- 插值计时器：50ms 间隔，基于 `macLastUpdateTime` 累加 `macCurrentTime += elapsed`，启动/停止与清空逻辑同源；`macOffset` 初值 0，`macCurrentTime=0`，`macLastUpdateTime=0`，`macLastLyricIndex=-1`。
- `setTitle` / `setToolTip` 同步（同托盘）。

**`set-progress` / 歌词变更事件同时会影响 WebSocket**（见 §7.5 I）。

### 7.6 前端 `initIpc`/播放器事件流（原样依赖，Rust 只需按上表发送）
- 主窗口加载完成后 `useInit` 发送 `win-loaded`，并 `invoke("taskbar:get-option")` 初始化 `statusStore.showTaskbarLyric = taskbarConfig?.enabled ?? ...`，再发送 `taskbar:set-option {enabled:...}, true`；发送 `desktop-lyric:toggle(statusStore.showDesktopLyric)`；若开启检查更新发 `check-update,false`；macOS 状态栏歌词启用则发 `taskbar:request-data`；延迟 500ms 若桌面歌词开启发 `win-show-main`。
- 主窗口 `initIpc` 注册的监听（Rust 必须按原参数发送）：`play`,`pause`,`playOrPause`,`playPrev`,`playNext`,`volumeUp`,`volumeDown`,`seekForward`,`seekBackward`,`changeRepeat(mode)`,`toggleShuffle(mode)`,`toggle-like-song`,`openSetting(type,scrollTo)`,`desktop-lyric:toggle`,`desktop-lyric:close`,`toggle-taskbar-lyric`,`setting:update-macos-lyric-enabled(enabled)`,`taskbar:request-data`（→组装 full-hydration 回发 `taskbar:sync-state`、发 `mac-statusbar:update-progress`（该通道主进程无监听，可忽略）、`sendTaskbarCoverColor`）、`desktop-lyric:request-data`、`update-not-available`、`update-available(info)`、`download-progress(progress)`、`update-downloaded`、`update-error(error)`、`protocol-url(url)`、`request-track-info`（→回发 `return-track-info` 数据对象见 §7.5 J/control）。这些均是 renderer 端无改动依赖的事件名。

### 7.7 本地音乐 / 下载 / 分析（native-tools 进程内化）

将 `native/tools` 改造为 `src-tauri/crates/native-tools`：
- `scanner.rs`：完整保留扫描算法：
  - 扩展名白名单（37 种：mp3,flac,wav,aac,m4a,ogg,opus,wma,ape,wv,alac,aiff,aif,dsf,dff,mpc,tak,tta,ac3,dts,thd,truehd,mka,mkv,mp4,m4v,mov,webm,asf,amr,au,ra,rm,3gp）；
  - 遍历 `jwalk` `skip_hidden(true)`；忽略 `<1024` 字节文件；已有 DB 快照中 mtime 差 <1ms 且 size 相同且封面仍存在则跳过；lofty 读取，`title` 缺失用文件名，`artist` 缺失 "未知艺术家"，`album` 缺失 "未知专辑"，track 号来自 `tag.track()`；无标题且 duration<30000ms 跳过；封面：读取首个 picture，按 256×256 Lanczos3 存 `{md5(path)}.jpg`（已存在复用，不重复写）；id=`md5(path)` 十六进制字符串；`duration` 毫秒、`bitrate` kbps*1000（`audio_bitrate()`）、`mtime` 毫秒浮点、`size` 字节、`path` 使用 `/` 分隔、`cover` 为封面文件名或空；
  - 事件回调改为 Rust 回调/tokio channel：开始 `progress {current:0,total}`；每 50 个 track 一批 `batch`（`batch_buffer` 50 条）；每 50 进度或结束时 `progress {current,total}`；结束发送 `end` 含 `deletedPaths`（DB 快照中未在本次扫描路径集合内的路径）；转换逻辑在 `LocalMusicService`：`batch` 写入 `LocalMusicDB.addTracks`；`end` 时若 ignoreDelete=false 删除 `deletedPaths`。扫描互斥锁 `isRefreshing`，并发调用抛 `SCAN_IN_PROGRESS`。
- `local_music_db.rs`（`LocalMusicDB.ts` 等价）：SQLite WAL + `synchronous=NORMAL`；表：
  - `tracks(id TEXT PRIMARY KEY, path TEXT NOT NULL UNIQUE, title TEXT, artist TEXT, album TEXT, duration REAL, cover TEXT, mtime REAL, size INTEGER, bitrate REAL, track_number INTEGER)`；自动同步缺失列（`PRAGMA table_info` + ALTER）；索引 `idx_tracks_artist(artist)`, `idx_tracks_album(album)`。
  - `audio_analysis(path TEXT PRIMARY KEY, data TEXT NOT NULL, mtime REAL, size INTEGER)`。
  - `meta(key TEXT PRIMARY KEY, value TEXT)`。
  - 首次若有 `library.json`（`{version,tracks:{id:track}}`）且 tracks 为空，则迁移所有 track 并写回 `library.db` 后把 `library.json` 重命名为 `library.json.bak`。
  - `getTracksInPath(dirPath)` 使用 LIKE 同时匹配 `/` 与 `\` 前缀（转义 `% _ ^`，ESCAPE '^'），与源一致。
  - prepare 缓存可省略；事务批量插删。
- `download.rs`：完整保留 reqwest 下载器（多线程 Range 下载、4MB chunk、重试 3 次、超时 10s、进度节流 200ms/100KB 触发、简单流式回退、取消 token、封面/元数据写入 lofty：下载完成后 `process_metadata` 写标签与封面）。`DownloadTask` 在 Rust 侧用 `CancellationToken` + 任务句柄映射（按 songId 或 taskId）；进度回调直接 emit `download-progress` 给发起窗口（payload 字段 camelCase `{id,percent,transferredBytes,totalBytes}`，percent 0..1）。
- `analysis.rs`：完整保留算法与常量（`ANALYSIS_VERSION=13`、采样/FFT/BPM/Camelot/transition/long mix 等，1300+ 行），提供 `analyze_audio_file(path, Option<max>)`, `analyze_audio_file_head`, `suggest_transition`, `suggest_long_mix`。可保留同步阻塞调用，通过 `spawn_blocking`/专用线程池执行避免阻塞 IPC 线程；同 key in-flight 去重需保持。
  - **版本不一致注意**：源 `ipc-file.ts` 的 `CURRENT_VERSION=11` 与 `analysis.rs` 的 `ANALYSIS_VERSION=13` 不一致，导致分析缓存永不命中。迁移时应统一为 `13`（推荐，修复缓存失效但结果数据版本仍为 13）并记录在案；若严格照搬可保留 11，但缓存行为异常。验收建议按统一 13 验证。
- `get_taskbar_created_message_id`：Windows `RegisterWindowMessageW("TaskbarCreated")` 保留（主窗口原 `hookWindowMessage` 用途仅 emit `explorer-restarted`，全仓库无监听者；可在 Rust 侧保留消息钩子/省略，不影响行为）。
- `metadata writer`：`write_music_metadata(file_path, SongMetadata, Option<cover_path>)` 保留原 lofty 写入逻辑（标题/艺术家/专辑/专辑艺术家/流派/年份/曲目号/碟号/歌词/注释/封面）。

### 7.8 缓存服务（Rust 实现，接口见 §7.5 E）
- 使用 `rusqlite`；按需懒初始化（进程内单例 `CacheService`），`CacheResourceType` 映射 `music/lyrics/local-data/list-data`。
- 文件缓存目录与 DB 表结构/清理策略/大小统计/atime 更新完整按 §7.5 E 实现。
- 注意 `cache-put` 的 data 可能是 JS `Buffer`/`Uint8Array` 经 shim 转 base64 标记，Rust 解码即可。

### 7.9 元数据（Sidecar 提供，Rust 转发）
- `get-music-metadata`、`get-music-lyric`、`get-music-cover`、`read-local-lyric` 在 Rust 收到后 POST Sidecar `/__internal/metadata|lyric|cover|local-lyric`（带 token），请求携带 `{path}` 等；返回 JSON 直接作为 invoke 结果（二进制字段用 `__splayer_bytes__` base64 表示，shim 还原为 Uint8Array；`SongInfoEditor` 依赖 `common.picture[0].data` / `.format`、`format.*`、`common.*`、`fileName/fileSize/md5/lyric`）。`set-music-metadata` 由 Rust native-tools 直接写。

### 7.10 单实例 / 自定义协议 `orpheus://`

- **单实例**：`tauri-plugin-single-instance`；回调收到二次启动 argv/cwd：
  - 调用 `handle_protocol_args(argv)`（扫描参数中 `orpheus://` 开头的字符串，找到则尝试发送 `protocol-url` 给主窗口并返回 true；找不到返回 false 仅日志）；
  - 显示主窗口（`show`；原为 `mainWindow.getWin()?.show()`）。
- **首次启动协议**：`win-loaded` 时若尚未处理过，扫描自身启动参数（跳过 argv[0]）中 `orpheus://`，发送 `protocol-url` 到主窗口；仅处理一次（`isProtocolProcessed`）。
- **macOS**：deep-link 插件 `on_open_url` 事件 → 取 `orpheus://` URL → 发 `protocol-url` 给主窗口（对应 Electron `app.on("open-url")`；若窗口未就绪需缓存直到 main ready？原逻辑 `trySendCustomProtocol` 直接发，主窗未加载时可能丢失；行为保持即可，但在启动参数/首启场景需保证主窗口渲染层监听注册后送达，建议按原时序：macOS open-url 事件在 app ready 前可能触发，需等待/缓存，这是 Tauri 与 Electron 差异，需在实现时保证不丢协议链接）。
- **注册/取消默认协议**：
  - 渲染层在启动时调用 `sendRegisterProtocol("orpheus", settingsStore.registryProtocol.orpheus)`（默认 false → 发 `unregister-protocol`；设置页“注册协议”开关可切换）。
  - Windows：操作 `HKCU\Software\Classes\orpheus`（`URL Protocol`、`shell\open\command` 指向当前可执行文件 `"%1"`）实现注册/取消（或 Tauri deep-link 插件相关 API；需与 Electron `setAsDefaultProtocolClient` 行为对齐：可验证系统注册表）。
  - macOS：CFBundleURLTypes 已在打包配置声明；运行时注册/取消可用 deep-link 插件/LaunchServices API（行为对齐）。
  - Linux：写/删 `~/.local/share/applications/splayer.desktop` 的 `MimeType=x-scheme-handler/orpheus;` 与 `xdg-mime default` 调用（对齐 Electron）。
  - 若运行时注册 API 不可用，则记录日志并保持静默失败（原实现也不检查返回值）。

### 7.11 更新（对应 `electron/main/update/index.ts`）

原始行为：
- Feed：GitHub `SPlayer-Dev/SPlayer`；`autoDownload=false`；dev 下 `forceDevUpdateConfig=true`（使用 `dev-app-update.yml` 同源配置）。
- 事件契约（见 §7.5 C）：`update-available`（对象含 `version`、`releaseNotes` 等 `UpdateInfoType` 字段）、`download-progress`、`update-downloaded`、`update-not-available`、`update-error`。`check-update(showTip)`：showTip 默认 false；无更新时仅 `showTip=true` 才发送 `update-not-available`（但 checkForUpdates resolve 返回空值时，如果 showTip 也发 `{version:"0.0.0",files:[],path:"",sha512:"",releaseDate:""}`）；异常发 `update-error`。`install-update` 对应 `quitAndInstall`（需走退出清理流程或先清理再安装）。
- Tauri 实现方案（推荐）：`tauri-plugin-updater` + 自建更新清单（在 Tauri 发布流水线生成 `latest.json`：包含 version、notes（取自 GitHub Release body）、pub_date、platforms.{target}.{signature,url}；可用独立发布仓库或替换 `tauri.conf.json` 的 `plugins.updater.endpoints` 为自有地址）。
  - 映射事件：`UpdateInfoType` 由插件 Update 对象组装：`version`、`releaseNotes`（notes）、`releaseDate`、`tag`、`releaseName`、`prerelease`、`path`、`sha512`、`files`（保留字段，若插件不提供可给空数组）。
  - 下载进度监听插件进度（0..100），发送 `download-progress`（与下载器通道同名，保留碰撞行为）。
  - dev 模式/无更新清单时：可模拟原行为（dev 下无渠道不更新；用户点击检查更新最终应收到 `update-not-available` 结束 loading）。
  - `install-update`：调用 `update.install()` 前停止 MPV/清理；或重启安装后重启应用。
  - 备选：自实现 GitHub Releases 检查 + 下载安装包并执行安装（Windows NSIS `/S` 静默安装、macOS 替换/打开 dmg、Linux AppImage 替换），可保持对外行为不变；但工作量大、跨平台易错。优先用官方 updater + 迁移后的发布清单。
  - 更新说明：原更新弹窗“前往下载”按钮跳到 `https://splayer.imsyy.top/download.html`（保留）；“立即更新/立即安装”走上述事件。
- `AboutSetting` 的更新日志通过 `api/other.ts` GitHub API `repos/SPlayer-Dev/SPlayer/releases` 获取，与更新器独立；保持。

### 7.12 网络代理

- `set-proxy`：保存 `store.proxy`；应用代理到 WebView：Windows WebView2 可在创建/更新时通过 `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=--proxy-server=<rules>`（注意环境变量作用域，或 `CoreWebView2EnvironmentOptions`）或 Tauri 提供的代理配置；Linux WebKitGTK 可用 HTTP 代理相关设置（WebKitNetworkProxySettings）或通过本地代理间接；macOS WKWebView 无逐进程代理 API（系统代理或本地代理）。
  - 为跨平台一致，所有 WebView 发往外部资源的请求已按 §5 走本地 Sidecar 代理（`/api/proxy`、`/api/remote-stream`、`/api/local-file`）；因此**在 Sidecar 的出站 HTTP 请求（axios/undici/Node fetch）中统一应用 `store.proxy`**（从 Bridge store-get 获取当前 proxy 字符串或由 Rust 传入；`HTTP_PROXY`/https-proxy agent 或 undici ProxyAgent）即可让外部 API/媒体加载走代理，行为对用户等价。同时尝试对 WebView 自身加载 `<img>`/iframe 等应用平台代理（能设则设）；至少确保 API/音频/封面代理出站遵守 store.proxy。
  - `remove-proxy` 清空 store 和出站代理。
  - `test-proxy` 用指定代理请求 `https://www.baidu.com`，状态 200 即 true（在原实现中还调用了 `session.setProxy` 副作用；Tauri 中仅测试，不改持久设置，或在测试时临时应用后保持？原实现测试会修改 session 代理直到下次保存；保持影响很小，可只测试并返回结果）。
- 注意：原 `request.ts` 还会把 `params.proxy`（`http://host:port`）传给网易云 API 的每个请求（由 `@neteasecloudmusicapienhanced/api` 处理），保留。

### 7.13 登录窗口 & 账号/Cookie 行为

- 渲染层登录逻辑（`Login*.vue`、`utils/auth.ts`、`utils/cookie.ts`）完全保留：扫码/手机号/UID/Cookie 登录、Cookie 存储于 `document.cookie` + localStorage `cookie-*`、`lastLoginTime`、登录态检查等。
- 网页登录窗口：见 §7.3；`MUSIC_U` Cookie 读取与 `send-cookies` 事件触发，前端 `LoginCookie.vue` 的 `window.electron.ipcRenderer.on("send-cookies", (_, value) => ...)` 会写入 Cookie 并完成登录。必须返回 `MUSIC_U=<value>;` 格式。

### 7.14 本地音乐与文件交互

- 前端 `Local/layout.vue` 同步监听 `music-sync-progress` / `music-sync-tracks-batch` / `music-sync-complete`；Rust 按 §7.5 D 发送到发起窗口；完成后前端更新 `dataStore` 与 `localStore`（localforage）。
- `useSongMenu.ts`：`delete-file`、`open-folder`、本地歌曲信息编辑弹窗（`SongInfoEditor.vue` 调 `get-music-metadata`/`choose-image`/`set-music-metadata`）；`BatchList.vue` 批量删除文件。
- 本地歌曲播放 URL 处理（§5.3 #7）（`toPlayableUrl`）；`SongManager` 里本地歌曲检查 `file-exists`；歌曲封面 `processMusicList` 中的 `cover` 字段：Rust 侧默认生成**可由 WebView 加载的 URL**：`http://localhost:25884/api/local-file?path=<encodeURIComponent(coverFilePath)>`（替代原 `file://...`）；其它字段保持原样（`name=title`、`quality=bitrate??0`、`id`、`path`、`artist`、`album`、`duration`、`mtime`、`size`、`bitrate`、`track_number`/`trackNumber` 依源数据结构）。
- 下载目录默认 `downloadPath` 为空时前端 `DownloadModal`/设置里可能通过 `get-default-dir` 填默认；保持 `get-default-dir` 返回值与 Electron 相同目录语义。
- 下载歌词生成（`DownloadManager.postProcess` 调 `save-file` 写 `.yrc`/`.ass`）由 Rust `save-file` 处理编码；前端 `LyricProcessor` 已生成内容/编码，Rust 支持 utf-8/gbk/utf-16/iso-8859-1，写文件前确保目录存在。

### 7.15 日志系统

- 前端 `src/utils/log.ts`（`printVersion`/版本打印）不变；`window.logger` 走 `renderer-log`。
- Rust 日志：
  - 目录 `logs/`（dev `logs/dev/`）；文件名 `YYYY-MM-DD.log`（UTC 日期截断，同源 `new Date().toISOString().slice(0,10)`，使用本地或 UTC 与源一致——源用 `toISOString()` 即 UTC 日期；保持一致）。
  - 级别 info 及以上落盘（与原 electron-log file level info 一致）；控制台保留彩色/信息输出。
  - 作用域：`default`、`ipc`、`tray`、`thumbar`、`store`、`update`、`system`、`config`、`windows`、`process`、`preload`、`renderer`、`shortcut`、`server`、`cache`、`socket`。日志行无强制格式要求（electron-log 默认格式），但需包含时间/作用域/消息。
  - 单个日志文件达到 2MB 后的处理：electron-log 默认轮转（rename 到 `.old` 或截断）；实现类似保护即可（不能无限增长）。
  - 启动清理 30 天前日志。
  - `logs/external-media-integration/`：由 EMI 保持原日志实现（tracing appender），目录传入。
  - sidecar 日志：管道到 Rust 写入 `[server]` 作用域/同一天日志文件。

### 7.16 数据格式与兼容细节

- `LocalMusicDB` 与 `CacheDB` 的 SQLite 文件名/表结构必须与 Electron 版完全相同（见 §7.7/7.5 E），这样用户从 Electron 版本复制 `%APPDATA%/SPlayer` 即可直接继续使用（DB、缓存、config.json）。
- 渲染层 localStorage/localforage 属 WebView 存储：生产 origin 保持 `http://localhost:25884`；由于 WebView 引擎不同，浏览器 profile 与 Electron 不完全通用，但同一应用内持久化行为一致；不要求迁移 Electron Chromium profile。
- 数字/布尔/undefined 序列化：返回 JSON 中字段缺失时前端 `??`/undefined 行为注意：Tauri serde 不输出 None 字段（或输出 null），尽量用 `Option`+`skip_serializing_if` 保持与 Electron structured clone 类似（例如 `get-bounds` 无窗口返回 `{}`，`get-music-lyric` 的 `external` 未定义可省略，前端按 optional 处理）。
- 所有路径比较/归一化（尤其 Windows 大小写与分隔符）按源实现；`normalizeAnalysisKey` Win 小写、`check-if-same-path/subfolder` resolve 后比较。

---

## 8. 原生模块改造规格

### 8.1 `native-tools`（→ `src-tauri/crates/native-tools`）
- 删除 napi 宏、`#[napi]`、`ThreadsafeFunction`、`build.rs` napi-build；保留模块 `scanner.rs`（387 行）、`download.rs`（610 行）、`analysis.rs`（1312 行）的全部算法/常量/错误路径；回调改成 Rust 闭包或 channel（scanner 流式事件、下载进度）。
- `Cargo.toml` 依赖保持：tokio、futures-util、bytes、dashmap、tokio-util、once_cell、anyhow、serde/json、num-complex、rustfft、jwalk、lofty 0.22、rayon、md5、rusqlite bundled、image 0.25、crossbeam-channel、reqwest(rustls)、symphonia、windows（Win32_UI_WindowsAndMessaging、Win32_Foundation）。注意 `lofty` 与 `image` 版本与源一致，确保封面处理/元数据写入行为一致。
- Rust API（示例）：
  - `scan_music_library(db_path, dirs, cover_dir, on_event)`；也可直接融入 `LocalMusicService` 因 Rust 侧已有 DB。
  - `DownloadTask { cancel(), download(url, path, metadata, threads, referer, on_progress, http2) }`
  - `write_music_metadata(file_path, metadata, cover_path)`
  - `analyze_audio_file`, `analyze_audio_file_head`, `suggest_transition`, `suggest_long_mix`
  - `get_taskbar_created_message_id`

### 8.2 `native-taskbar-lyric`（→ `native-taskbar-lyric`，仅 Windows）
- 保留 `service.rs`（命令队列后台线程、COM MTA guard、去抖/合并 Update、Reinit 恢复）、`registry_watcher.rs`、`uia_watcher.rs`、`tray_watcher.rs`、`taskbar_created_watcher.rs`、`strategy/{win10,win11,mod}.rs`、`utils.rs`、`uia.rs`。去掉 napi 包装，导出 Rust 结构体 `TaskbarService`（`new(callback)`, `embed_window_by_ptr(usize)`, `update(i32)`, `reinit()`, `stop()`）与 watcher 类（`new(callback)`, `stop()`）。回调通过 Tauri `AppHandle` emit 到任务栏窗口（`taskbarLyric:layout`）与触发 `applyLayout`（布局计算在 Rust 窗口模块中实现，按 §7.3）。
- Windows 嵌入窗口：Tauri `WebviewWindow::hwnd()` 获取 HWND（注意 Tauri 窗口与 Electron BrowserWindow 都是顶层 HWND + WebView 子窗口；原生策略用 `SetParent`、样式、SetWindowPos 等，按源实现校验并在 Windows 上实测居左/居右、Win10/Win11 24H2 等；可能出现 Tauri 窗口透明/WebView2 组合差异，必要时调整窗口样式/WS_EX_LAYERED/`decorations(false)`）。

### 8.3 `native-external-media-integration`（→ `native-emi`）
- 保留 `model.rs` 数据结构（字段、serde 名称、枚举值大小写必须一致，因为 renderer/前端类型与事件匹配严格：`'Playing'|'Paused'`、`'Name'|'State'|'Details'`、`'None'|'Track'|'List'`、事件 `'Play'|'Pause'|'Stop'|'NextSong'|'PreviousSong'|'ToggleShuffle'|'ToggleRepeat'|'SetRate'|'SetVolume'|'Seek'`）、`sys_media/{mod,windows,linux,macos}.rs`、`discord.rs`（APP_ID `1454403710162698293`、图标 key `logo-icon`、封面 URL 缩放/歌曲链接处理、暂停时间戳 hack、5s 重连等）、`logger.rs`。
- 去掉 napi；`initialize(log_dir)`、事件回调改用 `Box<dyn Fn(SystemMediaEvent)>` 或 mpsc + Tauri AppHandle；其余 API 一一对应 Rust 函数（`update_metadata`, `update_play_state`, `update_playback_rate`, `update_volume`, `update_timeline`, `update_play_mode`, `enable_discord_rpc`, `disable_discord_rpc`, `update_discord_config`, `shutdown`, `enable_system_media`）。
- Rust 主进程启动时调用 initialize + register_event_handler（emit `media-event` 到主窗口）+ enable_system_media；退出时 shutdown。`smtcOpen` 等由渲染层控制：`MediaSessionManager.init()` 若 `smtcOpen` 为 false 直接 return（不发送媒体更新但 Rust 侧已初始化）；保持原逻辑（原 `initMediaIpc` 无论如何都初始化 EMI 并 enableSystemMedia，但前端不发送更新；行为一致）。
- 注意 Linux/macOS/Windows 平台依赖版本与编译（edition 2024 与 `objc2` 等）；`cfg` 条件编译保持，非三平台 NoOp。

### 8.4 `ferrous-opencc-wasm`
- 不改造源码，仅将 `native/ferrous-opencc-wasm/pkg/` 作为前端 WASM 依赖（复制到 `vendor/opencc` 并配置 Vite alias `@opencc`），`src/utils/opencc.ts` 原样使用。确认 WebView 下 `WebAssembly` 正常加载（若需 `crossOriginIsolated` 则已具备）。

### 8.5 FFmpeg WASM 引擎 / WebAudio / MPV
- `FFmpegAudioPlayer` 与 `ffmpeg.worker.ts`、`ffmpeg.js`、`public/wasm/ffmpeg.wasm`、`SharedRingBuffer` 原样保留；前提是页面 `crossOriginIsolated === true` 且 `SharedArrayBuffer` 可用；`AudioManager` 里 `checkIsolationSupport()` 不通过会回退 WebAudio（原行为）。必须保证 sidecar 静态响应与 Vite dev 的 COOP/COEP 头正确；并验证 worker 通过 `new Worker(new URL(...), {type})` 加载正常、`/wasm/ffmpeg.wasm` 路径可访问。
- `AudioElementPlayer`/`BaseAudioPlayer` 原样；`MpvPlayer` 原样（依赖 `window.electron` shim 的 mpv 事件通道）。
- 默认引擎选择逻辑不变：`settingStore.playbackEngine`（`web-audio`/`mpv`）与 `audioEngine`（`element`/`ffmpeg`）组合；`AudioManager` 仅在 `isElectron && playbackEngine==="mpv"` 用 MPV；Tauri 下 isElectron true，因此保持。
- 设备选择：WebAudio 使用 `navigator.mediaDevices.enumerateDevices` 与 `setSinkId`（平台 WebView 支持差异与原平台一致，不改代码）。

---

## 9. Tauri 配置、权限与打包

### 9.1 `tauri.conf.json` 要点
```jsonc
{
  "$schema": "https://schema.tauri.app/config/2",
  "productName": "SPlayer",
  "version": "3.1.1",
  "identifier": "com.imsyy.splayer",
  "build": {
    "beforeDevCommand": "pnpm dev:web",
    "devUrl": "http://localhost:14558",
    "beforeBuildCommand": "pnpm build:web && pnpm build:sidecar",
    "frontendDist": "../dist"
  },
  "app": {
    "windows": [],
    "security": {
      "csp": null,
      "capabilities": ["default"] // 视 Tauri 版本语法
    }
  },
  "bundle": {
    "active": true,
    "targets": ["nsis", "dmg", "app", "deb", "rpm", "appimage", "tar.gz" // 按 Tauri 支持与实际平台取舍],
    "icon": ["icons/32x32.png", "icons/128x128.png", "icons/128x128@2x.png", "icons/icon.icns", "icons/icon.ico"],
    "externalBin": ["binaries/splayer-server"],
    "resources": { "../dist": "web", "resources/tray": "tray", "resources/thumbar": "thumbar" },
    "windows": { "webviewInstallMode": { "type": "downloadBootstrapper" } },
    "category": "Music",
    "shortDescription": "A minimalist music player",
    "publisher": "imsyy",
    "copyright": "Copyright © imsyy 2023",
    "linux": { "deb": { "depends": [] } }
  },
  "plugins": {
    "deep-link": { "desktop": { "schemes": ["orpheus"] } },
    "updater": { "endpoints": ["<自建更新清单 URL>"], "pubkey": "<更新签名公钥>" }
  }
}
```
- 图标：从 `public/icons` 生成 Tauri 需要的 `icons/*`（1024/512/128/32、icon.ico、icon.icns），保留源图标视觉。
- URL 方案/协议：`orpheus://`（Windows 安装注册表、macOS CFBundleURLTypes、Linux .desktop MimeType）由 `tauri-plugin-deep-link` + 打包配置完成；运行时 `register-protocol`/`unregister-protocol` 按 §7.10 实现。
- Windows：`executableName` 等价 `productName=SPlayer`；NSIS 安装器配置对齐原 `electron-builder.config.ts`：允许改安装目录、桌面快捷方式、uninstaller 显示名；`bundle.targets` 增加便携版方案（Tauri 无内置 portable target：可在 CI 额外打包 `SPlayer-<version>-<arch>-portable.zip`，解压即用；便携模式通过 `PORTABLE_EXECUTABLE_DIR` 环境变量或可执行文件同目录 `portable.flag`/`UserData` 检测实现，建议沿用环境变量语义并在便携启动脚本/README 说明；或检测 exe 同目录存在 `portable` 标记文件，需与用户预期一致）。
- macOS：`category: music`、`darkModeSupport`、`entitlements`/CSP、`NS*UsageDescription` 对齐源 `extendInfo`（Camera/Microphone/Documents/Downloads），未签名/不公证（原 `identity: null`、`hardenedRuntime:false`、`notarize:false`）保持；产物 dmg + zip。
- Linux：类别 `Audio;Music;AudioVideo;`、desktop 文件 `MimeType=x-scheme-handler/orpheus;`、`StartupWMClass=SPlayer` 或与可执行名一致（原 commit 修复桌面项与 WMClass 不匹配，保持）；目标 AppImage/deb/rpm/tar.gz（pacman 视 Tauri 支持，如 tauri-bundler 支持可保留；否则记录平台差异）。
- AUMID：Windows 设置 AppUserModelID `com.imsyy.splayer`（Tauri identifier 自动/显式设置），托盘/缩略图/单实例行为一致。

### 9.2 Capabilities（`src-tauri/capabilities/default.json`）
- 窗口列表：`["main","load","lyric","taskbar-lyric","login"]`（或按标签分别配置）。
- 必须包含远程 origin 的 IPC 权限（Tauri 2 语法）：
  ```json
  {
    "identifier": "default",
    "windows": ["main", "load", "lyric", "taskbar-lyric", "login"],
    "remote": { "urls": ["http://localhost:14558/*", "http://localhost:25884/*"] },
    "permissions": [
      "core:default",
      "core:window:default",
      "core:webview:default",
      "core:event:default",
      "dialog:default",
      "opener:default",
      "global-shortcut:default",
      "deep-link:default",
      "updater:default",
      "shell:allow-execute" // 若用 shell sidecar；否则可去掉
    ]
  }
  ```
  （按 Tauri 2 实际插件权限名调整；**必须验证远程页面 `http://localhost:25884` 能正常 invoke/listen**，否则整个 shim 失效。）
- CSP：由于页面来自本地 HTTP server，Tauri CSP 设为 null（与原 Electron 一致）；不要给页面注入会阻止 inline 或 `blob:`/`wasm` 的限制。仍需保证 `WebAssembly`、`blob:`、Worker、`unsafe-eval`（`useCustomCode` 的 `new Function(customJs)` 需要）可用——Electron 页面无 CSP；Tauri 若强加 CSP 会破坏自定义代码/ffmpeg worker，需配置宽松策略或 null 并在远程响应中不加 CSP。

### 9.3 构建流水线 / CI
- 替换原 GitHub Actions（`release.yml`/`dev.yml`）为 Tauri 构建矩阵（Windows x64/arm64、macOS x64/arm64、Linux x64/arm64）：安装 Node 22 + pnpm + Rust + 平台系统依赖（Linux webkit2gtk-4.1、libappindicator3、librsvg、patchelf、mpv 不需要打包），执行 `pnpm install`、`pnpm build:sidecar`（会生成对应 target triple 的二进制）、`pnpm tauri build --target <triple>`；产出对齐原命名规则：
  - Windows：`SPlayer-${version}-x64-setup.exe`（或保持原 `SPlayer-${version}-${arch}.exe` 风格可配置 NSIS artifactName）、portable zip。
  - macOS：dmg/zip 命名 `SPlayer-${version}-${arch}.dmg`/`.zip`。
  - Linux：`splayer-${version}-${arch}.AppImage/.deb/.rpm/.tar.gz`。
- 更新清单 `latest.json`（若用 Tauri updater）随 release 上传；签名密钥通过 CI secrets 注入（原项目无更新签名；需生成一次并安全保存公钥到 tauri.conf）。
- 移除/保留 `Dockerfile`/`vercel.json`/`nginx.conf`/docs：Tauri 桌面 App 不需要；如保留 Web 版可单独脚本构建 `dist`（`VITE_API_URL` 不再存在，Web 版请求同源 `/api/netease` 需要部署对应后端；可为 Web 模式加环境变量回退但**桌面默认写死**；建议直接移除以避免误解）。

---

## 10. 数据/资源路径对照表（实现时逐项核对）

| 资源 | Electron 源 | Tauri 目标 |
| --- | --- | --- |
| 主配置文件 | `app.getPath("userData")/config.json` | `<userDataDir>/config.json`（§7.1） |
| 日志 | `app.getPath("logs")/{date}.log`；dev `logs/dev/{date}.log` | `<userDataDir>/logs/{date}.log`；dev `logs/dev/...`（见下注） |
| 缓存目录默认 | `<userData>/DataCache` | `<userDataDir>/DataCache` |
| 缓存 DB | `<cachePath>/cache.db`（kv_cache） | 同路径同 schema |
| 本地库 | `<cachePath>/local-data/library.db` + covers | 同路径同 schema |
| 托盘图标 | `public/icons/tray/*`（运行时 `__dirname/../../public/icons/tray`） | 打入资源 `resources/tray/*`（加载路径由 Rust 资源解析） |
| 缩略图图标 | `public/icons/thumbar/*` | `resources/thumbar/*` |
| 应用图标 | `public/icons/favicon.png` 等 | `src-tauri/icons/*` 与打包配置 |
| 前端静态 | `out/renderer/**` | `dist/**` 复制到 Tauri 资源 `web/`，由 sidecar 托管 |
| OpenCC wasm | `native/ferrous-opencc-wasm/pkg` | `vendor/opencc`（Vite alias `@opencc`） |
| ffmpeg wasm | `public/wasm/ffmpeg.wasm` | `public/wasm/ffmpeg.wasm`（dist 同位） |
| 加载页 | `web/loading/index.html` | `dist/web/loading/index.html`（经 sidecar 同源托管） |
| 任务栏歌词页 | `windows/taskbar-lyric/index.html` | `dist/windows/taskbar-lyric/index.html` |
| Sidecar 二进制 | 无（Electron 内置 Fastify） | `src-tauri/binaries/splayer-server-<triple>[.exe]` |

> 注：Electron `app.getPath("logs")` 在各平台与 userData 关系：Windows `%APPDATA%/SPlayer/logs`、macOS `~/Library/Logs/SPlayer`、Linux `~/.config/SPlayer/logs`（Electron 默认 logs 路径：Linux `~/.config/{appName}/logs`，macOS `~/Library/Logs/{appName}`）。为保持完全一致，`logs` 目录按平台单独解析：Windows `<userData>/logs`、Linux `<userData>/logs`、macOS `~/Library/Logs/SPlayer`（dev 子目录规则不变）。

---

## 11. 分阶段实施顺序（建议 Agent 按此推进）

1. **Phase 0 — 骨架**
   - 复制前端/资源/文档，替换 Vite/Tauri 配置，搭 `server/` 骨架与 `src-tauri` 模块骨架，跑通 `pnpm dev:web`。
2. **Phase 1 — Sidecar 跑通**
   - 完成 `server/`（静态托管、`/api/netease`、QQ、Unblock、Control、TTML、headers），`scripts/build-sidecar.ts` 生成可执行，Rust 启动/健康检查/退出清理/Bridge 通道。
   - 验证 `curl http://localhost:25884/api`、`/api/netease/search?keywords=...`、`/api/qqmusic/search`、`/api/unblock/netease`（基础连通；网易云 API 可能需要代理/网络）。
3. **Phase 2 — 窗口与前端兼容桥**
   - shim + HTML 入口；主窗口/加载窗口/窗口状态；实现基础 IPC（store、window、renderer-log、open-folder、dialogs、choose-path/choose-image）；完成前端补丁 #1/#4/#5/#7/#8/#9/#10。
   - 验收：应用能启动进入主界面、登录（扫码/手机号 API 登录可用）、搜索/歌单/播放/歌词/设置等主流程跑通。
4. **Phase 3 — 本地/缓存/解锁/下载/回放引擎**
   - native-tools 改造、LocalMusicDB/LocalMusicService、Cache/MusicCache、Download、本地 HTTP 文件/代理、metadata sidecar 通道、分析命令、MPV 服务、FFmpeg/WebAudio 隔离头验证、Automix。
   - 验收：本地音乐扫描/播放/编辑、云盘/下载、缓存清理、音质切换、下一首预取、自动混音。
5. **Phase 4 — 桌面集成**
   - 桌面歌词窗口（含锁定穿透/拖拽/选项）、托盘（菜单/图标/状态）、Windows thumbar、任务栏歌词 + native 改造、macOS 状态栏歌词、全局快捷键、协议注册/深链/单实例、媒体控件 EMI + Discord、更新流程、WebSocket API、代理。
6. **Phase 5 — 打包与全平台验收**
   - Windows/macOS/Linux 打包、便携模式、CI、更新清单；逐项跑验收清单（§12）；修复平台差异。

---

## 12. 验收测试清单

### 12.1 主流程（全平台）
- [ ] 冷启动显示加载页 → 主窗口显示 → 加载页销毁；最大化/窗口尺寸/缩放持久化并恢复；无边框模式开关重启后生效；窗口拖拽/最小化/最大化/还原/关闭隐藏正常。
- [ ] 首次启动/设置重置后各默认值正确；设置导出/导入（含旧版旧格式）与重启恢复；重置设置/清除全部数据行为一致。
- [ ] 网易云 API 全程可用且**无 `.env`**：`pnpm tauri build` 后直接运行，搜索、首页推荐、歌单、歌手、专辑、电台、评论、MV、云盘、登录（扫码/手机号/UID/Cookie 网页登录）均正常。
- [ ] 播放引擎：WebAudio（element）、FFmpeg（需 `crossOriginIsolated` 为 true，FLAC/ALAC 等格式可播、seek 正常）、MPV（检测/播放/暂停/seek/音量/速率/输出设备选择/设备持久化、`mpv` 未安装提示）。
- [ ] 播放控制：播放/暂停/上下曲/随机/循环/音量/倍速/AB 循环/歌词偏移/均衡器/淡入淡出/ReplayGain；音质切换、音源解锁（netease/kuwo/bodian）、试听、缓存命中。
- [ ] 歌词：逐字/翻译/罗马音/纯音乐占位/本地歌词/QQ 音乐歌词/TTML 在线与 AMLL DB/TTML 本地覆盖/排除歌词与评论关键词/简繁转换。
- [ ] 桌面歌词：开关、拖拽移动、缩放、字体大小联动高度、锁定/解锁穿透、选项同步（设置页/托盘/歌词页）、透明背景、多屏边界限制与虚拟屏幕边界、固定尺寸逻辑正确。
- [ ] 任务栏歌词（Windows）：Win10/Win11 居左/居中/居右、auto/left/right、宽度/最大宽度/双行/翻译/封面/逐字/配色/字体、悬停控制按钮、Explorer 重启恢复、关闭后重启不恢复；非 Windows 点击不崩溃。
- [ ] 托盘：菜单项顺序/文案/勾选/单选/图标明暗切换、播放/暂停/上下一曲/喜欢/随机/循环/桌面歌词/锁定/任务栏歌词/设置/退出全部生效；点击托盘显示主窗口；macOS 状态栏歌词开关与逐行显示逻辑。
- [ ] 缩略图工具栏（Windows）：prev/play-pause/next 图标与主题、点击生效。
- [ ] 全局快捷键：默认快捷键注册、自定义修改、冲突提示（失败列表）、开关 globalOpen、注销；应用内键盘快捷键。
- [ ] 本地音乐：目录添加（多选/子目录/重复/父子校验）、删除、重新扫描进度与分块、封面缓存、元数据编辑（封面/标签/歌词/MD5/匹配流程）、批量删除；本地文件播放（WebAudio/FFmpeg/MPV）与歌词读取。
- [ ] 下载：单曲/批量/歌单下载、线程数与 HTTP2 设置、跳过已存在、进度事件、取消、失败重试、元数据/封面/歌词嵌入、.lrc/.yrc/.ass 生成与编码、下载目录/命名格式/文件夹策略、下游“已下载”列表扫描。
- [ ] 缓存：缓存开关、音乐/本地数据/DB 缓存读写、LRU 上限清理、清空某类/全部、大小显示、音乐缓存校验 MD5/音质优先级。
- [ ] 流媒体：Subsonic/Navidrome/Jellyfin/Emby 添加服务器、连接测试、首页/歌手/专辑/歌单、播放与封面（经代理）。
- [ ] 外部媒体集成：Windows SMTC / macOS 控制中心与锁屏 / Linux MPRIS 元数据、播放状态、时间轴、进度、播放模式、系统按键控制；Discord RPC 启用/关闭/暂停显示/显示模式/歌曲链接。
- [ ] 更新：检查更新（手动/启动）、有更新弹窗版本与日志 Markdown、前往下载外链、下载进度、下载完成立即安装/重启、无更新提示与 loading 结束、错误提示。
- [ ] 协议与单实例：`orpheus://...` 唤起/已启动唤醒并打开歌曲/歌单等（`handleProtocolUrl` 原逻辑）、单实例不重复、注册/取消协议开关。
- [ ] WebSocket API：`/docs/socket.md` 列出的欢迎、PING/PONG、control、get-song-info、错误消息、四类广播（status/lyric/song/progress-change）、端口设置/测试/自动启动/开关；HTTP API `/api/control/*` 全部端点及错误文案、`/api`、`/status`、`/song-info`、网易云/QQ/解锁动态路由。
- [ ] 网络代理：关闭/HTTP/HTTPS 代理配置保存、测试成功/失败、重启生效、网易云 API 与媒体/封面请求走代理；`useRealIP`/realIP 参数行为（`request.ts`）。
- [ ] 设置项全量回归（重点）：主题/跟随封面/字体管理与自定义字体枚举/自定义 CSS/JS/首页栏目/侧边栏隐藏/歌单页元素/全屏播放器元素/右键菜单/歌词设置/播放设置/本地设置/网络设置/关于页/用户协议弹窗（首次启动必须弹出，同意后写入 userAgreementVersion）。
- [ ] 其他：Last.fm 配置/授权/Now Playing/Scrobble；自定义协议；最小化到托盘/关闭行为提示；自动关闭定时器（含等待歌曲结束）；全屏播放器 prevent-sleep；`open-log-file` 打开日志目录。

### 12.2 自动化/静态检查
- `pnpm lint`（0 warning）、`pnpm typecheck`（vue-tsc + Rust `cargo check/clippy` 视时间）、`pnpm build:web`、`pnpm build:sidecar`、`pnpm tauri build` 全通过且无需任何 `.env`。
- 检查构建产物：无 `electron` 依赖、无 `.env` 引用、`request.ts` 无 `VITE_API_URL`。
- 检查 `config.json`、SQLite schema、缓存文件名/目录、日志路径与 §7.4/§7.5 一致。

---

## 13. 已知风险、原项目 Quirk 与实现注意事项

1. **`VITE_API_URL` 历史包袱**：源 `request.ts` 缺失 `.env` 时会请求 `"undefined/..."`；Tauri 必须改为硬编码 `/api/netease` 且不引入任何环境变量依赖。
2. **CORS/WebView 安全模型变化（最大风险）**：Electron 主窗口 `webSecurity:false`，原项目大量直接访问跨域资源（封面 canvas 取色、音频 CDN、流媒体 API、Last.fm、GitHub）。Tauri WebView 正常执行 CORS/CORP/COEP。必须完整实现 §5.3 的本地代理（`/api/proxy`、`/api/remote-stream`、`/api/local-file`）并逐项实测：封面加载与主题取色、FFmpeg fetch/HEAD/Range/seek、WebAudio `crossOrigin=anonymous`、流媒体 API 与播放、Last.fm、桌面歌词等。若 COEP `require-corp` 阻止外部 `<img>`，优先让图片也走同源代理/或确保跨域资源 CORP 兼容，**不能牺牲 `crossOriginIsolated`（FFmpeg 需要）**。
3. **必须保留 COOP/COEP 头**：仅对 `win=desktop-lyric` 跳过；开发期由 Vite 插件加头，生产由 Sidecar 加头。否则 `checkIsolationSupport()` 返回 false，FFmpeg 引擎被回退。
4. **Tauri 远程 origin IPC 权限**：加载 `http://localhost:25884` / `14558` 时必须配置 capabilities `remote.urls` 并实测 `window.__TAURI_INTERNALS__` 可用，否则所有兼容桥会失效。
5. **`sendSync`**：仅有 `Nav.vue` 两处 `sendSync("win-state")`，必须改为 `invoke("win-state")`；shim 不要实现同步 XHR 之类危险方案。
6. **事件同名冲突**：`download-progress` 同时用于更新器与下载器（payload 不同）；保持同名与各自字段，不要合并或重命名。
7. **API 状态字段**：`/api/control/status` 的 `environment.electronVersion/chromeVersion` 在 Tauri 无真实值，保留字段并约定为空字符串（或由 Rust 传 Tauri 版本），不要删字段。
8. **分析缓存版本缺陷**：源 `ipc-file.ts` 的 `CURRENT_VERSION=11` 与 `native/tools/src/analysis.rs` 的 `ANALYSIS_VERSION=13` 不一致，导致分析缓存实际永不命中。迁移时**统一为 13**（结果对象 `version:13`）并做冒烟测试；在提交说明记录该修复。若上级要求逐字节照搬则保留 11，但会重复分析。
9. **Store import 合并 quirk**：`ipc-store.ts` 导入时 `const { ...rest } = settings.electron; store.store = {...store.store, ...rest}` 实际未过滤 window，且 renderer 端仅恢复 `setting-store`/`shortcut-store` 后 reload；照原行为实现。
10. **`get-music-metadata` 的 `fileSize` 单位是 MB 数值**（`bytes/1024/1024`），不是字节；`format.duration` 是秒，`format.bitrate` 是 bps；`SongInfoEditor` 据此换算 kHz/kbps。Sidecar 复用 `music-metadata` 原实现可直接保证一致。
11. **`wt`/`for` 等 `Buffer` 经 IPC 传输**：Tauri JSON 序列化不支持 Node Buffer；统一用 `__splayer_bytes__` base64 标记 + shim 转换；`get-music-metadata.common.picture[].data`、`get-music-cover.data`、`cache-get.data`、`cache-put` 参数必须覆盖。
12. **任务栏歌词嵌入的 Chromium/WebView2 差异**：原注释明确写了 Chromium layered window 初始尺寸必须 3000×200、只缩小；Tauri WebView2 窗口透明/合成机制不同，需在 Windows 10/11 实机验证；若透明区域点击穿透/渲染异常，调整窗口创建参数/原生样式，但初始尺寸/布局算法/事件协议保持。
13. **桌面歌词锁定穿透 forward 语义**：Electron `setIgnoreMouseEvents(true,{forward:true})` 在 Tauri 无直接等价 API；需按平台做等效实现或明确降级并测试锁定/解锁按钮可用性；主窗口 move/resize 期间临时关闭 forward 的 300ms 防抖逻辑保持。
14. **无边框拖动**：`-webkit-app-region` 在 WebView 中不能依赖；用 Tauri drag region 替代并回归 `.nav` 与 `PlayerMenu .drag-dom` 的拖动/点击边界。
15. **窗口 title / 外链 / 右键**：`document.title` 同步、外链走系统浏览器、默认右键菜单需与 Electron 行为一致（避免 WebView 默认右键菜单/刷新等暴露）。
16. **登录窗口 Cookie 读取**：必须能读取 `MUSIC_U`（可能 HttpOnly）；三平台分别用 WebView Cookie API；清理登录分区的时机与原逻辑一致（每次打开前清 cookies/localstorage）。
17. **MPV**：不随应用打包；沿用系统 `mpv`，错误提示与 `mpv-check-installed` 语义一致；MPV 命名管道路径/参数/事件/超时/规范化逐项一致（注意 Windows 命名管道与 Unix socket 差异）。
18. **Sidecar 打包**：`@neteasecloudmusicapienhanced/api` 内部文件（`generateConfig.js`、`server.js`）与动态接口在 esbuild 打包/SEA 下有兼容风险，务必以运行验证为准；准备“Node 可执行文件 + resources/server node_modules”备选方案。
19. **托盘图标路径**：原代码依赖 `__dirname/../../public/...`；Tauri 资源路径不同，必须用 `app.path().resource_dir()` 或 `include_bytes!` 加载，并确保打包后存在。
20. **权限/沙箱**：Tauri 权限按插件配置；不要遗漏 `dialog`、`opener`、`global-shortcut`、`deep-link`、`single-instance`、`updater` 所需权限与远程 origin 权限。
21. **性能/线程**：本地扫描、音频分析、下载、哈希计算、MPV I/O 等阻塞操作必须在后台线程/任务中执行，不得阻塞 Tauri 主线程/事件循环；IPC invoke 处理使用 async/`spawn_blocking`。
22. **JSON 序列化差异**：Rust/Tauri 下 `undefined` 字段可能被省略或为 null；前端解构默认值/可选字段需保持兼容（特别注意 `desktop-lyric:get-bounds` 空对象、歌词更新 payload、`play-song-change(null)`、`get-music-lyric` 的 `external/embedded`）。
23. **原项目 Web 端模式**：不要破坏 `isElectron=false` 分支（浏览器直接打开时 shim 不注入）；但桌面 Tauri 下所有 `isElectron` 分支必须为真，保持原行为。
24. **版权/协议**：删除/修改 UI 中的 `AboutSetting` 作者信息、协议链接或 LICENSE 属违规；原样保留。

---

## 14. 主要源文件索引（实现时逐一对照）

- 主进程入口/生命周期：`electron/main/index.ts`、`utils/single-lock.ts`、`utils/protocol.ts`、`utils/lifecycle.ts`
- 窗口：`electron/main/windows/{index,main-window,load-window,login-window,lyric-window,taskbar-lyric-window}.ts`
- 全部 IPC：`electron/main/ipc/*.ts`（18 个）
- Preload：`electron/preload/index.ts`、`index.d.ts`；渲染层全局类型 `src/types/global.d.ts`
- Store/日志：`electron/main/store/index.ts`、`logger/index.ts`
- 服务：`electron/main/services/{MpvService,SocketService,CacheService,MusicCacheService,DownloadService,LocalMusicService,MusicMetadataService}.ts`
- DB：`electron/main/database/{CacheDB,LocalMusicDB}.ts`
- 托盘/缩略图/快捷键/更新：`electron/main/{tray,thumbar,shortcut,update}/*`
- 原生 Rust：`native/tools/src/*.rs`、`native/taskbar-lyric/src/*.rs`、`native/external-media-integration/src/*.rs`、`native/*/Cargo.toml`
- Sidecar：`electron/server/**`（`index.ts`、`netease/*`、`qqmusic/*`、`unblock/*`、`control/*`）
- 渲染层 IPC 使用：`src/utils/{initIpc,protocol,request,helper,color,env,log}.ts`、`src/composables/useInit.ts`、`src/core/player/{PlayerIpc,PlayerController,LyricManager,MediaSessionManager,AudioManager,SongManager}.ts`、`src/core/resource/{CacheManager,DownloadManager,BlobURLManager}.ts`、`src/core/automix/AutomixManager.ts`、`src/core/audio-player/{AudioElementPlayer,MpvPlayer,ffmpeg-engine/*}.ts`、`src/components/**`、`src/views/DesktopLyric/index.vue`、`windows/**`、`src/stores/**`
- 文档/配置：`.env.example`、`electron.vite.config.ts`、`electron-builder.config.ts`、`tsconfig*.json`、`package.json`、`pnpm-workspace.yaml`、`docs/api.md`、`docs/socket.md`、`docs/native.md`、`docs/troubleshooting/*`

> 实现过程中若发现本文与源项目行为存在不一致或遗漏，以“源项目实际行为”为准并同步更新本文档与测试记录。
