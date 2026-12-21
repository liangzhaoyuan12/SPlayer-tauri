import { resolve, extname } from "node:path";
import { createReadStream } from "node:fs";
import { stat, access } from "node:fs/promises";
import { Readable } from "node:stream";
import { constants as fsConstants } from "node:fs";
import fastifyCookie from "@fastify/cookie";
import fastifyMultipart from "@fastify/multipart";
import fastifyStatic from "@fastify/static";
import fastify, { FastifyReply, FastifyRequest } from "fastify";
import { parseArgs, HTTP_PORT, SERVER_HOST, WS_PORT_DEFAULT } from "./config";
import { serverLog } from "./logger";
import { initNcmAPI } from "./netease";
import { initUnblockAPI } from "./unblock";
import { initControlAPI } from "./control";
import { initQQMusicAPI } from "./qqmusic";
import { configureBridge } from "./bridge";
import { encodeBytesDeep } from "./bytes";
import { outboundFetch, setProxyUrl } from "./proxy";
import { getMetadata, getLyric, getCover, readLocalLyric } from "./metadata";
import { SocketService } from "./socket";

const args = parseArgs(process.argv.slice(2));
const port = Number(args.port ?? HTTP_PORT);
const rendererDir = typeof args["renderer-dir"] === "string" ? args["renderer-dir"] : "";
const dev = args.dev === true || args.dev === "true";
const bridgeUrl = typeof args["bridge-url"] === "string" ? args["bridge-url"] : "";
const bridgeToken =
  (typeof args["bridge-token"] === "string" ? args["bridge-token"] : "") ||
  process.env.SPLAYER_BRIDGE_TOKEN ||
  "";

configureBridge(bridgeUrl || "http://127.0.0.1:0", bridgeToken, dev);

const MIME_TYPES: Record<string, string> = {
  ".mp3": "audio/mpeg",
  ".flac": "audio/flac",
  ".wav": "audio/wav",
  ".m4a": "audio/mp4",
  ".aac": "audio/aac",
  ".ogg": "audio/ogg",
  ".opus": "audio/ogg",
  ".wma": "audio/x-ms-wma",
  ".ape": "audio/ape",
  ".jpg": "image/jpeg",
  ".jpeg": "image/jpeg",
  ".png": "image/png",
  ".webp": "image/webp",
  ".gif": "image/gif",
  ".svg": "image/svg+xml",
  ".bmp": "image/bmp",
  ".ico": "image/x-icon",
  ".json": "application/json",
  ".txt": "text/plain; charset=utf-8",
  ".lrc": "text/plain; charset=utf-8",
  ".wasm": "application/wasm",
  ".js": "application/javascript",
  ".css": "text/css",
  ".html": "text/html",
};

const contentTypeOf = (filePath: string) =>
  MIME_TYPES[extname(filePath).toLowerCase()] || "application/octet-stream";

const isStrictIsolationRequest = (url: string, referer?: string) => {
  const isDesktopLyric =
    url.includes("win=desktop-lyric") ||
    (referer ? String(referer).includes("win=desktop-lyric") : false);
  return !isDesktopLyric;
};

const PROXY_ALLOWED_REQUEST_HEADERS = [
  "content-type",
  "accept",
  "authorization",
  "range",
  "if-range",
  "if-none-match",
  "if-modified-since",
  "user-agent",
];
const PROXY_ALLOWED_RESPONSE_HEADERS = [
  "content-type",
  "content-length",
  "content-range",
  "accept-ranges",
  "cache-control",
  "etag",
  "last-modified",
  "content-disposition",
];

const isHttpUrl = (value: string) => {
  try {
    const u = new URL(value);
    return u.protocol === "http:" || u.protocol === "https:";
  } catch {
    return false;
  }
};

const internalAuth = (req: FastifyRequest) => {
  if (!bridgeToken) return true;
  return req.headers["x-splayer-token"] === bridgeToken;
};

