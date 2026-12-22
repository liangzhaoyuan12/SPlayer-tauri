import type { VNodeChild } from "vue";
import { useSettingStore } from "@/stores";
import { usePlayerController } from "@/core/player/PlayerController";
import { useAudioManager } from "@/core/player/AudioManager";
import { isElectron, checkIsolationSupport } from "@/utils/env";
import { checkHostEngines, hasDesktopBridge, type HostToolStatus } from "@/utils/engineAvailability";
import { renderOption } from "@/utils/helper";
import { SettingConfig } from "@/types/settings";
import { AI_AUDIO_LEVELS } from "@/utils/meta";
import { openSongUnlockManager } from "@/utils/modal";
import { NTag, NTooltip, SelectOption } from "naive-ui";
import { uniqBy } from "lodash-es";

import { computed, ref, h, watch } from "vue";

type EngineOptionValue = "element" | "ffmpeg" | "mpv";

interface EngineSelectOption extends SelectOption {
  /** 可用状态文案（显示在下拉项右侧） */
  statusText?: string;
  /** 状态标签类型 */
  statusType?: "default" | "primary" | "info" | "success" | "warning" | "error";
  /** 不可用原因（禁用时的 Tooltip） */
  unavailableReason?: string;
  /** 宿主机工具路径与版本等详情（Tooltip 中展示） */
  detail?: string;
}

interface EngineState {
  available: boolean;
  statusText: string;
  statusType: "default" | "primary" | "info" | "success" | "warning" | "error";
  reason: string;
  hostText: string;
}

