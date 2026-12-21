import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

export {};

declare global {
  interface Window {
    electron: {
      ipcRenderer: {
        send: (channel: string, ...args: unknown[]) => void;
        invoke: (channel: string, ...args: unknown[]) => Promise<any>;
        on: (channel: string, listener: (...args: any[]) => void) => void;
        once: (channel: string, listener: (...args: any[]) => void) => void;
        removeListener: (channel: string, listener: (...args: any[]) => void) => void;
        removeAllListeners: (channel: string) => void;
        sendSync: (channel: string) => never;
      };
    };
  }
}

const BYTES_MARK = "__splayer_bytes__";

const encodeValue = (value: unknown): unknown => {
  if (value === null || value === undefined) return value;
  if (value instanceof Uint8Array) {
    let binary = "";
    const chunk = 0x8000;
    for (let i = 0; i < value.length; i += chunk) {
      binary += String.fromCharCode.apply(
        null,
        value.subarray(i, Math.min(i + chunk, value.length)) as unknown as number[],
      );
    }
    return { [BYTES_MARK]: btoa(binary) };
  }
  if (value instanceof ArrayBuffer) {
    return encodeValue(new Uint8Array(value));
  }
  if (Array.isArray(value)) {
    return value.map(encodeValue);
  }
  if (typeof value === "object") {
    const out: Record<string, unknown> = {};
    for (const [k, v] of Object.entries(value as Record<string, unknown>)) {
      out[k] = encodeValue(v);
    }
    return out;
  }
  return value;
};

const decodeValue = (value: unknown): any => {
  if (value === null || value === undefined) return value;
  if (Array.isArray(value)) {
    return value.map(decodeValue);
  }
  if (typeof value === "object") {
    const obj = value as Record<string, unknown>;
    const keys = Object.keys(obj);
    if (keys.length === 1 && keys[0] === BYTES_MARK && typeof obj[BYTES_MARK] === "string") {
      const binary = atob(obj[BYTES_MARK] as string);
      const bytes = new Uint8Array(binary.length);
      for (let i = 0; i < binary.length; i++) bytes[i] = binary.charCodeAt(i);
      return bytes;
    }
    const out: Record<string, unknown> = {};
    for (const [k, v] of Object.entries(obj)) {
      out[k] = decodeValue(v);
    }
    return out;
  }
  return value;
};

export const proxyUrl = (url: string): string => {
  if (!url) return url;
  if (
    url.startsWith("data:") ||
    url.startsWith("blob:") ||
    url.startsWith("/") ||
    url.startsWith("http://localhost:") ||
    url.startsWith("http://127.0.0.1:")
  ) {
    return url;
  }
  if (/^https?:\/\//i.test(url)) {
    return `/api/proxy?url=${encodeURIComponent(url)}`;
  }
  return url;
};

