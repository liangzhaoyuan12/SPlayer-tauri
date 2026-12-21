import { FastifyInstance } from "fastify";
import { appVersion, appName } from "../config";
import { emitToTarget, getTrackInfo } from "../bridge";

const mainWindowAlive = async (): Promise<boolean> => {
  const res = await emitToTarget("main", "__probe__", []);
  return !!res?.ok;
};

export const initControlAPI = async (fastify: FastifyInstance) => {
  await fastify.register(
    async (fastify) => {
      const sendControl = async (
        command: string,
        okMessage: string,
        failMessage: string,
        reply: any,
      ) => {
        try {
          if (!(await mainWindowAlive())) {
            return reply.code(500).send({ code: 500, message: "主窗口未找到", data: null });
          }
          const result = await emitToTarget("main", command, []);
          if (!result.ok) {
            return reply.code(500).send({ code: 500, message: "主窗口未找到", data: null });
          }
          return reply.send({ code: 200, message: okMessage, data: null });
        } catch (error) {
          return reply.code(500).send({ code: 500, message: failMessage, data: error });
        }
      };

      fastify.get("/play", (_request, reply) =>
        sendControl("play", "播放命令已发送", "播放失败", reply),
      );
      fastify.get("/pause", (_request, reply) =>
        sendControl("pause", "暂停命令已发送", "暂停失败", reply),
      );
      fastify.get("/toggle", (_request, reply) =>
        sendControl("playOrPause", "播放/暂停切换命令已发送", "播放/暂停切换失败", reply),
      );
      fastify.get("/next", (_request, reply) =>
        sendControl("playNext", "下一曲命令已发送", "下一曲失败", reply),
      );
      fastify.get("/prev", (_request, reply) =>
        sendControl("playPrev", "上一曲命令已发送", "上一曲失败", reply),
      );

      fastify.get("/status", async (_request, reply) => {
        try {
          if (!(await mainWindowAlive())) {
            return reply.code(500).send({
              code: 500,
              message: "主窗口未找到",
              data: null,
            });
          }
          const environment = {
            platform: process.platform,
            arch: process.arch,
            nodeVersion: process.versions.node,
            electronVersion: "",
            chromeVersion: "",
            v8Version: process.versions.v8,
          };
          return reply.send({
            code: 200,
            message: "获取状态成功",
            data: {
              version: { app: appVersion, name: appName },
              environment,
              connected: true,
              window: "available",
            },
          });
        } catch (error) {
          return reply.code(500).send({
            code: 500,
            message: "获取状态失败",
            data: error,
          });
        }
      });

      fastify.get("/song-info", async (_request, reply) => {
        try {
          const res = await getTrackInfo();
          if (!res.ok) {
            return reply.code(500).send({
              code: 500,
              message: "获取当前播放信息失败",
              data: res.error ?? "主窗口未找到",
            });
          }
          return reply.send({
            code: 200,
            message: "获取当前播放信息成功",
            data: res.data,
          });
        } catch (error) {
          return reply.code(500).send({
            code: 500,
            message: "获取当前播放信息失败",
            data: error instanceof Error ? error.message : error,
          });
        }
      });
    },
    { prefix: "/control" },
  );
};