export const usePlaySettings = (): SettingConfig => {
  const settingStore = useSettingStore();
  const player = usePlayerController();

  // 宿主机 ffmpeg / mpv 检测状态（通过后端终端命令查询）
  const hostEngines = ref<{
    checked: boolean;
    loading: boolean;
    ffmpeg: HostToolStatus;
    mpv: HostToolStatus;
  }>({
    checked: false,
    loading: false,
    ffmpeg: { installed: false },
    mpv: { installed: false },
  });

  const isDesktopBridge = hasDesktopBridge();

  const shortVersion = (version?: string | null): string => {
    if (!version) return "";
    const trimmed = version.trim();
    const match = trimmed.match(/^(ffmpeg version \S+|mpv v?\S+)/i);
    if (match?.[1]) return match[1];
    return trimmed.split(/[\s(]/).slice(0, 3).join(" ");
  };

  const toolDetail = (tool: HostToolStatus): string => {
    if (!tool.installed) return "";
    const parts: string[] = [];
    if (tool.path) parts.push(tool.path);
    const version = shortVersion(tool.version);
    if (version) parts.push(version);
    return parts.join(" · ");
  };

  const refreshHostEngines = async () => {
    hostEngines.value.loading = true;
    const res = await checkHostEngines();
    hostEngines.value = {
      checked: true,
      loading: false,
      ffmpeg: res.ffmpeg,
      mpv: res.mpv,
    };
  };

  // 音频引擎数据
  const audioEngineData = {
    element: {
      label: "Web Audio",
      value: "element",
      tip: "浏览器原生播放引擎，稳定可靠占用低，但不支持部分音频格式",
    },
    ffmpeg: {
      label: "FFmpeg",
      value: "ffmpeg",
      tip: "FFmpeg 播放引擎，支持更多音频格式，但不支持部分功能，如倍速播放",
    },
    mpv: {
      label: "MPV",
      value: "mpv",
      tip: "MPV 播放引擎，支持更多格式与高采样率且原生输出至系统音频，但不支持均衡器和频谱等功能",
    },
  };

  // 引擎提示文案
  const engineTip = computed(() => {
    if (settingStore.playbackEngine === "mpv") {
      return audioEngineData.mpv?.tip;
    }
    return audioEngineData[settingStore.audioEngine as keyof typeof audioEngineData]?.tip;
  });

  const ffmpegState = computed<EngineState>(() => {
    const isolationOk = checkIsolationSupport();
    const hostInstalled = hostEngines.value.ffmpeg.installed;
    const detail = toolDetail(hostEngines.value.ffmpeg);

    if (!isDesktopBridge) {
      return isolationOk
        ? {
            available: true,
            statusText: "可用",
            statusType: "success",
            reason: "",
            hostText: "网页环境无法执行终端检测 ffmpeg",
          }
        : {
            available: false,
            statusText: "不可用",
            statusType: "warning",
            reason: "当前环境不支持 FFmpeg（需要跨源隔离与 SharedArrayBuffer）",
            hostText: "网页环境无法执行终端检测 ffmpeg，且当前不支持跨源隔离",
          };
    }

    if (hostEngines.value.loading || !hostEngines.value.checked) {
      return {
        available: false,
        statusText: "检测中",
        statusType: "info",
        reason: "正在通过终端检测宿主机是否安装 ffmpeg…",
        hostText: "正在检测宿主机 ffmpeg…",
      };
    }

    if (!hostInstalled) {
      return {
        available: false,
        statusText: "不可用",
        statusType: "warning",
        reason: "宿主机未检测到 ffmpeg，请先在终端安装 FFmpeg 并确保其在 PATH 中",
        hostText: "未检测到 ffmpeg",
      };
    }

    if (!isolationOk) {
      return {
        available: false,
        statusText: "不可用",
        statusType: "warning",
        reason: "当前环境不支持 FFmpeg（需要跨源隔离与 SharedArrayBuffer）",
        hostText: `检测到 ffmpeg${detail ? `（${detail}）` : ""}，但当前环境不支持跨源隔离`,
      };
    }

    return {
      available: true,
      statusText: "可用",
      statusType: "success",
      reason: "",
      hostText: `检测到 ffmpeg${detail ? `（${detail}）` : ""}`,
    };
  });

  const mpvState = computed<EngineState>(() => {
    const hostInstalled = hostEngines.value.mpv.installed;
    const detail = toolDetail(hostEngines.value.mpv);

    if (!isDesktopBridge) {
      return {
        available: false,
        statusText: "不可用",
        statusType: "warning",
        reason: "当前环境不支持 MPV 引擎（仅桌面端可用）",
        hostText: "网页环境无法执行终端检测 mpv",
      };
    }

    if (hostEngines.value.loading || !hostEngines.value.checked) {
      return {
        available: false,
        statusText: "检测中",
        statusType: "info",
        reason: "正在通过终端检测宿主机是否安装 mpv…",
        hostText: "正在检测宿主机 mpv…",
      };
    }

    if (!hostInstalled) {
      return {
        available: false,
        statusText: "不可用",
        statusType: "warning",
        reason: "宿主机未检测到 mpv，请先在终端安装 MPV 并确保其在 PATH 中",
        hostText: "未检测到 mpv",
      };
    }

    return {
      available: true,
      statusText: "可用",
      statusType: "success",
      reason: "",
      hostText: `检测到 mpv${detail ? `（${detail}）` : ""}`,
    };
  });

  // 引擎选项（根据宿主机检测与运行环境动态生成可用状态）
  const audioEngineOptions = computed<EngineSelectOption[]>(() => [
    {
      label: "Web Audio (默认)",
      value: "element",
      statusText: "可用",
      statusType: "success",
    },
    {
      label: "FFmpeg",
      value: "ffmpeg",
      disabled: !ffmpegState.value.available,
      statusText: ffmpegState.value.statusText,
      statusType: ffmpegState.value.statusType,
      unavailableReason: ffmpegState.value.reason,
    },
    {
      label: "MPV",
      value: "mpv",
      disabled: !mpvState.value.available,
      statusText: mpvState.value.statusText,
      statusType: mpvState.value.statusType,
      unavailableReason: mpvState.value.reason,
    },
  ]);

  // 音频引擎选项渲染函数 (处理可用状态标签与禁用状态的 Tooltip)
  const renderAudioEngineOption = ({
    node,
    option,
  }: {
    node: VNodeChild;
    option: SelectOption;
  }) => {
    const extra = option as EngineSelectOption;
    const content: VNodeChild = h(
      "div",
      {
        style:
          "display:flex;align-items:center;justify-content:space-between;gap:16px;width:100%;padding-right:4px;",
      },
      [
        h("span", { style: "display:inline-flex;align-items:center;min-width:0;" }, [node]),
        extra.statusText
          ? h(
              NTag,
              {
                size: "small",
                round: true,
                bordered: false,
                type: extra.statusType ?? (option.disabled ? "warning" : "success"),
              },
              { default: () => extra.statusText },
            )
          : null,
      ],
    );

    if (option.disabled) {
      return h(
        NTooltip,
        { placement: "left", keepAliveOnHover: false },
        {
          trigger: () => h("div", { style: "cursor: not-allowed; width: 100%;" }, [content]),
          default: () => extra.unavailableReason || "当前环境不支持该引擎",
        },
      );
    }
    return content;
  };

  // 当前选中的引擎值
  const audioEngineSelectValue = computed<"element" | "ffmpeg" | "mpv">(() =>
    settingStore.playbackEngine === "mpv" ? "mpv" : settingStore.audioEngine,
  );

  // 宿主机检测结果摘要（显示在设置项描述中）
  const hostCheckSummary = computed(() => {
    if (!isDesktopBridge) return "宿主机检测：当前为网页环境，无法通过终端检测 ffmpeg / mpv";
    if (hostEngines.value.loading || !hostEngines.value.checked) {
      return "宿主机检测中…";
    }
    return `宿主机检测：${ffmpegState.value.hostText}；${mpvState.value.hostText}`;
  });

  const hostCheckSummaryStyle = computed(() => {
    if (!isDesktopBridge) return "color: var(--n-warning-color);";
    if (hostEngines.value.loading || !hostEngines.value.checked) {
      return "color: var(--n-text-color-3);";
    }
    return hostEngines.value.ffmpeg.installed && hostEngines.value.mpv.installed
      ? "color: var(--n-success-color);"
      : "color: var(--n-warning-color);";
  });

  // 引擎设置项描述
  const engineDescription = () =>
    h("div", [
      h("span", null, engineTip.value),
      h("br"),
      h("span", { style: hostCheckSummaryStyle.value }, hostCheckSummary.value),
      h("br"),
      h("span", { style: "color: var(--n-text-color-3);" }, "切换播放引擎即时生效，无需重启应用；正在播放时会保持当前进度。"),
    ]);

  let isSwitchingEngine = false;

  // 处理引擎切换（热切换，无需重启）
  const handleAudioEngineSelect = async (value: EngineOptionValue) => {
    if (isSwitchingEngine) return;
    if (value === audioEngineSelectValue.value) return;

    if (value === "ffmpeg" && !ffmpegState.value.available) {
      window.$message.warning(ffmpegState.value.reason || "当前环境不支持 FFmpeg 引擎");
      void refreshHostEngines();
      return;
    }
    if (value === "mpv" && !mpvState.value.available) {
      window.$message.warning(mpvState.value.reason || "当前环境不支持 MPV 引擎");
      void refreshHostEngines();
      return;
    }

    const oldPlaybackEngine = settingStore.playbackEngine;
    const oldAudioEngine = settingStore.audioEngine;
    const targetPlaybackEngine: "web-audio" | "mpv" = value === "mpv" ? "mpv" : "web-audio";
    const targetAudioEngine: "element" | "ffmpeg" =
      value === "mpv" ? settingStore.audioEngine : value;

    const engineLabels: Record<EngineOptionValue, string> = {
      element: "Web Audio",
      ffmpeg: "FFmpeg",
      mpv: "MPV",
    };

    isSwitchingEngine = true;
    try {
      // 切换引擎类型时重置为目标引擎的默认设备，避免跨引擎设备 ID 不兼容
      if (targetPlaybackEngine !== oldPlaybackEngine) {
        settingStore.playDevice = targetPlaybackEngine === "mpv" ? "auto" : "default";
      }
      settingStore.playbackEngine = targetPlaybackEngine;
      settingStore.audioEngine = targetAudioEngine;

      const actualType = await useAudioManager().switchEngine(
        targetPlaybackEngine,
        targetAudioEngine,
      );
      // 同步实际生效的引擎（环境不支持时可能已回退）
      if (actualType === "mpv") {
        settingStore.playbackEngine = "mpv";
      } else if (actualType === "ffmpeg") {
        settingStore.playbackEngine = "web-audio";
        settingStore.audioEngine = "ffmpeg";
      } else {
        settingStore.playbackEngine = "web-audio";
        settingStore.audioEngine = "element";
      }
      window.$message.success(`已切换播放引擎为 ${engineLabels[actualType]}，无需重启`);
      if (isElectron) void getOutputDevices();
    } catch (error) {
      console.error("切换播放引擎失败:", error);
      settingStore.playbackEngine = oldPlaybackEngine;
      settingStore.audioEngine = oldAudioEngine;
      window.$message.error(`切换播放引擎失败: ${error}`);
    } finally {
      isSwitchingEngine = false;
    }
  };

  const outputDevices = ref<SelectOption[]>([]);

  // 获取全部输出设备
  const getOutputDevices = async () => {
    if (!isElectron) return; // 简单处理：非 Electron 环境暂不复杂处理

    // MPV 引擎：从主进程查询 mpv 设备列表
    if (settingStore.playbackEngine === "mpv") {
      if (hostEngines.value.checked && !hostEngines.value.mpv.installed) {
        outputDevices.value = [];
        return;
      }
      try {
        const result = await window.electron.ipcRenderer.invoke("mpv-get-audio-devices");
        if (result.success && result.devices) {
          outputDevices.value = result.devices.map(
            (device: { id: string; description: string }) => ({
              label: device.description,
              value: device.id,
            }),
          );

          // 验证已保存的设备是否在当前设备列表中
          const deviceIds = result.devices.map((d: { id: string }) => d.id);
          const savedValid =
            settingStore.playDevice &&
            settingStore.playDevice !== "default" &&
            deviceIds.includes(settingStore.playDevice);

          if (!savedValid) {
            const current = await window.electron.ipcRenderer.invoke(
              "mpv-get-current-audio-device",
            );
            if (current.success) {
              settingStore.playDevice = current.deviceId;
            } else {
              settingStore.playDevice = "auto";
            }
          }
        }
      } catch (e) {
        console.error("获取 MPV 音频设备失败:", e);
        if (!settingStore.playDevice) {
          settingStore.playDevice = "auto";
        }
      }
      return;
    }

    // WebAudio 引擎：使用浏览器设备列表
    try {
      const allDevices = await navigator.mediaDevices.enumerateDevices();
      const devices = uniqBy(
        allDevices.filter((device) => device.kind === "audiooutput" && device.deviceId),
        "groupId",
      );
      const outputData = devices.filter((device) => device.kind === "audiooutput");
      outputDevices.value = outputData.map((device) => ({
        label: device.label,
        value: device.deviceId,
      }));

      // 验证已保存的设备是否在当前设备列表中
      if (
        settingStore.playDevice &&
        !outputData.some((d) => d.deviceId === settingStore.playDevice)
      ) {
        settingStore.playDevice = "default";
      }
    } catch (e) {
      console.error("获取 WebAudio 设备失败", e);
    }
  };

  // 切换输出设备
  const playDeviceChange = async (deviceId: string) => {
    // 找到对应的 label 用于显示
    const option = outputDevices.value.find((d) => d.value === deviceId);
    const label = option?.label || deviceId;

    if (settingStore.playbackEngine === "mpv") {
      try {
        const result = await window.electron.ipcRenderer.invoke("mpv-set-audio-device", deviceId);
        if (result.success) {
          settingStore.playDevice = deviceId;
          window.$message.success(`已切换输出设备为 ${label}`);
        } else {
          window.$message.error(`切换输出设备失败: ${result.error}`);
        }
      } catch (e) {
        window.$message.error(`切换输出设备失败: ${e}`);
      }
      return;
    }

    try {
      await player.toggleOutputDevice(deviceId);
      settingStore.playDevice = deviceId;
      window.$message.success(`已切换输出设备为 ${label}`);
    } catch (e) {
      window.$message.error(`切换输出设备失败: ${e}`);
    }
  };
  // 监听播放引擎变化以刷新设备列表
  watch(
    () => settingStore.playbackEngine,
    () => {
      if (isElectron) getOutputDevices();
    },
  );

  const onActivate = () => {
    void refreshHostEngines();
    if (isElectron) void getOutputDevices();
  };

  // 音质数据
  const songLevelData: Record<string, { label: string; tip: string; value: string }> = {
    standard: { label: "标准音质", tip: "标准音质 128kbps", value: "standard" },
    higher: { label: "较高音质", tip: "较高音质 328kbps", value: "higher" },
    exhigh: { label: "极高 (HQ)", tip: "近CD品质的细节体验，最高320kbps", value: "exhigh" },
    lossless: { label: "无损 (SQ)", tip: "高保真无损音质，最高48kHz/16bit", value: "lossless" },
    hires: {
      label: "高解析度无损 (Hi-Res)",
      tip: "更饱满清晰的高解析度音质，最高192kHz/24bit",
      value: "hires",
    },
    jyeffect: {
      label: "高清臻音 (Spatial Audio)",
      tip: "声音听感增强，96kHz/24bit",
      value: "jyeffect",
    },
    jymaster: { label: "超清母带 (Master)", tip: "还原音频细节，192kHz/24bit", value: "jymaster" },
    sky: {
      label: "沉浸环绕声 (Surround Audio)",
      tip: "沉浸式空间环绕音感，最高5.1声道",
      value: "sky",
    },
    vivid: {
      label: "臻音全景声 (Audio Vivid)",
      tip: "极致沉浸三维空间音频，最高7.1.4声道",
      value: "vivid",
    },
    dolby: {
      label: "杜比全景声 (Dolby Atmos)",
      tip: "杜比全景声音乐，沉浸式聆听体验",
      value: "dolby",
    },
  };

  // 动态计算音质选项
  const songLevelOptions = computed(() => {
    const options = Object.values(songLevelData);

    if (settingStore.disableAiAudio) {
      return options.filter((option) => {
        if (option.value === "dolby") return true;
        // 正确的类型转换或检查
        return !AI_AUDIO_LEVELS.includes(option.value);
      });
    }
    return options;
  });

  // 监听 Fuck AI Mode，重置不合法音质
  watch(
    () => settingStore.disableAiAudio,
    (val) => {
      if (!val) return;
      // 正确的类型检查
      if (AI_AUDIO_LEVELS.includes(settingStore.songLevel)) {
        settingStore.songLevel = "hires";
      }
    },
  );

  return {
    onActivate,
    groups: [
      {
        title: "播放控制",
        items: [
          {
            key: "autoPlay",
            label: "自动播放",
            type: "switch",
            description: "启动软件时是否自动播放",
            show: isElectron,
            value: computed({
              get: () => settingStore.autoPlay,
              set: (v) => (settingStore.autoPlay = v),
            }),
            disabled: !isElectron,
          },
          {
            key: "useNextPrefetch",
            label: "下一首歌曲预载",
            type: "switch",
            description: "提前预加载下一首歌曲的播放地址，提升切换速度",
            value: computed({
              get: () => settingStore.useNextPrefetch,
              set: (v) => (settingStore.useNextPrefetch = v),
            }),
          },
          {
            key: "memoryLastSeek",
            label: "记忆上次播放位置",
            type: "switch",
            description: "程序启动时恢复上次播放位置",
            value: computed({
              get: () => settingStore.memoryLastSeek,
              set: (v) => (settingStore.memoryLastSeek = v),
            }),
          },
          {
            key: "preventSleep",
            label: "阻止系统息屏",
            type: "switch",
            description: "是否在播放界面阻止系统息屏",
            value: computed({
              get: () => settingStore.preventSleep,
              set: (v) => (settingStore.preventSleep = v),
            }),
          },
          {
            key: "progressTooltipShow",
            label: "显示进度条悬浮信息",
            type: "switch",
            value: computed({
              get: () => settingStore.progressTooltipShow,
              set: (v) => (settingStore.progressTooltipShow = v),
            }),
            children: [
              {
                key: "progressLyricShow",
                label: "进度条悬浮时显示歌词",
                type: "switch",
                value: computed({
                  get: () => settingStore.progressLyricShow,
                  set: (v) => (settingStore.progressLyricShow = v),
                }),
              },
            ],
          },
          {
            key: "progressAdjustLyric",
            label: "进度调节吸附最近歌词",
            type: "switch",
            description: "进度调节时从当前时间最近一句歌词开始播放",
            value: computed({
              get: () => settingStore.progressAdjustLyric,
              set: (v) => (settingStore.progressAdjustLyric = v),
            }),
          },
          {
            key: "songVolumeFade",
            label: "音乐渐入渐出",
            type: "switch",
            value: computed({
              get: () => settingStore.songVolumeFade,
              set: (v) => (settingStore.songVolumeFade = v),
            }),
            children: [
              {
                key: "songVolumeFadeTime",
                label: "渐入渐出时长",
                type: "input-number",
                description: "单位 ms，最小 200，最大 2000",
                min: 200,
                max: 2000,
                suffix: "ms",
                value: computed({
                  get: () => settingStore.songVolumeFadeTime,
                  set: (v) => (settingStore.songVolumeFadeTime = v),
                }),
              },
            ],
          },
          {
            key: "enableAutomix",
            label: "启用自动混音",
            type: "switch",
            tags: [{ text: "Beta", type: "warning" }],
            description: computed(() =>
              settingStore.playbackEngine === "web-audio"
                ? "是否启用自动混音功能"
                : "自动混音功能仅在使用 Web Audio 引擎时可用",
            ),
            value: computed({
              get: () => settingStore.enableAutomix,
              set: (v) => {
                if (v) {
                  window.$dialog.warning({
                    title: "启用自动混音 (Beta)",
                    content:
                      "可能出现兼容性问题，该功能在早期测试，遇到问题请反馈issue，不保证可以及时处理。效果可能因为歌曲而异，保守策略。",
                    positiveText: "开启",
                    negativeText: "取消",
                    onPositiveClick: () => {
                      settingStore.enableAutomix = true;
                    },
                  });
                } else {
                  settingStore.enableAutomix = v;
                }
              },
            }),
            disabled: computed(() => settingStore.playbackEngine !== "web-audio"),
            children: [
              {
                key: "automixMaxAnalyzeTime",
                label: "最大分析时间",
                type: "input-number",
                description: "单位秒，越长越精准但更耗时 (建议 60s)",
                min: 5,
                max: 300,
                suffix: "s",
                value: computed({
                  get: () => settingStore.automixMaxAnalyzeTime,
                  set: (v) => (settingStore.automixMaxAnalyzeTime = v),
                }),
              },
            ],
          },
        ],
      },
      {
        title: "音频设置",
        items: [
          {
            key: "songLevel",
            label: "在线歌曲音质",
            type: "select",
            description: () => songLevelData[settingStore.songLevel]?.tip,
            options: songLevelOptions,
            componentProps: {
              renderOption,
            },
            value: computed({
              get: () => settingStore.songLevel,
              set: (v) => (settingStore.songLevel = v),
            }),
          },
          {
            key: "disableAiAudio",
            label: "Fuck AI Mode",
            type: "switch",
            description:
              "开启后将隐藏部分 AI 增强音质选项（如超清母带、沉浸环绕声等），但会保留杜比全景声",
            value: computed({
              get: () => settingStore.disableAiAudio,
              set: (v) => (settingStore.disableAiAudio = v),
            }),
          },
          {
            key: "disableDjMode",
            label: "Fuck DJ Mode",
            type: "switch",
            description: "歌曲名字带有 DJ 抖音 0.9 0.8 网红 车载 热歌 慢摇 自动跳过",
            value: computed({
              get: () => settingStore.disableDjMode,
              set: (v) => (settingStore.disableDjMode = v),
            }),
          },
          {
            key: "uncensorMaskedProfanity",
            label: "Fuck *** Mode",
            type: "switch",
            description: "把歌词里的 f**k 等屏蔽词还原为原词",
            value: computed({
              get: () => settingStore.uncensorMaskedProfanity,
              set: (v) => (settingStore.uncensorMaskedProfanity = v),
            }),
          },
          {
            key: "audioEngine",
            label: "音频处理引擎",
            type: "select",
            tags: [{ text: "Beta", type: "warning" }],
            description: engineDescription,
            options: audioEngineOptions,
            componentProps: {
              renderOption: renderAudioEngineOption,
            },
            value: computed({
              get: () => audioEngineSelectValue.value,
              set: (v) => handleAudioEngineSelect(v),
            }),
          },
          {
            key: "audioLatencyHint",
            label: "Web Audio 延迟策略",
            type: "select",
            tags: [{ text: "Beta", type: "warning" }],
            description:
              "调整 Web Audio 的延迟策略，修改后需重启。<br>" +
              "“低延迟模式（interactive）”延迟更低但可能不稳定；<br>" +
              "“高效能模式（playback）”延迟偏高但播放更稳定。<br>" +
              "已针对“高效能模式（playback）”补偿了音频输出延迟，理论上不会造成歌词与音频不同步的问题。",
            options: [
              { label: "低延迟模式（interactive）", value: "interactive" },
              { label: "高效能模式（playback）", value: "playback" },
            ],
            value: computed({
              get: () => settingStore.audioLatencyHint,
              set: (v) => {
                window.$dialog.warning({
                  title: "更改延迟策略",
                  content: "此操作需要重启应用才能生效，是否立即重启？",
                  positiveText: "重启",
                  negativeText: "取消",
                  onPositiveClick: () => {
                    settingStore.audioLatencyHint = v;
                    if (isElectron) {
                      window.electron.ipcRenderer.send("win-restart");
                    } else {
                      window.location.reload();
                    }
                  },
                });
              },
            }),
            show: computed(
              () =>
                settingStore.playbackEngine === "web-audio" &&
                settingStore.audioEngine === "element",
            ),
          },
          {
            key: "audioDelayCompensation",
            label: "音频与歌词同步补偿",
            type: "input-number",
            description:
              "手动补偿音频与歌词进度延迟。<br>正值歌词变快，负值歌词进度变慢。<br>适用于移动端等自动延迟检测不准的设备。",
            tags: [{ text: "Beta", type: "warning" }],
            show: computed(() => settingStore.audioLatencyHint === "playback"),
            min: -1000,
            max: 1000,
            step: 10,
            suffix: "ms",
            value: computed({
              get: () => settingStore.audioDelayCompensation,
              set: (v) => (settingStore.audioDelayCompensation = v ?? 0),
            }),
            defaultValue: 0,
          },
          {
            key: "playSongDemo",
            label: "播放试听",
            type: "switch",
            description: "是否在非会员状态下播放试听歌曲",
            show: !isElectron,
            value: computed({
              get: () => settingStore.playSongDemo,
              set: (v) => (settingStore.playSongDemo = v),
            }),
          },
          {
            key: "playDevice",
            label: "音频输出设备",
            type: "select",
            show: isElectron,
            description: (() => {
              return () => {
                if (settingStore.audioEngine === "ffmpeg") return "FFmpeg 引擎不支持切换输出设备";
                if (settingStore.playbackEngine === "mpv")
                  return '如不知怎么选择，请选择 "Autoselect" 或者 "Default" 设备，选错可能导致无声，或处于锁死状态，重新选择 "Autoselect" 后切歌即可解决';
                return "新增或移除音频设备后请重新打开设置";
              };
            })(),
            options: outputDevices,
            componentProps: {
              renderOption,
            },
            disabled: computed(
              () => settingStore.playbackEngine !== "mpv" && settingStore.audioEngine === "ffmpeg",
            ),
            value: computed({
              get: () => settingStore.playDevice,
              set: (v) => playDeviceChange(v),
            }),
          },
          {
            key: "enableReplayGain",
            label: "音量平衡",
            type: "switch",
            description:
              "平衡不同音频内容之间的音量大小（需要本地歌曲标签中有 replayGain 数据才会生效）",
            value: computed({
              get: () => settingStore.enableReplayGain,
              set: (v) => (settingStore.enableReplayGain = v),
            }),
            children: [
              {
                key: "replayGainMode",
                label: "平衡模式",
                type: "select",
                description: "选择音量平衡的计算基准",
                options: [
                  { label: "单曲 (Track)", value: "track" },
                  { label: "专辑 (Album)", value: "album" },
                ],
                value: computed({
                  get: () => settingStore.replayGainMode,
                  set: (v) => (settingStore.replayGainMode = v),
                }),
              },
            ],
          },
        ],
      },
      {
        title: "音乐解锁",
        tags: [{ text: "Beta", type: "warning" }],
        show: isElectron,
        items: [
          {
            key: "useSongUnlock",
            label: "音乐解锁",
            type: "switch",
            description: "在无法正常播放时进行替换，可能会与原曲不符",
            value: computed({
              get: () => settingStore.useSongUnlock,
              set: (v) => (settingStore.useSongUnlock = v),
            }),
          },
          {
            key: "songUnlockConfig",
            label: "音源配置",
            type: "button",
            description: "配置歌曲解锁的音源顺序或是否启用",
            buttonLabel: "配置",
            action: openSongUnlockManager,
            disabled: computed(() => !settingStore.useSongUnlock),
          },
        ],
      },
    ],
  };
};
