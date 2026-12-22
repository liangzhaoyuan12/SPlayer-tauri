import { useSettingStore } from "@/stores";
import { checkHostEngines, hasDesktopBridge } from "@/utils/engineAvailability";
import { checkIsolationSupport } from "@/utils/env";
import { ref } from "vue";
import { TypedEventTarget } from "@/utils/TypedEventTarget";
import { AudioElementPlayer } from "../audio-player/AudioElementPlayer";
import { AUDIO_EVENTS, type AudioEventMap } from "../audio-player/BaseAudioPlayer";
import { FFmpegAudioPlayer } from "../audio-player/ffmpeg-engine/FFmpegAudioPlayer";
import type {
  EngineCapabilities,
  FadeCurve,
  IPlaybackEngine,
  PauseOptions,
  PlayOptions,
} from "../audio-player/IPlaybackEngine";
import { MpvPlayer } from "../audio-player/MpvPlayer";
import { getSharedAudioContext } from "../automix/SharedAudioContext";

export type PlaybackEngineType = "web-audio" | "mpv";
export type AudioEngineType = "element" | "ffmpeg";
export type ActiveEngineType = AudioEngineType | "mpv";

/**
 * 音频管理器
 * 统一的音频播放接口，根据设置选择播放引擎
 */
class AudioManager extends TypedEventTarget<AudioEventMap> implements IPlaybackEngine {
  /** 当前活动的播放引擎 */
  private engine: IPlaybackEngine;
  /** 待切换的播放引擎 (Crossfade 期间) */
  private pendingEngine: IPlaybackEngine | null = null;
  /** 切换引擎的定时器 */
  private pendingSwitchTimer: ReturnType<typeof setTimeout> | null = null;
  /** 用于清理当前引擎的事件监听器 */
  private cleanupListeners: (() => void) | null = null;
  /** 是否正在进行 Crossfade (避免事件干扰) */
  private isCrossfading: boolean = false;

  /** 主音量 (用于 Crossfade 初始化) */
  private _masterVolume: number = 1.0;
  /** ReplayGain 增益 (用于切换引擎后恢复) */
  private _replayGain: number = 1.0;
  /** 当前播放源 (用于切换引擎后恢复当前歌曲) */
  private _currentSource: string | null = null;

  /** 当前引擎类型：element | ffmpeg | mpv */
  private _engineType: ActiveEngineType;
  /** 引擎切换队列，避免并发切换导致状态错乱 */
  private switchQueue: Promise<void> = Promise.resolve();
  /** 引擎版本号，用于让依赖引擎能力的 Vue 计算属性保持响应式 */
  private engineVersion = ref(0);

  /** 当前引擎类型 */
  public get engineType(): ActiveEngineType {
    void this.engineVersion.value;
    return this._engineType;
  }

  /** 引擎能力描述 */
  public get capabilities(): EngineCapabilities {
    void this.engineVersion.value;
    return this.engine.capabilities;
  }

  constructor(playbackEngine: PlaybackEngineType, audioEngine: AudioEngineType) {
    super();

    this._engineType = this.resolveEngineType(playbackEngine, audioEngine);
    this.engine = this.createEngine(this._engineType);
    this.bindEngineEvents();
    this.verifyHostAvailability();
  }

  /** 根据设置解析实际可用的引擎类型 */
  private resolveEngineType(
    playbackEngine: PlaybackEngineType,
    audioEngine: AudioEngineType,
  ): ActiveEngineType {
    if (playbackEngine === "mpv") {
      if (hasDesktopBridge()) return "mpv";
      console.warn("[AudioManager] 当前环境不支持 MPV 引擎，回退到 Web Audio");
      return "element";
    }
    if (audioEngine === "ffmpeg") {
      if (checkIsolationSupport()) return "ffmpeg";
      console.warn("[AudioManager] 环境未隔离，从 FFmpeg 回退到 Web Audio");
    }
    return "element";
  }

  /** 创建指定类型的播放引擎实例（不负责初始化） */
  private createEngine(type: ActiveEngineType): IPlaybackEngine {
    switch (type) {
      case "mpv":
        return new MpvPlayer();
      case "ffmpeg":
        return new FFmpegAudioPlayer();
      default:
        return new AudioElementPlayer();
    }
  }

