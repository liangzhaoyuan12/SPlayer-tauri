import { toError } from "@/utils/error";
import { toPlayableUrl } from "@/utils/tauriUrl";
import { type GetDetail } from "@/utils/TypedEventTarget";
import { AudioErrorCode, BaseAudioPlayer, type AudioEventMap } from "../BaseAudioPlayer";
import { EngineCapabilities } from "../IPlaybackEngine";
import { getSharedAudioContext } from "../../automix/SharedAudioContext";

type PlayerState = "idle" | "loading" | "ready" | "playing" | "paused" | "error";

interface AudioMetadata {
  sampleRate: number;
  channels: number;
  duration: number;
  encoding: string;
  bitsPerSample: number;
  metadata: Record<string, string>;
}

/** 每次调度的 PCM 帧数（48k 约 85ms，兼顾首包延迟与调度开销） */
const CHUNK_FRAMES = 4096;
/** 最多提前缓冲的音频秒数，达到后暂停读取 HTTP 流（自然形成背压） */
const HIGH_WATER_MARK = 15;
/** 首包/恢复播放时预留给音频线程的调度提前量（秒） */
const STREAM_LEAD_TIME = 0.08;

const sleep = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));

/**
 * 基于系统 ffmpeg 的音频播放器实现
 *
 * 通过本机 Rust API 服务 `/api/ffmpeg-stream` 调用宿主机 ffmpeg 解码出 PCM(f32le) 流，
 * 再分块送入 Web Audio 图谱播放，因此保留均衡器、频谱、倍速、热切换等全部能力，
 * 同时不再依赖 3MB 的 ffmpeg.wasm 与 SharedArrayBuffer。
 */
export class FFmpegAudioPlayer extends BaseAudioPlayer {
  /** 音频元数据 */
  private metadata: AudioMetadata | null = null;

  /** 当前播放器状态 */
  private playerState: PlayerState = "idle";
  /** 下一个 AudioBufferSourceNode 的开始时间 */
  private nextStartTime = 0;
  /** 当前正在播放的 AudioBufferSourceNode 实例 */
  private activeSources: AudioBufferSourceNode[] = [];
  /** 解码流是否已结束 */
  private isDecodingFinished = false;
  /** 当前播放速率（倍速，由 ffmpeg atempo 实现，保持音调） */
  private currentTempo = 1.0;
  /** 是否处于暂停状态（暂停读取流并按自然背压阻塞） */
  private isPaused = true;
  /** 恢复播放时需要唤醒的读取循环等待者 */
  private resumeWaiters: Array<() => void> = [];

  /** 锚点时刻的 AudioContext 时间 */
  private anchorWallTime = 0;
  /** 锚点时刻的音频资源时间（秒） */
  private anchorSourceTime = 0;

  /** 时间更新定时器 ID */
  private timeUpdateIntervalId: ReturnType<typeof setInterval> | null = null;

  /** 当前逻辑音频地址（实际请求后端的地址为同源 /api/...） */
  private currentSource: string | null = null;
  /** 当前音频流起始的源时间（秒） */
  private streamStartSourceTime = 0;
  /** 当前音频流采样率 */
  private streamSampleRate = 48000;
  /** 当前音频流声道数 */
  private streamChannels = 2;
  /** 当前音频流已送入调度的输出帧数 */
  private scheduledOutputFrames = 0;
  /** 当前流是否已经成功调度过任何 PCM 数据 */
  private hasScheduledAnyChunk = false;

  /** Fetch AbortController */
  private abortController: AbortController | null = null;
  /** 当前流读取器 */
  private reader: ReadableStreamDefaultReader<Uint8Array> | null = null;
  /** 读取循环任务 */
  private readingTask: Promise<void> | null = null;
  /** 尚未凑够一个 chunk 的原始 PCM 字节 */
  private pendingBytes = new Uint8Array(0);
  /** 流代次，用于丢弃过期的读取/错误 */
  private streamGeneration = 0;
  /** 错误码 */
  private errorCode = 0;

  public readonly capabilities: EngineCapabilities = {
    supportsRate: true,
    supportsSinkId: true,
    supportsEqualizer: true,
    supportsSpectrum: true,
  };

  constructor() {
    super();
  }

  public get state() {
    return this.playerState;
  }

  public get duration() {
    return this.metadata?.duration || 0;
  }