const install = () => {
  if (typeof window === "undefined") return;
  const internals = (window as any).__TAURI_INTERNALS__;
  if (!internals) return;
  if ((window as any).__splayerShimInstalled) return;
  (window as any).__splayerShimInstalled = true;

  const listenersMap = new Map<
    string,
    { listeners: Set<(...args: any[]) => void>; ready: Promise<void> | null }
  >();

  const getEntry = (channel: string) => {
    let entry = listenersMap.get(channel);
    if (!entry) {
      entry = { listeners: new Set(), ready: null };
      listenersMap.set(channel, entry);
    }
    return entry;
  };

  const ensureListening = (channel: string) => {
    const entry = getEntry(channel);
    if (!entry.ready) {
      entry.ready = listen(`splayer://ipc/${channel}`, (event) => {
        const payload = event.payload as { args?: unknown[] } | null;
        const args = decodeValue(payload?.args ?? []);
        const list = Array.from(entry.listeners);
        for (const fn of list) {
          try {
            fn({}, ...(Array.isArray(args) ? args : [args]));
          } catch (err) {
            console.error("[shim] listener error", channel, err);
          }
        }
      }).then(() => undefined);
    }
    return entry.ready;
  };

  const ipcRenderer = {
    send: (channel: string, ...args: unknown[]) => {
      void invoke("ipc_send", { channel, args: encodeValue(args) }).catch((err) => {
        console.warn("[shim] ipc_send failed:", channel, err);
      });
    },
    invoke: async (channel: string, ...args: unknown[]) => {
      const result = await invoke("ipc_invoke", { channel, args: encodeValue(args) });
      return decodeValue(result);
    },
    on: (channel: string, listener: (...args: any[]) => void) => {
      const entry = getEntry(channel);
      entry.listeners.add(listener);
      void ensureListening(channel);
    },
    once: (channel: string, listener: (...args: any[]) => void) => {
      const entry = getEntry(channel);
      const wrapper = (...args: any[]) => {
        entry.listeners.delete(wrapper);
        listener(...args);
      };
      entry.listeners.add(wrapper);
      void ensureListening(channel);
    },
    removeListener: (channel: string, listener: (...args: any[]) => void) => {
      listenersMap.get(channel)?.listeners.delete(listener);
    },
    removeAllListeners: (channel: string) => {
      listenersMap.get(channel)?.listeners.clear();
    },
    sendSync: (channel: string): never => {
      throw new Error(`sendSync is not supported in Tauri: ${channel}`);
    },
  };

  (window as any).electron = { ipcRenderer };

  (window as any).api = {
    store: {
      get: (key: string) => ipcRenderer.invoke("store-get", key),
      set: (key: string, value: unknown) => ipcRenderer.invoke("store-set", key, value),
      has: (key: string) => ipcRenderer.invoke("store-has", key),
      delete: (key: string) => ipcRenderer.invoke("store-delete", key),
      reset: (keys?: string[]) => ipcRenderer.invoke("store-reset", keys),
      export: (data: unknown) => ipcRenderer.invoke("store-export", data),
      import: () => ipcRenderer.invoke("store-import"),
    },
  };

  (window as any).logger = {
    info: (message: string, ...args: unknown[]) =>
      ipcRenderer.send("renderer-log", "info", message, args),
    warn: (message: string, ...args: unknown[]) =>
      ipcRenderer.send("renderer-log", "warn", message, args),
    error: (message: string, ...args: unknown[]) =>
      ipcRenderer.send("renderer-log", "error", message, args),
    debug: (message: string, ...args: unknown[]) =>
      ipcRenderer.send("renderer-log", "debug", message, args),
  };

  // 外部链接使用系统浏览器打开
  const originalOpen = window.open.bind(window);
  window.open = ((url?: string | URL, target?: string, features?: string) => {
    const href = typeof url === "string" ? url : url?.toString() ?? "";
    if (/^https?:\/\//i.test(href)) {
      void invoke("open_external", { url: href }).catch((err) => {
        console.warn("[shim] open_external failed", err);
      });
      return null;
    }
    return originalOpen(url as any, target, features);
  }) as typeof window.open;

  // 文档标题同步到窗口标题
  try {
    const desc = Object.getOwnPropertyDescriptor(Document.prototype, "title");
    if (desc?.get && desc?.set) {
      Object.defineProperty(document, "title", {
        configurable: true,
        get() {
          return desc.get!.call(document);
        },
        set(value: string) {
          desc.set!.call(document, value);
          void invoke("win_set_title", { title: String(value ?? "") }).catch(() => {});
        },
      });
    }
  } catch {
    /* ignore */
  }

  // 拖拽区域回退（data-tauri-drag-region）
  // 注意：只应让真正的空白拖拽区域触发窗口拖拽，
  // 标题栏内的按钮、自定义可点击元素（div.user 等）以及显式 no-drag 区域必须排除，
  // 否则 mousedown 会进入系统拖拽循环并吞掉后续 click 事件。
  const NO_DRAG_SELECTOR = [
    "button",
    "a",
    "input",
    "textarea",
    "select",
    "option",
    "label",
    "summary",
    "[contenteditable]:not([contenteditable='false'])",
    "[tabindex]:not([tabindex='-1'])",
    "[role='button']",
    "[role='link']",
    "[role='menuitem']",
    "[role='tab']",
    "[role='checkbox']",
    "[role='radio']",
    "[role='switch']",
    "[role='option']",
    "[data-no-drag]",
  ].join(",");

  const isNoDragRegion = (target: Element, dragEl: Element): boolean => {
    let el: Element | null = target;
    while (el && el !== dragEl) {
      if (el.matches(NO_DRAG_SELECTOR)) return true;
      const style = window.getComputedStyle(el);
      const appRegion =
        style.getPropertyValue("-webkit-app-region").trim() ||
        style.getPropertyValue("app-region").trim();
      if (appRegion === "no-drag") return true;
      // 自定义的可点击 div 往往设置了 pointer 光标，也不应触发窗口拖拽
      if (style.cursor === "pointer") return true;
      el = el.parentElement;
    }
    return false;
  };

  document.addEventListener(
    "mousedown",
    (event) => {
      if (event.button !== 0) return;
      const target = event.target as Element | null;
      if (!target) return;
      const dragEl = target.closest?.("[data-tauri-drag-region]");
      if (!dragEl) return;
      if (isNoDragRegion(target, dragEl)) return;
      void invoke("start_dragging").catch(() => {});
    },
    true,
  );

  // 跨域图片经同源代理加载，避免 COEP 拦截
  try {
    const imgSrcDesc = Object.getOwnPropertyDescriptor(HTMLImageElement.prototype, "src");
    if (imgSrcDesc?.get && imgSrcDesc?.set) {
      Object.defineProperty(HTMLImageElement.prototype, "src", {
        configurable: true,
        get() {
          return imgSrcDesc.get!.call(this);
        },
        set(value: string) {
          imgSrcDesc.set!.call(this, proxyUrl(String(value ?? "")));
        },
      });
    }
    const originalSetAttr = Element.prototype.setAttribute;
    Element.prototype.setAttribute = function (name: string, value: string) {
      if (this instanceof HTMLImageElement && name.toLowerCase() === "src") {
        return originalSetAttr.call(this, name, proxyUrl(String(value ?? "")));
      }
      return originalSetAttr.call(this, name, value);
    };
  } catch {
    /* ignore */
  }
};

install();
