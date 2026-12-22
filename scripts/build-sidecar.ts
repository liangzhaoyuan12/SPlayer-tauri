import { cp, mkdir, rm } from "node:fs/promises";
import { join, resolve } from "node:path";

// The API server now runs natively in Rust inside the Tauri process, so no
// Node.js bundle or runtime is shipped anymore. This script only prepares the
// built frontend (`dist/`) as a Tauri resource served by the Rust HTTP server.

const root = resolve(import.meta.dirname, "..");
const distDir = join(root, "dist");
const resourcesDir = join(root, "src-tauri", "resources");
const webTarget = join(resourcesDir, "web");
const onlyPrepare = process.argv.includes("--bundle-only");

if (onlyPrepare) {
  await mkdir(webTarget, { recursive: true });
  console.log("[prepare-web] resources directory ready at", webTarget);
  process.exit(0);
}

await mkdir(resourcesDir, { recursive: true });
await rm(webTarget, { recursive: true, force: true });
await mkdir(webTarget, { recursive: true });
try {
  await cp(distDir, webTarget, { recursive: true });
  console.log("[prepare-web] copied dist ->", webTarget);
} catch (e) {
  console.warn("[prepare-web] dist not found, skip copying web resources", e);
}
