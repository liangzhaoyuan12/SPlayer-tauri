export const HTTP_PORT = 25884;
export const SERVER_HOST = "127.0.0.1";
export const WS_PORT_DEFAULT = 25885;
export const appVersion = "3.1.1";
export const appName = "SPlayer";
export const defaultAMLLDbServer = "https://amlldb.bikonoo.com/ncm-lyrics/%s.ttml";

export const parseArgs = (argv: string[]) => {
  const args: Record<string, string | boolean> = {};
  for (let i = 0; i < argv.length; i++) {
    const item = argv[i];
    if (!item.startsWith("--")) continue;
    const eq = item.indexOf("=");
    if (eq !== -1) {
      args[item.slice(2, eq)] = item.slice(eq + 1);
    } else {
      const next = argv[i + 1];
      if (next && !next.startsWith("--")) {
        args[item.slice(2)] = next;
        i++;
      } else {
        args[item.slice(2)] = true;
      }
    }
  }
  return args;
};