  /** 启动时检测宿主机工具是否仍存在，若已卸载则自动回退到 Web Audio */
  private async verifyHostAvailability() {
    if (this._engineType === "element" || !hasDesktopBridge()) return;
    const checkingType = this._engineType;
    const result = await checkHostEngines();
    // 检测期间用户可能已手动切换引擎
    if (this._engineType !== checkingType) return;

    const missing =
      (checkingType === "mpv" && !result.mpv.installed) ||
      (checkingType === "ffmpeg" && !result.ffmpeg.installed);
    if (!missing) return;

    const toolName = checkingType === "mpv" ? "MPV" : "FFmpeg";
    console.warn(`[AudioManager] 宿主机未检测到 ${toolName}，回退到 Web Audio 引擎`);
    const settingStore = useSettingStore();
    settingStore.playbackEngine = "web-audio";
    settingStore.audioEngine = "element";
    await this.switchEngine("web-audio", "element");
    window.$message?.warning(`宿主机未检测到 ${toolName}，已回退至 Web Audio 引擎`);
  }

  /**
   * 热切换播放引擎（无需重启应用）
   * 会保留当前播放源、进度、播放/暂停状态、音量、倍速、ReplayGain 与均衡器设置
   * 多次连续切换会按调用顺序串行执行
   * @returns 实际切换到的引擎类型
   */
  public switchEngine(
    playbackEngine: PlaybackEngineType,
    audioEngine: AudioEngineType,
  ): Promise<ActiveEngineType> {
    const task = this.switchQueue.then(() => this.performSwitchEngine(playbackEngine, audioEngine));
    this.switchQueue = task.then(
      () => undefined,
      () => undefined,
    );
    return task;
  }

  private async performSwitchEngine(
    playbackEngine: PlaybackEngineType,
    audioEngine: AudioEngineType,
  ): Promise<ActiveEngineType> {
    const targetType = this.resolveEngineType(playbackEngine, audioEngine);
    if (targetType === this._engineType && this.engine) {
      return this._engineType;
    }

    const oldEngine = this.engine;
    const oldSource = this._currentSource;
    const wasPaused = oldEngine.paused;
    const rawPosition = oldEngine.currentTime;
    const position = Number.isFinite(rawPosition) ? Math.max(0, rawPosition) : 0;
    const oldRate = oldEngine.getRate();
    const oldFilterGains = oldEngine.getFilterGains?.() ?? [];

    this.clearPendingSwitch();
    if (this.cleanupListeners) {
      this.cleanupListeners();
      this.cleanupListeners = null;
    }
    try {
      oldEngine.stop();
    } catch (e) {
      console.warn("[AudioManager] 停止旧引擎失败:", e);
    }
    try {
      oldEngine.destroy();
    } catch (e) {
      console.warn("[AudioManager] 销毁旧引擎失败:", e);
    }

    // 创建并绑定新引擎
    const newEngine = this.createEngine(targetType);
    this.engine = newEngine;
    this._engineType = targetType;
    this.engineVersion.value++;
    this.bindEngineEvents();
    newEngine.init();

    // 恢复音量、倍速、ReplayGain 与均衡器
    newEngine.setVolume(this._masterVolume);
    if (newEngine.capabilities.supportsRate) {
      newEngine.setRate(oldRate);
    }
    newEngine.setReplayGain?.(this._replayGain);
    if (newEngine.capabilities.supportsEqualizer && oldFilterGains.length > 0) {
      oldFilterGains.forEach((gain, index) => {
        if (gain !== 0) newEngine.setFilterGain?.(index, gain);
      });
    }

    // 恢复输出设备
    const settingStore = useSettingStore();
    if (
      newEngine.capabilities.supportsSinkId &&
      settingStore.playDevice &&
      settingStore.playDevice !== "default"
    ) {
      try {
        await newEngine.setSinkId(settingStore.playDevice);
      } catch (e) {
        console.warn("[AudioManager] 切换引擎后恢复输出设备失败:", e);
      }
    }

    // 恢复当前歌曲
    if (oldSource) {
      try {
        await newEngine.play(oldSource, {
          autoPlay: !wasPaused,
          seek: position > 0 ? position : undefined,
        });
      } catch (e) {
        console.error("[AudioManager] 切换引擎后恢复播放失败:", e);
        window.$message?.warning("播放引擎已切换，但当前歌曲恢复播放失败");
      }
    }

    console.log(`[AudioManager] 已热切换播放引擎: ${this._engineType}`);
    return this._engineType;
  }