  public get currentTime() {
    if (!this.audioCtx) return this.anchorSourceTime;
    const wallDelta = this.audioCtx.currentTime - this.anchorWallTime;
    const position = this.anchorSourceTime + wallDelta * this.currentTempo;
    const maxDuration = this.metadata?.duration || 0;
    const clamped = maxDuration > 0 ? Math.min(position, maxDuration) : position;
    return Math.max(0, clamped);
  }

  public get audioInfo() {
    return this.metadata;
  }

  public get src(): string {
    return this.currentSource || "";
  }

  public get paused(): boolean {
    return this.playerState !== "playing";
  }

  public getErrorCode(): number {
    return this.errorCode;
  }

  /**
   * 挂载音频图谱
   * 解锁后（WebKit 策略）保证共享 AudioContext 处于运行状态
   */
  protected onGraphInitialized(): void {
    this.audioCtx?.resume().catch(() => undefined);
  }

  /** 把输入地址转换为后端 ffmpeg 可直接访问的绝对同源 API 地址 */
  private resolveStreamOriginUrl(url: string): string {
    const playable = toPlayableUrl(url);
    try {
      if (
        /^https?:\/\//i.test(playable) &&
        !/^https?:\/\/(localhost|127\.0\.0\.1)(:\d+)?(\/|$)/i.test(playable)
      ) {
        return new URL(
          `/api/remote-stream?url=${encodeURIComponent(playable)}`,
          window.location.origin,
        ).toString();
      }
      if (playable.startsWith("/")) {
        return new URL(playable, window.location.origin).toString();
      }
      return playable;
    } catch {
      return playable;
    }
  }

  public async load(url: string | File) {
    if (typeof url !== "string") {
      this.errorCode = AudioErrorCode.SRC_NOT_SUPPORTED;
      this.dispatch("error", { originalEvent: new Event("error"), errorCode: this.errorCode });
      return;
    }

    this.abortActiveStream();
    this.stopActiveSources();
    this.stopTimeUpdate();
    this.metadata = null;
    this.playerState = "idle";
    this.errorCode = 0;
    this.isDecodingFinished = false;
    this.pendingBytes = new Uint8Array(0);
    this.isPaused = true;
    this.resumeWaiters = [];
    this.currentSource = url;
    this.dispatch("emptied");
    this.dispatch("loadstart");

    try {
      const streamUrl = this.resolveStreamOriginUrl(url);
      this.currentSource = streamUrl;
      await this.openStream(0, this.currentTempo);
      this.dispatch("canplay");
    } catch (e) {
      const err = toError(e);
      if (err.name === "AbortError") return;
      console.error("[FFmpegAudioPlayer] Load error:", err);
      this.errorCode = AudioErrorCode.DECODE;
      this.dispatch("error", { originalEvent: new Event("error"), errorCode: this.errorCode });
    }
  }

  /** 打开系统 ffmpeg 解码流（请先 abort 旧流） */
  private async openStream(start: number, tempo: number) {
    const sourceUrl = this.currentSource;
    if (!sourceUrl) throw new Error("音频地址为空");

    const ctx = getSharedAudioContext();
    const requestedRate = Math.round(ctx.sampleRate || 48000) || 48000;
    const params = new URLSearchParams({
      url: sourceUrl,
      start: Math.max(0, start).toFixed(3),
      rate: tempo.toFixed(4),
      sr: String(requestedRate),
    });

    const controller = new AbortController();
    this.abortController = controller;
    const generation = ++this.streamGeneration;

    let response: Response;
    try {
      response = await fetch(`/api/ffmpeg-stream?${params.toString()}`, {
        signal: controller.signal,
        cache: "no-store",
      });
    } catch (e) {
      const err = toError(e);
      if (err.name === "AbortError" || generation !== this.streamGeneration) {
        throw new DOMException("Aborted", "AbortError");
      }
      throw new Error(`无法请求系统 ffmpeg 音频流: ${err.message}`);
    }

    if (generation !== this.streamGeneration) {
      controller.abort();
      throw new DOMException("Aborted", "AbortError");
    }

    if (!response.ok) {
      let message = `${response.status} ${response.statusText}`;
      try {
        const info = (await response.json()) as { error?: string };
        if (info?.error) message = info.error;
      } catch {
        // ignore
      }
      throw new Error(message);
    }
    if (!response.body) {
      throw new Error("系统 ffmpeg 音频流响应为空");
    }

    const sampleRate = Number.parseInt(
      response.headers.get("x-splayer-audio-sample-rate") || "",
      10,
    );
    const channels = Number.parseInt(response.headers.get("x-splayer-audio-channels") || "", 10);
    const duration = Number.parseFloat(response.headers.get("x-splayer-audio-duration") || "0");

    this.streamSampleRate =
      Number.isFinite(sampleRate) && sampleRate > 0 ? sampleRate : requestedRate;
    this.streamChannels = Number.isFinite(channels) && channels > 0 ? channels : 2;
    this.reader = response.body.getReader();
    this.pendingBytes = new Uint8Array(0);
    this.scheduledOutputFrames = 0;
    this.streamStartSourceTime = Math.max(0, start);
    this.hasScheduledAnyChunk = false;
    this.isDecodingFinished = false;
    this.errorCode = 0;

    const durationValue = Number.isFinite(duration) && duration > 0 ? duration : 0;
    this.metadata = {
      sampleRate: this.streamSampleRate,
      channels: this.streamChannels,
      duration: durationValue,
      encoding: "f32le",
      bitsPerSample: 32,
      metadata: {},
    };

    const now = ctx.currentTime;
    this.anchorWallTime = now;
    this.anchorSourceTime = this.streamStartSourceTime;
    this.nextStartTime = now + STREAM_LEAD_TIME;
    this.readingTask = null;
  }

