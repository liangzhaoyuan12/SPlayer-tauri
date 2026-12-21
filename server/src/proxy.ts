import { fetch as undiciFetch, ProxyAgent } from "undici";
import { storeGetRemote } from "./bridge";

let cachedProxy = "";
let lastLoaded = 0;
let agent: ProxyAgent | null = null;
let agentProxy = "";

const PROXY_CACHE_TTL = 1500;

export const setProxyUrl = (url: string) => {
  cachedProxy = typeof url === "string" ? url : "";
  lastLoaded = Date.now();
};

const resolveProxy = async (): Promise<string> => {
  if (Date.now() - lastLoaded < PROXY_CACHE_TTL) return cachedProxy;
  lastLoaded = Date.now();
  try {
    const value = await storeGetRemote("proxy");
    cachedProxy = typeof value === "string" ? value : "";
  } catch {
    /* 保持上一次缓存值 */
  }
  return cachedProxy;
};

/**
 * 出站请求统一入口：若应用设置了网络代理，则通过 ProxyAgent 发送。
 */
export const outboundFetch = async (url: string, init?: any): Promise<any> => {
  const proxy = await resolveProxy();
  let dispatcher: ProxyAgent | undefined;
  if (proxy) {
    if (!agent || agentProxy !== proxy) {
      try {
        await agent?.close();
      } catch {
        /* ignore */
      }
      agent = new ProxyAgent(proxy);
      agentProxy = proxy;
    }
    dispatcher = agent;
  }
  const options = { ...(init || {}) } as Record<string, unknown>;
  if (dispatcher) options.dispatcher = dispatcher;
  return undiciFetch(url, options as any);
};
