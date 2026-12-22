/**
 * 媒体资源自定义协议工具
 *
 * WebView 内的 `<audio>` / `<img>` / `<video>` 等原生标签无法直接走 Tauri IPC，
 * 因此统一通过注册在宿主端的 `splayer-media` 自定义协议读取本地文件、远程流与图片代理，
 * 不再依赖任何本地 HTTP 端口。
 */

export const MEDIA_SCHEME = "splayer-media";

const isWindows =
  typeof navigator !== "undefined" && navigator.userAgent.toLowerCase().includes("windows");

/** 自定义协议在不同平台上的访问前缀 */
export const MEDIA_BASE = isWindows
  ? `http://${MEDIA_SCHEME}.localhost`
  : `${MEDIA_SCHEME}://localhost`;

export type MediaQuery = Record<string, string | number | boolean | undefined | null>;

/** 判断 URL 是否由本应用的媒体自定义协议生成 */
export const isMediaUrl = (url: string): boolean => {
  if (!url) return false;
  return (
    url.startsWith(`${MEDIA_SCHEME}://`) || url.startsWith(`http://${MEDIA_SCHEME}.localhost/`)
  );
};

/** 构建媒体自定义协议 URL */
export const buildMediaUrl = (route: string, params?: MediaQuery): string => {
  const path = route.replace(/^\/+/, "");
  const query = new URLSearchParams();
  if (params) {
    for (const [key, value] of Object.entries(params)) {
      if (value !== undefined && value !== null) {
        query.set(key, String(value));
      }
    }
  }
  const qs = query.toString();
  return `${MEDIA_BASE}/${path}${qs ? `?${qs}` : ""}`;
};

/** 将媒体自定义协议 URL 还原为进程内 API 路径，便于 fetch 拦截后走 IPC */
export const mediaUrlToApiPath = (url: string): string | null => {
  if (!isMediaUrl(url)) return null;
  const rest = url.startsWith(MEDIA_BASE) ? url.slice(MEDIA_BASE.length) : "";
  if (!rest || rest === "/") return null;
  const path = rest.startsWith("/") ? rest : `/${rest}`;
  const hashIndex = path.indexOf("#");
  const clean = hashIndex >= 0 ? path.slice(0, hashIndex) : path;
  return `/api${clean}`;
};