  private wakeResumeWaiters() {
    const waiters = this.resumeWaiters.splice(0);
    waiters.forEach((resolve) => resolve());
  }

  private waitForResume() {
    return new Promise<void>((resolve) => this.resumeWaiters.push(resolve));
  }

  /** 中止当前 HTTP 流、取消读取并结束读取循环 */
  private abortActiveStream() {
    this.streamGeneration++;
    if (this.abortController) {
      try {
        this.abortController.abort();
      } catch {
        // ignore
      }
      this.abortController = null;
    }
    if (this.reader) {
      const reader = this.reader;
      this.reader = null;
      void reader.cancel().catch(() => undefined);
    }
    this.readingTask = null;
    this.wakeResumeWaiters();
  }

  private ensureReading() {
    if (this.readingTask || !this.reader) return;
    const generation = this.streamGeneration;
    this.readingTask = this.readStreamLoop(generation)
      .catch((e) => {
        if (generation !== this.streamGeneration) return;
        const err = toError(e);
        if (err.name === "AbortError") return;
        console.error("[FFmpegAudioPlayer] Stream error:", err);
        this.errorCode = AudioErrorCode.NETWORK;
        this.dispatch("error", { originalEvent: new Event("error"), errorCode: this.errorCode });
      })
      .finally(() => {
        if (generation === this.streamGeneration) {
          this.readingTask = null;
        }
      });
  }

  private async readStreamLoop(generation: number) {
    while (generation === this.streamGeneration) {
      const reader = this.reader;
      if (!reader) return;
      if (this.isPaused) {
        await this.waitForResume();
        continue;
      }
      if (this.audioCtx) {
        const buffered = this.nextStartTime - this.audioCtx.currentTime;
        if (buffered > HIGH_WATER_MARK) {
          await sleep(30);
          continue;
        }
      }

      const { done, value } = await reader.read();
      if (generation !== this.streamGeneration) return;

      if (done) {
        this.flushPending(true);
        this.isDecodingFinished = true;
        if (!this.hasScheduledAnyChunk && this.playerState !== "error") {
          console.error("[FFmpegAudioPlayer] 系统 ffmpeg 未输出任何音频数据");
          this.errorCode = AudioErrorCode.SRC_NOT_SUPPORTED;
          this.dispatch("error", { originalEvent: new Event("error"), errorCode: this.errorCode });
          return;
        }
        this.checkIfEnded();
        return;
      }

      if (value && value.byteLength > 0) {
        this.appendBytes(value);
        if (!this.isPaused) {
          this.flushPending(false);
        }
      }
    }
  }

  private appendBytes(chunk: Uint8Array) {
    if (this.pendingBytes.length === 0) {
      this.pendingBytes = chunk.slice();
      return;
    }
    const merged = new Uint8Array(this.pendingBytes.length + chunk.byteLength);
    merged.set(this.pendingBytes, 0);
    merged.set(chunk, this.pendingBytes.length);
    this.pendingBytes = merged;
  }