  /**
   * 绑定引擎事件，转发到 AudioManager
   */
  private bindEngineEvents() {
    if (this.cleanupListeners) {
      this.cleanupListeners();
    }

    const boundEngine = this.engine;
    const events = Object.values(AUDIO_EVENTS);
    const handlers: Map<string, EventListener> = new Map();

    events.forEach((eventType) => {
      const handler = (e: Event) => {
        // [修复] Crossfade 期间屏蔽旧引擎的 pause/ended/error 事件，防止状态误判
        if (
          this.isCrossfading &&
          (eventType === "pause" || eventType === "ended" || eventType === "error")
        ) {
          // 如果是 ended，可能需要特别处理？不，crossfade 期间旧引擎结束是正常的
          // 如果是 error，也应该由新引擎接管，或者通过 promise 抛出
          return;
        }

        const detail = (e as CustomEvent).detail;
        this.dispatch(eventType, detail);
      };
      handlers.set(eventType, handler);
      boundEngine.addEventListener(eventType, handler);
    });

    this.cleanupListeners = () => {
      handlers.forEach((handler, eventType) => {
        boundEngine.removeEventListener(eventType, handler);
      });
    };
  }

  /**
   * 初始化
   */
  public init(): void {
    this.engine.init();
  }

  /**
   * 销毁引擎
   */
  public destroy(): void {
    this.clearPendingSwitch();
    if (this.cleanupListeners) {
      this.cleanupListeners();
      this.cleanupListeners = null;
    }
    this._currentSource = null;
    this.engine.destroy();
  }

  /**
   * 加载并播放音频
   */
  public async play(url?: string, options?: PlayOptions): Promise<void> {
    if (url) {
      this._currentSource = url;
    }
    await this.engine.play(url, options);
  }

  /**
   * 交叉淡入淡出到下一首
   * @param url 下一首歌曲 URL
   * @param options 配置
   */
  public async crossfadeTo(
    url: string,
    options: {
      duration: number;
      seek?: number;
      autoPlay?: boolean;
      uiSwitchDelay?: number;
      onSwitch?: () => void;
      mixType?: "default" | "bassSwap";
      rate?: number;
      replayGain?: number;
      fadeCurve?: FadeCurve;
    },
  ): Promise<void> {
    // MPV 不支持 Web Audio API 级别的 Crossfade，回退到普通播放
    if (this.engineType === "mpv") {
      this.stop();
      if (options.onSwitch) options.onSwitch();
      await this.play(url, {
        autoPlay: options.autoPlay ?? true,
        seek: options.seek,
        fadeIn: true,
        fadeDuration: options.duration,
      });
      return;
    }
    console.log(
      `🔀 [AudioManager] Starting Crossfade (duration: ${options.duration}s, type: ${options.mixType})`,
    );
    // 清理之前的 pending
    this.clearPendingSwitch();
    this.isCrossfading = true;
    // 创建新引擎 (保持同类型)
    let newEngine: IPlaybackEngine;
    if (this.engineType === "ffmpeg") {
      newEngine = new FFmpegAudioPlayer();
    } else {
      newEngine = new AudioElementPlayer();
    }
    newEngine.init();
    this.pendingEngine = newEngine;
    // 预设状态
    newEngine.setVolume(0);
    if (this.engine.capabilities.supportsRate) {
      // 优先使用传入的速率
      const targetRate = options.rate ?? this.getRate();
      newEngine.setRate(targetRate);
    }
    // 将回放增益应用于新引擎
    if (options.replayGain !== undefined) {
      newEngine.setReplayGain?.(options.replayGain);
    }
    // 低频互换滤波设置
    if (options.mixType === "bassSwap") {
      this.engine.setHighPassQ?.(1.0);
      newEngine.setHighPassQ?.(1.0);
      newEngine.setHighPassFilter?.(400, 0);
    }
    const fadeCurve = options.fadeCurve ?? "equalPower";
    // 启动新引擎
    await newEngine.play(url, {
      autoPlay: true,
      seek: options.seek,
      fadeIn: false,
    });
    // 新引擎逐渐增加音量
    if (newEngine.rampVolumeTo) {
      newEngine.rampVolumeTo(this._masterVolume, options.duration, fadeCurve);
    } else {
      newEngine.setVolume(this._masterVolume);
    }
    if (options.mixType === "bassSwap") {
      // 针对 DJ 风格的互换低频滤镜：首先计算过滤转换的中间点与释放点
      const mid = options.duration * 0.5;
      // 混音衰减预留，不超过0.6s
      const release = Math.min(0.6, options.duration * 0.25);
      const t0 = getSharedAudioContext().currentTime + 0.02;
      const tMid = t0 + mid;
      const tReleaseEnd = tMid + release;
      const tEnd = t0 + options.duration;
      const bypassFreq = 10;
      // 对于待退出的旧引擎，逐渐增加高通滤波，切除其低频 (让出低音空间)
      if (this.engine.setHighPassFilterAt && this.engine.rampHighPassFilterToAt) {
        this.engine.setHighPassFilterAt(bypassFreq, t0);
        this.engine.rampHighPassFilterToAt(400, tMid);
      } else {
        this.engine.setHighPassFilter?.(400, mid);
      }
      // 对于待进入的新引擎，最初先切除低频，然后在淡入达到一半时迅速恢复其低频 (Bass Swap的Drop听感)
      if (newEngine.setHighPassFilterAt && newEngine.rampHighPassFilterToAt) {
        newEngine.setHighPassFilterAt(400, t0);
        newEngine.setHighPassFilterAt(400, tMid);
        newEngine.rampHighPassFilterToAt(bypassFreq, tReleaseEnd);
        newEngine.setHighPassFilterAt(bypassFreq, tEnd + 0.05);
      }
      // 设置高通滤波的Q值，0.707是最佳的
      if (newEngine.setHighPassQAt) {
        newEngine.setHighPassQAt(0.707, tEnd + 0.05);
      } else {
        newEngine.setHighPassQ?.(0.707);
      }
    }
    // 旧引擎淡出并保持上下文运行
    const oldEngine = this.engine;
    oldEngine.pause({
      fadeOut: true,
      fadeDuration: options.duration,
      fadeCurve,
      keepContextRunning: true,
    });
    const commitSwitch = () => {
      console.log("🔀 [AudioManager] Committing Crossfade Switch");
      if (this.cleanupListeners) {
        this.cleanupListeners();
        this.cleanupListeners = null;
      }

      this.engine = newEngine;
      this._currentSource = url;
      this.pendingEngine = null; // Cleared from pending, now active
      this.isCrossfading = false;
      this.bindEngineEvents();
      // 触发 UI 切换回调
      try {
        options.onSwitch?.();
      } catch (e) {
        console.error("🔀 [AudioManager] onSwitch callback failed:", e);
      }
      // 触发一次 update 事件以刷新 UI 进度和播放状态
      this.dispatch(AUDIO_EVENTS.TIME_UPDATE, undefined);
      this.dispatch(AUDIO_EVENTS.PLAY, undefined);
      if (options.mixType !== "bassSwap") {
        this.engine.setHighPassFilter?.(0, 0);
      }
    };
    const switchDelay = options.uiSwitchDelay ?? 0;
    if (switchDelay > 0) {
      this.pendingSwitchTimer = setTimeout(() => {
        this.pendingSwitchTimer = null;
        commitSwitch();
      }, switchDelay * 1000);
    } else {
      commitSwitch();
    }
    // 销毁旧引擎
    setTimeout(() => oldEngine.destroy(), options.duration * 1000 + 1000);
  }

