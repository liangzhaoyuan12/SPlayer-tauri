import { createLogger } from "./logger";
const log = createLogger("bridge");

let bridgeBaseUrl = "http://127.0.0.1:0";
let bridgeToken = process.env.SPLAYER_BRIDGE_TOKEN || "";
let devMode = false;

export const configureBridge = (url: string, token?: string, dev?: boolean) => {
  bridgeBaseUrl = url.replace(/\/$/, "");
  if (token) bridgeToken = token;
  if (typeof dev === "boolean") devMode = dev;
};
export const isDevMode = () => devMode;

export const bridgePost = async <T = any>(path: string, body: unknown = {}): Promise<T> => {
  try {
    const res = await fetch(`${bridgeBaseUrl}${path}`, {
      method: "POST",
      headers: {
        "Content-Type": "application/json",
        "X-SPlayer-Token": bridgeToken,
      },
      body: JSON.stringify(body ?? {}),
    });
    if (!res.ok) {
      return { ok: false, error: `bridge status ${res.status}` } as unknown as T;
    }
    return (await res.json()) as T;
  } catch (error) {
    log.error("bridge request failed", path, error);
    return { ok: false, error: error instanceof Error ? error.message : String(error) } as unknown as T;
  }
};

export const emitToTarget = async (
  to: "main" | "lyric" | "taskbar",
  channel: string,
  args: unknown[] = [],
): Promise<{ ok: boolean; error?: string }> => {
  return bridgePost(`/__bridge/emit`, { to, channel, args });
};

export const getTrackInfo = async (): Promise<{ ok: boolean; data?: any; error?: string }> => {
  return bridgePost(`/__bridge/track-info`, {});
};

export const storeGetRemote = async (key: string): Promise<any> => {
  const res = await bridgePost<{ ok: boolean; value?: any }>(`/__bridge/store-get`, { key });
  return res?.ok ? res.value : undefined;
};
