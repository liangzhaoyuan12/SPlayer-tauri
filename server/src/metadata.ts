import type { Options as GlobOptions } from "fast-glob/out/settings";
import { parseFile } from "music-metadata";
import { createHash } from "crypto";
import { access, readFile, readdir, stat } from "node:fs/promises";
import { basename, dirname, extname, join, resolve } from "node:path";
import { createLogger } from "./logger";
import FastGlob from "fast-glob";
import pLimit from "p-limit";

const ipcLog = createLogger("ipc");

const getFileID = (filePath: string): number => {
  const hash = createHash("sha256");
  hash.update(filePath);
  const digest = hash.digest("hex");
  const uniqueId = parseInt(digest.substring(0, 16), 16);
  return Number(uniqueId.toString().padStart(16, "0"));
};

const getFileMD5 = async (path: string): Promise<string> => {
  const data = await readFile(path);
  const hash = createHash("md5");
  hash.update(data);
  return hash.digest("hex");
};

const metaDataLyricsArrayToLrc = (
  lyrics: { text: string; timestamp?: number }[],
): string => {
  return lyrics
    .map(({ timestamp, text }) => {
      if (!timestamp) return "";
      const totalSeconds = Math.floor(timestamp / 1000);
      const minutes = Math.floor(totalSeconds / 60);
      const seconds = totalSeconds % 60;
      const centiseconds = Math.floor((timestamp % 1000) / 10);
      const mm = String(minutes).padStart(2, "0");
      const ss = String(seconds).padStart(2, "0");
      const cs = String(centiseconds).padStart(2, "0");
      return `[${mm}:${ss}.${cs}]${text}`;
    })
    .join("\n");
};

const MUSIC_EXTENSIONS = [
  "mp3",
  "wav",
  "flac",
  "aac",
  "webm",
  "m4a",
  "ogg",
  "aiff",
  "aif",
  "aifc",
  "opus",
];

const globOpt = (cwd?: string): GlobOptions => ({
  cwd,
  caseSensitiveMatch: false,
});

export const scanDirectory = async (dirPath: string) => {
  try {
    if (!dirPath || dirPath.trim() === "") return [];
    const filePath = resolve(dirPath).replace(/\\/g, "/");
    try {
      await access(filePath);
    } catch {
      return [];
    }
    const musicFiles = await FastGlob(`**/*.{${MUSIC_EXTENSIONS.join(",")}}`, globOpt(filePath));
    const limit = pLimit(10);
    const metadataPromises = musicFiles.map((file) =>
      limit(async () => {
        const fullPath = join(dirPath, file);
        try {
          const { common, format } = await parseFile(fullPath, { skipCovers: true });
          const fileStat = await stat(fullPath);
          const ext = extname(fullPath);
          return {
            id: getFileID(fullPath),
            name: common.title || basename(fullPath, ext),
            artists: common.artists?.[0] || common.artist,
            album: common.album || "",
            alia: common.comment?.[0]?.text || "",
            duration: (format?.duration ?? 0) * 1000,
            size: (fileStat.size / (1024 * 1024)).toFixed(2),
            path: fullPath,
            quality: format.bitrate ?? 0,
            createTime: fileStat.birthtime.getTime(),
            replayGain: {
              trackGain: common.replaygain_track_gain?.ratio,
              trackPeak: common.replaygain_track_peak?.ratio,
              albumGain: common.replaygain_album_gain?.ratio,
              albumPeak: common.replaygain_album_peak?.ratio,
            },
          };
        } catch (err: any) {
          ipcLog.warn("failed to parse file:", fullPath, err?.message || err);
          return null;
        }
      }),
    );
    const results = await Promise.all(metadataPromises);
    return results
      .filter((item): item is NonNullable<typeof item> => item !== null)
      .sort((a, b) => b.createTime - a.createTime);
  } catch (error) {
    ipcLog.error("Error fetching music metadata:", error);
    return [];
  }
};

