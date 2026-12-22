/**
 * WebView 可加载 / 可代理 URL 工具
 *
 * 媒体资源统一使用 splayer-media 自定义协议，API 请求由 shim 拦截 window.fetch 后走 Tauri IPC。
 */

import { buildMediaUrl, isMediaUrl, MEDIA_BASE } from "./mediaUrl";

const LOCAL_URL_RE = /^https?:\/\/(localhost|127\.0\.0\.1)(:\d+)?(\/|$)/i;

/** 从 `/api/local-file?path=...` 之类的旧路径中提取 query 部分 */
const parseLegacyApiPath = (url: string, route: string): string | null => {
  const prefix = `/api/${route}`;
  if (!url.startsWith(prefix)) return null;
  if (url.length > prefix.length && url[prefix.length] !== "?" && url[prefix.length] !== "#") {
    return null;
  }
  const queryStart = url.indexOf("?");
  if (queryStart < 0) return "";
  const hashIndex = url.indexOf("#");
  return url.slice(queryStart + 1, hashIndex >= 0 ? hashIndex : undefined);
};

export const toPlayableUrl = (url: string): string => {
  if (!url) return url;
  if (isMediaUrl(url) || url.startsWith("blob:") || url.startsWith("data:")) return url;

  // 兼容旧代码中残留的 /api/local-file、/api/remote-stream 路径
  const legacyLocal = parseLegacyApiPath(url, "local-file");
  if (legacyLocal !== null) {
    return `${MEDIA_BASE}/local-file${legacyLocal ? `?${legacyLocal}` : ""}`;
  }
  const legacyRemote = parseLegacyApiPath(url, "remote-stream");
  if (legacyRemote !== null) {
    return `${MEDIA_BASE}/remote-stream${legacyRemote ? `?${legacyRemote}` : ""}`;
  }
  if (url.startsWith("/api/")) return url;

  if (url.startsWith("file://")) {
    let raw = url.slice("file://".length);
    try {
      raw = decodeURIComponent(raw);
    } catch {
      /* ignore */
    }
    if (raw.startsWith("localhost/")) raw = raw.slice("localhost".length);
    if (/^\/[A-Za-z]:/.test(raw)) raw = raw.slice(1);
    return buildMediaUrl("local-file", { path: raw });
  }

  if (/^https?:\/\//i.test(url)) {
    if (LOCAL_URL_RE.test(url)) return url;
    return buildMediaUrl("remote-stream", { url });
  }

  return url;
};

export const proxiedFetch = (url: string, init?: RequestInit): Promise<Response> => {
  if (
    /^https?:\/\//i.test(url) &&
    !LOCAL_URL_RE.test(url) &&
    !isMediaUrl(url) &&
    !url.startsWith(window.location?.origin ?? "http://localhost")
  ) {
    return fetch(`/api/proxy?url=${encodeURIComponent(url)}`, init);
  }
  return fetch(url, init);
};

export const proxyUrl = (url: string): string => {
  if (!url) return url;
  if (
    isMediaUrl(url) ||
    url.startsWith("data:") ||
    url.startsWith("blob:") ||
    url.startsWith("/") ||
    LOCAL_URL_RE.test(url)
  ) {
    return url;
  }
  if (/^https?:\/\//i.test(url)) return buildMediaUrl("proxy", { url });
  return url;
};
