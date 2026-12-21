import { WebSocketServer, type WebSocket } from "ws";
import { createServer } from "net";
import { createLogger } from "./logger";
import { emitToTarget, getTrackInfo } from "./bridge";

const socketLog = createLogger("socket");

export class SocketService {
  private static instance: SocketService;

  private wss: WebSocketServer | null = null;
  private clients: Set<WebSocket> = new Set();
  private currentPort: number | null = null;

  private constructor() {}

  public static getInstance(): SocketService {
    if (!SocketService.instance) {
      SocketService.instance = new SocketService();
    }
    return SocketService.instance;
  }

  public isRunning(): boolean {
    return this.wss !== null;
  }

  public getPort(): number | null {
    return this.currentPort;
  }

  public async start(
    portOverride?: number,
    forceRestart: boolean = false,
  ): Promise<{ port: number }> {
    const port = portOverride ?? this.currentPort ?? 25885;
    if (this.wss && this.currentPort !== null) {
      if (this.currentPort === port) {
        return { port: this.currentPort };
      }
      if (forceRestart) {
        await this.stop();
      } else {
        return { port: this.currentPort };
      }
    }

    socketLog.info(`Trying to start WebSocket server on port ${port}`);
    const isAvailable = await this.testPort(port);
    if (!isAvailable) throw new Error(`端口 ${port} 不可用`);

    return new Promise<{ port: number }>((resolve, reject) => {
      try {
        const wss = new WebSocketServer({ port, host: "127.0.0.1" });
        this.wss = wss;
        this.currentPort = port;

        wss.on("connection", (socket: WebSocket) => {
          this.handleClientConnection(socket);
        });

        wss.once("listening", () => {
          socketLog.info(`WebSocket server started on port ${port}`);
          resolve({ port });
        });

        wss.once("error", (error: Error) => {
          socketLog.error("WebSocket server failed to start:", error);
          this.cleanupServer();
          reject(error);
        });
      } catch (error) {
        socketLog.error("WebSocket server creation error:", error);
        this.cleanupServer();
        reject(error instanceof Error ? error : new Error(String(error)));
      }
    });
  }

  public async testPort(port: number): Promise<boolean> {
    return new Promise<boolean>((resolve) => {
      const server = createServer();
      server.once("error", () => resolve(false));
      server.once("listening", () => {
        server.close(() => resolve(true));
      });
      try {
        server.listen(port, "127.0.0.1");
      } catch {
        resolve(false);
      }
    });
  }

  public async stop(): Promise<void> {
    if (!this.wss) {
      this.cleanupServer();
      return;
    }
    return new Promise<void>((resolve) => {
      const wss = this.wss;
      for (const client of this.clients) {
        try {
          client.close();
        } catch {
          /* ignore */
        }
      }
      this.clients.clear();
      wss.close(() => {
        socketLog.info("WebSocket server stopped");
        this.cleanupServer();
        resolve();
      });
    });
  }

  private cleanupServer(): void {
    this.wss = null;
    this.currentPort = null;
    this.clients.clear();
  }

  private handleClientConnection(socket: WebSocket): void {
    if (!this.isRunning()) {
      socket.close();
      return;
    }
    this.clients.add(socket);
    socketLog.info("WebSocket client connected");
    this.sendWelcome(socket);

    socket.on("message", (data: Buffer) => {
      try {
        this.handleMessage(socket, data.toString());
      } catch (error) {
        socketLog.error("Error parsing message:", error);
      }
    });
    socket.on("close", () => {
      this.clients.delete(socket);
      socketLog.info("WebSocket client disconnected");
    });
    socket.on("error", (error: Error) => {
      socketLog.error("WebSocket client error:", error);
    });
  }

  private handleMessage(socket: WebSocket, message: string): void {
    if (!this.isRunning()) return;
    if (!socket || !this.clients.has(socket)) return;

    const trimmedMessage = message.trim().toUpperCase();
    if (trimmedMessage === "PING") {
      try {
        if (socket.readyState === socket.OPEN) {
          socket.send("PONG");
        }
      } catch {
        /* ignore */
      }
      return;
    }

    let parsed: unknown;
    try {
      parsed = JSON.parse(message);
    } catch {
      this.sendToClient(socket, {
        type: "error",
        data: {
          message: "消息格式错误，请发送有效的 JSON 格式消息",
          received: message.substring(0, 100),
        },
      });
      return;
    }

    if (typeof parsed !== "object" || parsed === null || Array.isArray(parsed)) {
      this.sendToClient(socket, {
        type: "error",
        data: { message: "消息格式错误，根对象必须是对象类型" },
      });
      return;
    }

    const messageObj = parsed as { type?: string; data?: unknown };
    if (!messageObj.type) {
      this.sendToClient(socket, {
        type: "error",
        data: { message: "消息格式错误，缺少 type 字段" },
      });
      return;
    }

    if (messageObj.type === "control") {
      void this.handleControlCommand(socket, messageObj.data as { command?: string });
    } else if (messageObj.type === "get-song-info") {
      void this.handleGetSongInfo(socket);
    } else {
      this.sendToClient(socket, {
        type: "error",
        data: { message: `未知的消息类型: ${messageObj.type}` },
      });
    }
  }