export const getLyric = async (musicPath: string) => {
  const absPath = resolve(musicPath);
  const dir = dirname(absPath);
  const ext = extname(absPath);
  const baseName = basename(absPath, ext);
  let files: string[] = [];
  try {
    files = await readdir(dir);
  } catch (error) {
    ipcLog.error("Failed to read directory:", dir);
    throw error;
  }
  let external: { lyric: string; format: "lrc" | "ttml" | "yrc" } | undefined;
  let embedded: { lyric: string; format: "lrc" } | undefined;
  for (const format of ["ttml", "yrc", "lrc"] as const) {
    const targetNameLower = `${baseName}.${format}`.toLowerCase();
    const matchedFileName = files.find((file) => file.toLowerCase() === targetNameLower);
    if (matchedFileName) {
      try {
        const lyricPath = join(dir, matchedFileName);
        const lyric = await readFile(lyricPath, "utf-8");
        if (lyric && lyric.trim() !== "") {
          ipcLog.info(`Local lyric found (${format}): ${lyricPath}`);
          external = { lyric, format };
          break;
        }
      } catch {
        /* try next */
      }
    }
  }
  try {
    const { common } = await parseFile(absPath);
    const syncedLyric = common?.lyrics?.[0]?.syncText;
    if (syncedLyric && syncedLyric.length > 0) {
      embedded = { lyric: metaDataLyricsArrayToLrc(syncedLyric as any), format: "lrc" };
    } else if (common?.lyrics?.[0]?.text) {
      embedded = { lyric: common?.lyrics?.[0]?.text as string, format: "lrc" };
    }
  } catch (e) {
    ipcLog.warn(`Failed to parse metadata for lyrics: ${absPath}`, e);
  }
  const main = external || embedded || { lyric: "", format: "lrc" as const };
  return { ...main, external, embedded };
};

export const readLocalLyric = async (lyricDirs: string[], id: number) => {
  const result = { lrc: "", ttml: "" };
  try {
    const patterns = {
      ttml: `**/{,*.}${id}.ttml`,
      lrc: `**/{,*.}${id}.lrc`,
    };
    for (const dir of lyricDirs) {
      try {
        if (!result.ttml) {
          const ttmlFiles = await FastGlob(patterns.ttml, globOpt(dir));
          if (ttmlFiles.length > 0) {
            const filePath = join(dir, ttmlFiles[0]);
            await access(filePath);
            result.ttml = await readFile(filePath, "utf-8");
          }
        }
        if (!result.lrc) {
          const lrcFiles = await FastGlob(patterns.lrc, globOpt(dir));
          if (lrcFiles.length > 0) {
            const filePath = join(dir, lrcFiles[0]);
            await access(filePath);
            result.lrc = await readFile(filePath, "utf-8");
          }
        }
        if (result.ttml && result.lrc) break;
      } catch {
        /* skip */
      }
    }
  } catch {
    /* ignore */
  }
  return result;
};

export const getMetadata = async (path: string) => {
  const filePath = resolve(path).replace(/\\/g, "/");
  const { common, format } = await parseFile(filePath);
  return {
    fileName: basename(filePath),
    fileSize: (await stat(filePath)).size / (1024 * 1024),
    common,
    lyric:
      metaDataLyricsArrayToLrc(common?.lyrics?.[0]?.syncText || []) ||
      common?.lyrics?.[0]?.text ||
      "",
    format,
    md5: await getFileMD5(filePath),
    replayGain: {
      trackGain: common.replaygain_track_gain?.ratio,
      trackPeak: common.replaygain_track_peak?.ratio,
      albumGain: common.replaygain_album_gain?.ratio,
      albumPeak: common.replaygain_album_peak?.ratio,
    },
  };
};

export const getCover = async (path: string): Promise<{ data: Buffer; format: string } | null> => {
  const { common } = await parseFile(path);
  const picture = common.picture?.[0];
  if (picture) {
    return { data: Buffer.from(picture.data), format: picture.format };
  }
  const coverFilePath = path.replace(/\.[^.]+$/, ".jpg");
  try {
    await access(coverFilePath);
    const coverData = await readFile(coverFilePath);
    return { data: coverData, format: "image/jpeg" };
  } catch {
    return null;
  }
};