  private flushPending(includePartialFrame: boolean) {
    if (!this.audioCtx || !this.inputNode) return;
    const frameBytes = this.streamChannels * 4;
    if (frameBytes <= 0) return;
    const chunkBytes = CHUNK_FRAMES * frameBytes;
    const total = this.pendingBytes.length;
    let offset = 0;

    while (total - offset >= chunkBytes) {
      this.schedulePcmChunk(this.pendingBytes.subarray(offset, offset + chunkBytes));
      offset += chunkBytes;
    }

    if (includePartialFrame) {
      const remain = total - offset;
      const frames = Math.floor(remain / frameBytes);
      if (frames > 0) {
        const bytes = frames * frameBytes;
        this.schedulePcmChunk(this.pendingBytes.subarray(offset, offset + bytes));
        offset += bytes;
      }
    }

    if (offset >= total) {
      this.pendingBytes = new Uint8Array(0);
    } else if (offset > 0) {
      this.pendingBytes = this.pendingBytes.slice(offset);
    }
  }

  private schedulePcmChunk(bytes: Uint8Array) {
    if (!this.audioCtx || !this.inputNode) return;
    const ctx = this.audioCtx;
    const channels = this.streamChannels;
    const sampleRate = this.streamSampleRate;
    const frameBytes = channels * 4;
    const frameCount = Math.floor(bytes.byteLength / frameBytes);
    if (frameCount <= 0) return;

    const interleaved = new Float32Array(bytes.buffer, bytes.byteOffset, frameCount * channels);
    const audioBuffer = ctx.createBuffer(channels, frameCount, sampleRate);
    for (let ch = 0; ch < channels; ch++) {
      const channelData = audioBuffer.getChannelData(ch);
      for (let i = 0; i < frameCount; i++) {
        channelData[i] = interleaved[i * channels + ch];
      }
    }

    const now = ctx.currentTime;
    if (this.nextStartTime < now) {
      this.nextStartTime = now + 0.02;
    }
    const chunkStartSourceTime =
      this.streamStartSourceTime +
      (this.scheduledOutputFrames / sampleRate) * this.currentTempo;

    this.syncTimeAnchor(this.nextStartTime, chunkStartSourceTime);

    const source = ctx.createBufferSource();
    source.buffer = audioBuffer;
    source.connect(this.inputNode);
    source.start(this.nextStartTime);

    this.nextStartTime += audioBuffer.duration;
    this.scheduledOutputFrames += frameCount;
    this.hasScheduledAnyChunk = true;
    this.activeSources.push(source);

    source.onended = () => {
      const index = this.activeSources.indexOf(source);
      if (index !== -1) {
        this.activeSources.splice(index, 1);
      }
      if (this.activeSources.length === 0) {
        if (this.isDecodingFinished) {
          this.checkIfEnded();
        } else if (this.playerState === "playing") {
          this.dispatch("waiting");
        }
      }
      this.checkIfEnded();
    };
  }

  private checkIfEnded() {
    if (this.playerState !== "playing") return;
    if (this.activeSources.length > 0) return;
    if (!this.isDecodingFinished) return;
    this.dispatch("ended");
  }

  private syncTimeAnchor(wallTime: number, sourceTime: number) {
    this.anchorWallTime = wallTime;
    this.anchorSourceTime = sourceTime;
  }

  protected async doPlay(): Promise<void> {
    if (!this.reader && this.currentSource) {
      // 暂停状态 seek 后立即点击播放时，等待新的流打开完成
      for (let i = 0; i < 50 && !this.reader && this.playerState !== "error"; i++) {
        await sleep(20);
      }
    }
    if (!this.reader || this.playerState === "error") {
      throw new Error("系统 ffmpeg 音频流未就绪");
    }
    this.isPaused = false;
    this.wakeResumeWaiters();
    this.ensureReading();
    this.dispatch("play");
    this.dispatch("playing");
    this.startTimeUpdate();
  }

  protected async doPause(): Promise<void> {
    this.isPaused = true;
    this.dispatch("pause");
    this.stopTimeUpdate();
  }

  /**
   * 公共停止：停止当前流与所有已调度音频
   */
  public override stop(): void {
    this.cancelPendingPause();
    this.isPaused = true;
    this.abortActiveStream();
    this.stopActiveSources();
    this.stopTimeUpdate();
    this.metadata = null;
    this.currentSource = null;
    this.isDecodingFinished = false;
    this.pendingBytes = new Uint8Array(0);
    this.anchorWallTime = 0;
    this.anchorSourceTime = 0;
    this.nextStartTime = 0;
    this.audioCtx?.suspend().catch(() => undefined);
    this.dispatch("pause");
  }