  /**
   * 恢复播放
   */
  public async resume(options?: { fadeIn?: boolean; fadeDuration?: number }): Promise<void> {
    await this.engine.resume(options);
  }

  /**
   * 暂停音频
   */
  public pause(options?: PauseOptions): void {
    this.engine.pause(options);
  }

  /**
   * 停止播放并将时间重置为 0
   */
  public stop(): void {
    this.clearPendingSwitch();
    this._currentSource = null;
    this.engine.stop();
  }

  private clearPendingSwitch() {
    if (this.pendingSwitchTimer) {
      clearTimeout(this.pendingSwitchTimer);
      this.pendingSwitchTimer = null;
    }
    this.engine.setHighPassFilter?.(0, 0);
    this.engine.setHighPassQ?.(0.707);
    if (this.pendingEngine) {
      // 如果有待切换引擎，销毁它
      try {
        this.pendingEngine.destroy();
      } catch {
        // ignore
      }
      this.pendingEngine = null;
    }
  }

  /**
   * 跳转到指定时间
   * @param time 时间（秒）
   */
  public seek(time: number): void {
    this.engine.seek(time);
  }

  /**
   * 设置 ReplayGain 增益
   * @param gain 线性增益值
   */
  public setReplayGain(gain: number): void {
    this._replayGain = gain;
    this.engine.setReplayGain?.(gain);
  }

  /**
   * 设置音量
   * @param value 音量值 (0.0 - 1.0)
   */
  public setVolume(value: number): void {
    this._masterVolume = value;
    this.engine.setVolume(value);
  }