const createServer = async () => {
  const server = fastify({
    logger: false,
    routerOptions: { ignoreTrailingSlash: true },
    exposeHeadRoutes: false,
    bodyLimit: 512 * 1024 * 1024,
  });

  await server.register(fastifyCookie);
  await server.register(fastifyMultipart, { limits: { fileSize: 512 * 1024 * 1024 } });

  // 自定义 body 解析，保留 rawBody 供代理透传
  server.removeContentTypeParser("application/json");
  server.addContentTypeParser("application/json", { parseAs: "buffer" }, (req, body, done) => {
    const buf = body as Buffer;
    (req as any).rawBody = buf;
    if (!buf.length) return done(null, {});
    try {
      done(null, JSON.parse(buf.toString("utf-8")));
    } catch (error) {
      done(error as Error, undefined);
    }
  });
  server.addContentTypeParser("*", { parseAs: "buffer" }, (req, body, done) => {
    const buf = body as Buffer;
    (req as any).rawBody = buf;
    const ct = String(req.headers["content-type"] || "");
    if (ct.includes("application/x-www-form-urlencoded")) {
      const params = new URLSearchParams(buf.toString("utf-8"));
      const obj: Record<string, string> = {};
      for (const [k, v] of params.entries()) obj[k] = v;
      return done(null, obj);
    }
    done(null, buf);
  });

  // 注入 COOP/COEP/CORP 头（desktop-lyric 跳过）
  server.addHook("onSend", async (req, reply, payload) => {
    const url = req.url || "";
    if (isStrictIsolationRequest(url, req.headers.referer as string | undefined)) {
      reply.header("Cross-Origin-Opener-Policy", "same-origin");
      reply.header("Cross-Origin-Embedder-Policy", "require-corp");
      reply.header("Cross-Origin-Resource-Policy", "cross-origin");
    }
    return payload;
  });

  // 静态资源
  if (!dev && rendererDir) {
    const root = resolve(rendererDir);
    serverLog.info("Serving static files from", root);
    await server.register(fastifyStatic, {
      root,
      prefix: "/",
      wildcard: false,
    });
  }

  server.get("/api", (_, reply) => {
    reply.send({
      name: "SPlayer API",
      description: "SPlayer API service",
      author: "@imsyy",
      list: [
        { name: "NeteaseCloudMusicApi", url: "/api/netease" },
        { name: "UnblockAPI", url: "/api/unblock" },
        { name: "ControlAPI", url: "/api/control" },
        { name: "QQMusicAPI", url: "/api/qqmusic" },
      ],
    });
  });

  server.register(initNcmAPI, { prefix: "/api" });
  server.register(initUnblockAPI, { prefix: "/api" });
  server.register(initControlAPI, { prefix: "/api" });
  server.register(initQQMusicAPI, { prefix: "/api" });

  // 本地文件读取（支持 Range）
  const localFileHandler = async (req: FastifyRequest, reply: FastifyReply) => {
    const { path: rawPath } = req.query as { path?: string };
    if (!rawPath) return reply.code(400).send({ error: "path is required" });
    const filePath = resolve(rawPath);
    let stats;
    try {
      await access(filePath, fsConstants.R_OK);
      stats = await stat(filePath);
    } catch {
      return reply.code(404).send({ error: "File not found" });
    }
    if (stats.isDirectory()) return reply.code(400).send({ error: "path is a directory" });

    const total = stats.size;
    const rangeHeader = req.headers.range;
    reply.header("Accept-Ranges", "bytes");
    reply.header("Content-Type", contentTypeOf(filePath));

    if (rangeHeader) {
      const match = /^bytes=(\d*)-(\d*)$/.exec(String(rangeHeader).trim());
      if (!match) {
        reply.header("Content-Range", `bytes */${total}`);
        return reply.code(416).send();
      }
      let start = match[1] ? parseInt(match[1], 10) : 0;
      let end = match[2] ? parseInt(match[2], 10) : total - 1;
      if (!match[1] && match[2]) {
        start = Math.max(0, total - parseInt(match[2], 10));
        end = total - 1;
      }
      if (Number.isNaN(start) || Number.isNaN(end) || start > end || start >= total) {
        reply.header("Content-Range", `bytes */${total}`);
        return reply.code(416).send();
      }
      end = Math.min(end, total - 1);
      const chunkSize = end - start + 1;
      reply.code(206);
      reply.header("Content-Range", `bytes ${start}-${end}/${total}`);
      reply.header("Content-Length", String(chunkSize));
      if (req.method === "HEAD") return reply.send();
      return reply.send(createReadStream(filePath, { start, end }));
    }

    reply.header("Content-Length", String(total));
    if (req.method === "HEAD") return reply.send();
    return reply.send(createReadStream(filePath));
  };
  server.get("/api/local-file", localFileHandler);
  server.head("/api/local-file", localFileHandler);

  // 远程音频流（透传 Range）
  const remoteStreamHandler = async (req: FastifyRequest, reply: FastifyReply) => {
    const { url } = req.query as { url?: string };
    if (!url || !isHttpUrl(url)) return reply.code(400).send({ error: "invalid url" });
    const headers: Record<string, string> = {};
    if (req.headers.range) headers["Range"] = String(req.headers.range);
    if (req.headers["if-range"]) headers["If-Range"] = String(req.headers["if-range"]);
    if (req.headers["user-agent"]) headers["User-Agent"] = String(req.headers["user-agent"]);
    try {
      const controller = new AbortController();
      const timeout = setTimeout(() => controller.abort(), 30000);
      const res = await outboundFetch(url, {
        method: req.method === "HEAD" ? "HEAD" : "GET",
        headers,
        redirect: "follow",
        signal: controller.signal,
      });
      clearTimeout(timeout);
      reply.code(res.status);
      const copy = [
        "content-type",
        "content-length",
        "content-range",
        "accept-ranges",
        "cache-control",
        "etag",
        "last-modified",
      ];
      for (const h of copy) {
        const v = res.headers.get(h);
        if (v) reply.header(h, v);
      }
      if (req.method === "HEAD" || !res.body) return reply.send();
      const nodeStream = Readable.fromWeb(res.body as any);
      req.raw.on("close", () => {
        try {
          nodeStream.destroy();
        } catch {
          /* ignore */
        }
      });
      return reply.send(nodeStream);
    } catch (error: any) {
      const isTimeout = error?.name === "AbortError";
      return reply.code(isTimeout ? 504 : 502).send({
        error: isTimeout ? "upstream timeout" : "upstream fetch failed",
        message: error instanceof Error ? error.message : String(error),
      });
    }
  };
  server.get("/api/remote-stream", remoteStreamHandler);
  server.head("/api/remote-stream", remoteStreamHandler);

  // 通用 HTTP 代理
  const proxyHandler = async (req: FastifyRequest, reply: FastifyReply) => {
    const { url } = req.query as { url?: string };
    if (!url || !isHttpUrl(url)) {
      return reply.code(400).send({ error: "invalid url" });
    }
    const headers: Record<string, string> = {};
    for (const [key, value] of Object.entries(req.headers)) {
      const lower = key.toLowerCase();
      if (lower === "cookie" || lower === "host" || lower === "content-length") continue;
      if (
        PROXY_ALLOWED_REQUEST_HEADERS.includes(lower) ||
        lower.startsWith("x-emby-") ||
        lower.startsWith("x-mediabrowser-")
      ) {
        if (typeof value === "string") headers[key] = value;
        else if (Array.isArray(value)) headers[key] = value.join(", ");
      }
    }
    let body: Buffer | undefined;
    if (!["GET", "HEAD"].includes(req.method)) {
      const rawBody = (req as any).rawBody as Buffer | undefined;
      if (rawBody && rawBody.length > 0) {
        body = rawBody;
        if (!headers["content-type"]) headers["content-type"] = "application/octet-stream";
      } else if (req.body && typeof req.body === "object" && !Buffer.isBuffer(req.body)) {
        body = Buffer.from(JSON.stringify(req.body));
        headers["content-type"] = "application/json";
      } else if (typeof req.body === "string") {
        body = Buffer.from(req.body);
      } else if (Buffer.isBuffer(req.body)) {
        body = req.body;
      }
    }
    try {
      const controller = new AbortController();
      const timeout = setTimeout(() => controller.abort(), 30000);
      const res = await outboundFetch(url, {
        method: req.method,
        headers,
        body: body && body.length ? new Uint8Array(body) : undefined,
        redirect: "follow",
        signal: controller.signal,
      });
      clearTimeout(timeout);
      reply.code(res.status);
      for (const [key, value] of res.headers.entries()) {
        const lower = key.toLowerCase();
        if (
          PROXY_ALLOWED_RESPONSE_HEADERS.includes(lower) ||
          lower.startsWith("x-") ||
          lower === "location"
        ) {
          reply.header(key, value);
        }
      }
      if (req.method === "HEAD" || !res.body) return reply.send();
      const nodeStream = Readable.fromWeb(res.body as any);
      req.raw.on("close", () => {
        try {
          nodeStream.destroy();
        } catch {
          /* ignore */
        }
      });
      return reply.send(nodeStream);
    } catch (error: any) {
      const isTimeout = error?.name === "AbortError";
      return reply.code(isTimeout ? 504 : 502).send({
        error: isTimeout ? "upstream timeout" : "upstream fetch failed",
        message: error instanceof Error ? error.message : String(error),
      });
    }
  };
  for (const method of ["GET", "HEAD", "POST", "PUT", "DELETE", "PATCH", "OPTIONS"] as const) {
    server.route({ method, url: "/api/proxy", handler: proxyHandler });
  }

  // 内部接口（供 Rust 调用）
  server.get("/__internal/health", async () => ({ ok: true, pid: process.pid, port }));

  // 更新出站代理（由 Rust 在设置/清除代理时调用）
  server.post("/__internal/proxy", async (req, reply) => {
    if (!checkInternal(req, reply)) return;
    const { url } = (req.body ?? {}) as { url?: string };
    setProxyUrl(typeof url === "string" ? url : "");
    return reply.send({ ok: true });
  });

  const checkInternal = (req: FastifyRequest, reply: FastifyReply) => {
    if (!internalAuth(req)) {
      reply.code(401).send({ error: "unauthorized" });
      return false;
    }
    return true;
  };

  server.post("/__internal/metadata", async (req, reply) => {
    if (!checkInternal(req, reply)) return;
    const { path } = (req.body ?? {}) as { path?: string };
    if (!path) return reply.code(400).send({ error: "path is required" });
    try {
      return reply.send(encodeBytesDeep(await getMetadata(path)));
    } catch (error: any) {
      return reply.code(500).send({ error: error?.message || String(error) });
    }
  });

  server.post("/__internal/lyric", async (req, reply) => {
    if (!checkInternal(req, reply)) return;
    const { path } = (req.body ?? {}) as { path?: string };
    if (!path) return reply.code(400).send({ error: "path is required" });
    try {
      return reply.send(encodeBytesDeep(await getLyric(path)));
    } catch (error: any) {
      return reply.code(500).send({ error: error?.message || String(error) });
    }
  });

  server.post("/__internal/cover", async (req, reply) => {
    if (!checkInternal(req, reply)) return;
    const { path } = (req.body ?? {}) as { path?: string };
    if (!path) return reply.code(400).send({ error: "path is required" });
    try {
      const data = await getCover(path);
      return reply.send(data ? encodeBytesDeep(data) : null);
    } catch (error: any) {
      return reply.code(500).send({ error: error?.message || String(error) });
    }
  });

  server.post("/__internal/local-lyric", async (req, reply) => {
    if (!checkInternal(req, reply)) return;
    const { lyricDirs, id } = (req.body ?? {}) as { lyricDirs?: string[]; id?: number };
    try {
      return reply.send(await readLocalLyric(lyricDirs ?? [], Number(id)));
    } catch (error: any) {
      return reply.code(500).send({ error: error?.message || String(error) });
    }
  });

  const socketService = SocketService.getInstance();

  server.post("/__internal/socket/start", async (req, reply) => {
    if (!checkInternal(req, reply)) return;
    const { port: p } = (req.body ?? {}) as { port?: number };
    try {
      const targetPort = Number(p ?? WS_PORT_DEFAULT);
      const available = await socketService.testPort(targetPort);
      if (!available) {
        return reply.send({ success: false, message: `端口 ${targetPort} 不可用` });
      }
      const result = await socketService.start(targetPort, true);
      return reply.send({ success: true, data: { port: result.port } });
    } catch (error: any) {
      return reply.send({ success: false, message: error?.message || String(error) });
    }
  });

  server.post("/__internal/socket/stop", async (req, reply) => {
    if (!checkInternal(req, reply)) return;
    try {
      await socketService.stop();
      return reply.send({ success: true, data: null });
    } catch (error: any) {
      return reply.send({ success: false, message: error?.message || String(error) });
    }
  });

  server.get("/__internal/socket/status", async (req, reply) => {
    if (!checkInternal(req, reply)) return;
    return reply.send({ running: socketService.isRunning(), port: socketService.getPort() });
  });

  server.post("/__internal/socket/test-port", async (req, reply) => {
    if (!checkInternal(req, reply)) return;
    const { port: p } = (req.body ?? {}) as { port?: number };
    const ok = await socketService.testPort(Number(p));
    return reply.send({ ok });
  });

  server.post("/__internal/socket/emit", async (req, reply) => {
    if (!checkInternal(req, reply)) return;
    const { channel, args } = (req.body ?? {}) as { channel?: string; args?: unknown[] };
    try {
      if (channel === "play-status-change") {
        const status = args?.[0];
        socketService.broadcast({
          type: "status-change",
          data: { status, timestamp: Date.now() },
        });
      } else if (channel === "play-lyric-change") {
        const lyricData = (args?.[0] ?? {}) as { lrcData?: unknown; yrcData?: unknown };
        const { lrcData, yrcData } = lyricData;
        if (!lrcData && !yrcData) return reply.send({ ok: true });
        socketService.broadcast({
          type: "lyric-change",
          data: { lrcData, yrcData, timestamp: Date.now() },
        });
      } else if (channel === "play-song-change") {
        const options = (args?.[0] ?? {}) as Record<string, unknown>;
        socketService.broadcast({
          type: "song-change",
          data: { ...options, timestamp: Date.now() },
        });
      } else if (channel === "set-progress") {
        const options = (args?.[0] ?? {}) as { currentTime?: number; duration?: number };
        const { currentTime, duration } = options;
        if (currentTime === undefined || duration === undefined) return reply.send({ ok: true });
        socketService.broadcast({
          type: "progress-change",
          data: { currentTime, duration, timestamp: Date.now() },
        });
      }
      return reply.send({ ok: true });
    } catch (error: any) {
      return reply.send({ ok: false, error: error?.message || String(error) });
    }
  });

  return server;
};

const start = async () => {
  try {
    const server = await createServer();
    await server.listen({ port, host: SERVER_HOST });
    serverLog.info(`AppServer listening on http://${SERVER_HOST}:${port} (dev=${dev})`);

    const shutdown = async () => {
      serverLog.info("Shutting down...");
      try {
        await SocketService.getInstance().stop();
      } catch {
        /* ignore */
      }
      try {
        await server.close();
      } catch {
        /* ignore */
      }
      process.exit(0);
    };
    process.on("SIGTERM", shutdown);
    process.on("SIGINT", shutdown);
  } catch (error) {
    serverLog.error("AppServer failed to start", error);
    process.exit(1);
  }
};

void start();