  private async handleGetSongInfo(socket: WebSocket): Promise<void> {
    try {
      const result = await getTrackInfo();
      if (!result.ok) {
        throw new Error(result.error || "获取当前播放信息失败");
      }
      this.sendToClient(socket, { type: "song-info", data: result.data });
    } catch (error) {
      socketLog.error("Error getting current track info:", error);
      this.sendToClient(socket, {
        type: "error",
        data: { message: "获取当前播放信息失败" },
      });
    }
  }

  public sendToClient(socket: WebSocket, message: unknown): boolean {
    if (!this.isRunning() || !socket) return false;
    if (!this.clients.has(socket)) return false;
    if (socket.readyState !== socket.OPEN) return false;
    try {
      socket.send(JSON.stringify(message));
      return true;
    } catch (error) {
      socketLog.error("Error sending message to client:", error);
      return false;
    }
  }

  public broadcast(message: unknown): void {
    if (!this.isRunning() || this.clients.size === 0) return;
    const jsonMessage = JSON.stringify(message);
    for (const client of this.clients) {
      if (client.readyState === client.OPEN) {
        try {
          client.send(jsonMessage);
        } catch (error) {
          socketLog.error("Error broadcasting to client:", error);
        }
      }
    }
  }

  private async handleControlCommand(
    socket: WebSocket,
    data: { command?: string },
  ): Promise<void> {
    const command = data?.command;
    if (!command) {
      // 检查主窗口是否存在（原实现先检查主窗口）
      const probe = await emitToTarget("main", "__probe__", []);
      if (!probe.ok) {
        this.sendToClient(socket, {
          type: "error",
          data: { message: "应用程序未找到或已销毁" },
        });
        return;
      }
      this.sendToClient(socket, {
        type: "error",
        data: { message: "缺少 command 参数" },
      });
      return;
    }

    let ipcEvent: string | null = null;
    let commandName = "";
    switch (command) {
      case "toggle":
        ipcEvent = "playOrPause";
        commandName = "播放/暂停切换";
        break;
      case "play":
        ipcEvent = "play";
        commandName = "播放";
        break;
      case "pause":
        ipcEvent = "pause";
        commandName = "暂停";
        break;
      case "next":
        ipcEvent = "playNext";
        commandName = "下一曲";
        break;
      case "prev":
        ipcEvent = "playPrev";
        commandName = "上一曲";
        break;
      default: {
        const probe = await emitToTarget("main", "__probe__", []);
        if (!probe.ok) {
          this.sendToClient(socket, {
            type: "error",
            data: { message: "应用程序未找到或已销毁" },
          });
          return;
        }
        this.sendToClient(socket, {
          type: "error",
          data: { message: `未知的控制命令: ${command}` },
        });
        return;
      }
    }

    try {
      const result = await emitToTarget("main", ipcEvent, []);
      if (!result.ok) {
        this.sendToClient(socket, {
          type: "error",
          data: { message: "应用程序未找到或已销毁" },
        });
        return;
      }
      socketLog.log(`Control command executed: ${commandName} (${command})`);
      this.sendToClient(socket, {
        type: "control-response",
        data: {
          success: true,
          command,
          message: `${commandName}命令已执行`,
        },
      });
    } catch (error) {
      socketLog.error(`Error executing control command ${command}:`, error);
      this.sendToClient(socket, {
        type: "error",
        data: { message: `执行${commandName}命令失败` },
      });
    }
  }

  private sendWelcome(socket: WebSocket): void {
    if (!this.isRunning() || !socket) return;
    this.sendToClient(socket, {
      type: "welcome",
      data: {
        message: "欢迎连接到 SPlayer WebSocket 服务",
        timestamp: Date.now(),
      },
    });
  }
}
