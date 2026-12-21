/**
 * WebView 可加载 / 可代理 URL 工具
 */

const LOCAL_URL_RE = /^https?:\/\/(localhost|127\.0\.0\.1)(:\d+)?(\/|$)/i;

export const toPlayableUrl = (url: string): string => {
  if (!url) return url;
  if (url.startsWith("/api/") || url.startsWith("blob:") || url.startsWith("data:")) return url;

  if (url.startsWith("file://")) {
    let raw = url.slice("file://".length);
    try {
      raw = decodeURIComponent(raw);
    } catch {
      /* ignore */
    }
    if (raw.startsWith("localhost/")) raw = raw.slice("localhost".length);
    if (/^\/[A-Za-z]:/.test(raw)) raw = raw.slice(1);
    return `/api/local-file?path=${encodeURIComponent(raw)}`;
  }

  if (/^https?:\/\//i.test(url)) {
    if (LOCAL_URL_RE.test(url)) return url;
    return `/api/remote-stream?url=${encodeURIComponent(url)}`;
  }

  return url;
};

export const proxiedFetch = (url: string, init?: RequestInit): Promise<Response> => {
  if (/^https?:\/\//i.test(url) && !LOCAL_URL_RE.test(url) && !url.startsWith(window.location?.origin ?? "http://localhost")) {
    return fetch(`/api/proxy?url=${encodeURIComponent(url)}`, init);
  }
  return fetch(url, init);
};

export const proxyUrl = (url: string): string => {
  if (!url) return url;
  if (
    url.startsWith("data:") ||
    url.startsWith("blob:") ||
    url.startsWith("/") ||
    LOCAL_URL_RE.test(url)
  ) {
    return url;
  }
  if (/^https?:\/\//i.test(url)) return `/api/proxy?url=${encodeURIComponent(url)}`;
  return url;
};
