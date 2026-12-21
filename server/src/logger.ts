type Level = "log" | "info" | "warn" | "error" | "debug";

const write = (level: Level, scope: string, args: unknown[]) => {
  const time = new Date().toISOString();
  const msg = args
    .map((a) => {
      if (a instanceof Error) return a.stack || a.message;
      if (typeof a === "object") {
        try {
          return JSON.stringify(a);
        } catch {
          return String(a);
        }
      }
      return String(a);
    })
    .join(" ");
  const line = `[${time}] [${scope}] [${level.toUpperCase()}] ${msg}`;
  if (level === "error") console.error(line);
  else if (level === "warn") console.warn(line);
  else console.log(line);
};

export const createLogger = (scope: string) => ({
  log: (...args: unknown[]) => write("log", scope, args),
  info: (...args: unknown[]) => write("info", scope, args),
  warn: (...args: unknown[]) => write("warn", scope, args),
  error: (...args: unknown[]) => write("error", scope, args),
  debug: (...args: unknown[]) => write("debug", scope, args),
});

export const serverLog = createLogger("server");
export const ipcLog = createLogger("ipc");
export const socketLog = createLogger("socket");
