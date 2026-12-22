export type HostEngineName = "ffmpeg" | "mpv";

export interface HostToolStatus {
  /** 宿主机 PATH 中是否存在该程序 */
  installed: boolean;
  /** 程序路径 */
  path?: string | null;
  /** 版本号首行 */
  version?: string | null;
}

export interface HostEnginesResult {
  ffmpeg: HostToolStatus;
  mpv: HostToolStatus;
  platform?: string;
}

/** 是否存在 Tauri / Electron 提供的原生 IPC 桥接 */
export const hasDesktopBridge = (): boolean => {
  return typeof window !== "undefined" && !!window?.electron?.ipcRenderer;
};

/** 通过后端终端命令检测宿主机是否安装 ffmpeg / mpv */
export const checkHostEngines = async (): Promise<HostEnginesResult> => {
  if (!hasDesktopBridge()) {
    return {
      ffmpeg: { installed: false },
      mpv: { installed: false },
      platform: "web",
    };
  }

  try {
    const res = await window.electron.ipcRenderer.invoke("check-audio-engines");
    const normalize = (tool: unknown): HostToolStatus => {
      const obj = (tool ?? {}) as Partial<HostToolStatus>;
      return {
        installed: obj.installed === true,
        path: obj.path ?? null,
        version: obj.version ?? null,
      };
    };
    return {
      ffmpeg: normalize(res?.ffmpeg),
      mpv: normalize(res?.mpv),
      platform: typeof res?.platform === "string" ? res.platform : undefined,
    };
  } catch (error) {
    console.warn("[EngineAvailability] 宿主机引擎检测失败:", error);
    return {
      ffmpeg: { installed: false },
      mpv: { installed: false },
    };
  }
};