  protected async doSeek(time: number): Promise<void> {
    if (!this.currentSource) return;
    const target = Math.max(0, Number.isFinite(time) ? time : 0);
    try {
      await this.restartStreamAt(target, true);
    } catch (e) {
      const err = toError(e);
      if (err.name === "AbortError") return;
      console.error("[FFmpegAudioPlayer] Seek error:", err);
      this.errorCode = AudioErrorCode.NETWORK;
      this.dispatch("error", { originalEvent: new Event("error"), errorCode: this.errorCode });
    }
  }

  private async restartStreamAt(time: number, notifySeek: boolean) {
    const wasPlaying = this.playerState === "playing";
    if (notifySeek) this.dispatch("seeking");
    this.stopActiveSources();
    this.isDecodingFinished = false;
    this.pendingBytes = new Uint8Array(0);

    this.abortActiveStream();
    try {
      await this.openStream(time, this.currentTempo);
    } catch (e) {
      this.isPaused = true;
      throw e;
    }

    if (wasPlaying) {
      this.isPaused = false;
      this.wakeResumeWaiters();
      this.ensureReading();
    } else {
      this.isPaused = true;
    }
    if (notifySeek) this.dispatch("seeked");
  }

  public setRate(value: number): void {
    this.setTempo(value).catch((e) => {
      const message = (e as Error)?.message;
      if (message !== "Player reset") {
        console.warn("[FFmpegAudioPlayer] setTempo failed:", e);
      }
    });
  }

  public getRate(): number {
    return this.currentTempo;
  }

  public async setTempo(tempo: number) {
    const nextTempo = Math.max(0.5, Math.min(2.0, Number.isFinite(tempo) ? tempo : 1.0));
    if (Math.abs(nextTempo - this.currentTempo) < 0.001) return;
    const trueTime = this.currentTime;
    this.currentTempo = nextTempo;
    if (!this.currentSource || !this.metadata) return;
    try {
      await this.restartStreamAt(trueTime, false);
    } catch (e) {
      const err = toError(e);
      if (err.name !== "AbortError") {
        console.warn("[FFmpegAudioPlayer] 切换倍速失败:", err);
      }
    }
  }

  public setAudioDelayCompensation(offset: number): void {
    // FFmpeg 引擎使用独立时钟同步，此设置无效
    void offset;
  }

  protected async doSetSinkId(_deviceId: string): Promise<void> {
    return Promise.resolve();
  }

  private stopActiveSources() {
    const sources = this.activeSources;
    this.activeSources = [];
    for (const source of sources) {
      source.onended = null;
      try {
        source.stop();
      } catch {
        // ignore
      }
      try {
        source.disconnect();
      } catch {
        // ignore
      }
    }
  }

  private startTimeUpdate() {
    this.stopTimeUpdate();
    this.timeUpdateIntervalId = setInterval(() => {
      if (this.playerState === "playing") {
        this.dispatch("timeupdate");
      }
    }, 250);
  }

  private stopTimeUpdate() {
    if (this.timeUpdateIntervalId !== null) {
      clearInterval(this.timeUpdateIntervalId);
      this.timeUpdateIntervalId = null;
    }
  }

  public override dispatch<K extends keyof AudioEventMap>(
    type: K,
    ...args: GetDetail<AudioEventMap[K]> extends undefined
      ? [detail?: GetDetail<AudioEventMap[K]>]
      : [detail: GetDetail<AudioEventMap[K]>]
  ): boolean {
    switch (type) {
      case "loadstart":
        this.playerState = "loading";
        break;
      case "canplay":
        if (this.playerState !== "playing" && this.playerState !== "error") {
          this.playerState = "ready";
        }
        break;
      case "playing":
        this.playerState = "playing";
        break;
      case "pause":
        this.playerState = "paused";
        break;
      case "ended":
        this.playerState = "idle";
        break;
      case "error":
        this.playerState = "error";
        break;
      case "emptied":
        this.playerState = "idle";
        break;
    }
    return super.dispatch(type, ...args);
  }

  public override destroy() {
    this.cancelPendingPause();
    this.abortActiveStream();
    this.stopActiveSources();
    this.stopTimeUpdate();
    this.metadata = null;
    this.currentSource = null;
    this.isDecodingFinished = false;
    this.pendingBytes = new Uint8Array(0);
    this.dispatch("emptied");
    super.destroy();
  }
}