  /**
   * 获取当前音量
   */
  public getVolume(): number {
    return this.engine.getVolume();
  }

  /**
   * 设置播放速率
   * @param value 速率 (0.5 - 2.0)
   */
  public setRate(value: number): void {
    this.engine.setRate(value);
  }

  /**
   * 获取当前播放速率
   */
  public getRate(): number {
    return this.engine.getRate();
  }

  /**
   * 设置音频延迟手动补偿
   * @param offset 偏移量 (毫秒)
   */
  public setAudioDelayCompensation(offset: number): void {
    // FFmpeg 和 MPV 引擎可能没有实现此方法
    this.engine.setAudioDelayCompensation?.(offset);
  }

  /**
   * 设置输出设备
   */
  public async setSinkId(deviceId: string): Promise<void> {
    await this.engine.setSinkId(deviceId);
  }

  /**
   * 获取频谱数据 (用于可视化)
   */
  public getFrequencyData(): Uint8Array {
    return this.engine.getFrequencyData?.() ?? new Uint8Array(0);
  }

  /**
   * 获取低频音量 [0.0-1.0]
   */
  public getLowFrequencyVolume(): number {
    return this.engine.getLowFrequencyVolume?.() ?? 0;
  }

  /**
   * 设置高通滤波器频率
   */
  public setHighPassFilter(frequency: number, rampTime: number = 0): void {
    this.engine.setHighPassFilter?.(frequency, rampTime);
  }

  public setHighPassQ(q: number): void {
    this.engine.setHighPassQ?.(q);
  }

  /**
   * 设置低通滤波器频率
   */
  public setLowPassFilter(frequency: number, rampTime: number = 0): void {
    this.engine.setLowPassFilter?.(frequency, rampTime);
  }

  public setLowPassQ(q: number): void {
    this.engine.setLowPassQ?.(q);
  }

  /**
   * 设置均衡器增益
   */
  public setFilterGain(index: number, value: number): void {
    this.engine.setFilterGain?.(index, value);
  }

  /**
   * 获取当前均衡器设置
   */
  public getFilterGains(): number[] {
    return this.engine.getFilterGains?.() ?? [];
  }

  /**
   * 获取音频总时长（秒）
   */
  public get duration(): number {
    return this.engine.duration;
  }

  /**
   * 获取当前播放时间（秒）
   */
  public get currentTime(): number {
    return this.engine.currentTime;
  }

  /**
   * 获取是否暂停状态
   */
  public get paused(): boolean {
    return this.engine.paused;
  }

  /**
   * 获取当前播放地址
   */
  public get src(): string {
    return this.engine.src;
  }

  /**
   * 获取音频错误码
   */
  public getErrorCode(): number {
    return this.engine.getErrorCode();
  }

  /**
   * 解除 MPV 强制暂停状态
   * 仅在 MPV 引擎下有效
   */
  public clearForcePaused(): void {
    if (this.engine instanceof MpvPlayer) {
      this.engine.clearForcePaused();
    }
  }

  /**
   * 设置 MPV 期望的 Seek 位置
   * 仅在 MPV 引擎下有效
   */
  public setPendingSeek(seconds: number | null): void {
    if (this.engine instanceof MpvPlayer) {
      this.engine.setPendingSeek(seconds);
    }
  }

  /**
   * 切换播放/暂停
   */
  public togglePlayPause(): void {
    if (this.paused) {
      this.resume();
    } else {
      this.pause();
    }
  }
}

const AUDIO_MANAGER_KEY = "__SPLAYER_AUDIO_MANAGER__";

/**
 * 获取 AudioManager 实例
 * @returns AudioManager
 */
export const useAudioManager = (): AudioManager => {
  const win = window as Window & { [AUDIO_MANAGER_KEY]?: AudioManager };
  if (!win[AUDIO_MANAGER_KEY]) {
    const settingStore = useSettingStore();
    win[AUDIO_MANAGER_KEY] = new AudioManager(
      settingStore.playbackEngine,
      settingStore.audioEngine,
    );

    // 监听音频延迟补偿变化
    watch(
      () => settingStore.audioDelayCompensation,
      (offset) => {
        win[AUDIO_MANAGER_KEY]?.setAudioDelayCompensation(offset);
      },
      { immediate: true }, // 立即执行一次以应用初始值
    );

    console.log(`[AudioManager] 创建新实例, engine: ${win[AUDIO_MANAGER_KEY].engineType}`);
  }
  return win[AUDIO_MANAGER_KEY];
};
