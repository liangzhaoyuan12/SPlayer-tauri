import axios, { AxiosInstance, AxiosRequestConfig, AxiosError, AxiosResponse } from "axios";
import { useSettingStore } from "@/stores";
import { getCookie } from "./cookie";
import { isLogin } from "./auth";
import axiosRetry from "axios-retry";

// 全局地址
const baseURL: string = "/api/netease";

// 基础配置
const server: AxiosInstance = axios.create({
  baseURL,
  // 使用 fetch 适配器，便于 shim 统一接管为 Tauri IPC
  adapter: "fetch",
  // 允许跨域
  withCredentials: true,
  // 超时时间
  timeout: 15000,
});

// 请求重试
axiosRetry(server, {
  // 重试次数
  retries: 3,
});

// 请求拦截器
server.interceptors.request.use(
  (request) => {
    // 绝对 URL 请求经同源代理转发，避免 WebView CORS 限制
    const absoluteUrl = request.url && /^https?:\/\//i.test(request.url);
    const absoluteBase = request.baseURL && /^https?:\/\//i.test(request.baseURL);
    if (absoluteUrl || absoluteBase) {
      const target = absoluteUrl
        ? new URL(request.url as string)
        : new URL(request.url || "", request.baseURL);
      if (request.params && typeof request.params === "object") {
        Object.entries(request.params as Record<string, unknown>).forEach(([k, v]) => {
          if (v !== undefined && v !== null) target.searchParams.set(k, String(v));
        });
      }
      request.url = `/api/proxy?url=${encodeURIComponent(target.toString())}`;
      request.baseURL = "";
      request.params = {};
    }
    // pinia
    const settingStore = useSettingStore();
    if (!request.params) request.params = {};
    // Cookie
    if (!request.params.noCookie && (isLogin() || getCookie("MUSIC_U") !== null)) {
      const cookie = `MUSIC_U=${getCookie("MUSIC_U")};os=pc;`;
      request.params.cookie = cookie;
    }
    // 自定义 realIP
    if (settingStore.useRealIP) {
      if (settingStore.realIP) {
        request.params.realIP = settingStore.realIP;
      } else {
        request.params.randomCNIP = true;
      }
    }
    // proxy
    if (settingStore.proxyProtocol !== "off") {
      const protocol = settingStore.proxyProtocol.toLowerCase();
      const server = settingStore.proxyServe;
      const port = settingStore.proxyPort;
      const proxy = `${protocol}://${server}:${port}`;
      if (proxy) request.params.proxy = proxy;
    }
    // 发送请求
    return request;
  },
  (error: AxiosError) => {
    console.error("请求发送失败：", error);
    return Promise.reject(error);
  },
);

// 响应拦截器
server.interceptors.response.use(
  (response: AxiosResponse) => response,
  (error: AxiosError) => {
    // 超时/网络错误
    if (
      error.code === "ECONNABORTED" ||
      error.message.includes("timeout") ||
      error.message.includes("Network Error")
    ) {
      window.$message?.warning("网络请求超时，请检查网络连接");
      // 返回 null 而非 reject，业务代码需要检查返回值
      return Promise.resolve({ data: null });
    }

    const { response } = error;
    // 状态码处理（仅记录日志，不触发弹窗）
    switch (response?.status) {
      case 400:
        console.warn("客户端错误：", response.status, response.statusText);
        break;
      case 401:
        console.warn("未授权：", response.status, response.statusText);
        break;
      case 403:
        console.warn("禁止访问：", response.status, response.statusText);
        break;
      case 404:
        console.warn("未找到资源：", response.status, response.statusText);
        break;
      case 500:
        console.warn("服务器错误：", response.status, response.statusText);
        break;
      default:
        console.warn("未处理的错误：", error.message);
    }
    // 返回错误
    return Promise.reject(error);
  },
);

// 请求
const request = async <T = any>(config: AxiosRequestConfig): Promise<T> => {
  // 返回请求数据
  const { data } = await server.request(config);
  return data as T;
};

export default request;
