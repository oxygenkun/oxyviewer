// Check the deployed application, not the build host's copy of libmpv.
import { readFileSync, readdirSync } from "node:fs";
import { basename, dirname, join, resolve } from "node:path";
import { isDeepStrictEqual } from "node:util";
import { digest, ffmpeg, here, mac, mpv, placebo, run, validateConfig, windows } from "./build.mjs";
import { checkMachLinks } from "./stage.mjs";

const root = resolve(process.argv[2]);
const files = readdirSync(root, { recursive: true }).map(name => join(root, name));
const find = suffix => {
  const matches = files.filter(file => file.replaceAll("\\", "/").endsWith("/" + suffix));
  if (matches.length !== 1) throw new Error("Expected exactly one " + suffix);
  return matches[0];
};
if (files.some(path => /^oxy-video(-player)?(\.exe)?$/i.test(basename(path)))) throw new Error("Obsolete video helper in package");
const program = find(mac ? "MacOS/oxyviewer" : windows ? "OxyViewer.exe" : "bin/oxyviewer");
const read = suffix => readFileSync(find("licenses/video/" + suffix), "utf8");
const manifest = JSON.parse(read("runtime.json"));
for (const [path, pin, recorded] of [
  ["source.json", mpv, manifest.mpv],
  ["placebo.json", placebo, manifest.placebo],
  ["ffmpeg/source.json", ffmpeg, manifest.ffmpeg],
]) {
  if (!isDeepStrictEqual(recorded, pin) || !isDeepStrictEqual(JSON.parse(read(path)), pin)) {
    throw new Error("Unexpected installed video source pin: " + path);
  }
}
validateConfig(process.platform, read("mpv/config.h"), read("ffmpeg/config.h") + read("ffmpeg/config_components.h"));
for (const name of [
  "build.sh", "mac-no-vulkan.patch", "mpv-lut.patch", "mpv/Copyright", "mpv/LICENSE.LGPL", "ffmpeg/COPYING.LGPLv2.1",
  "libplacebo/LICENSE", "libplacebo/fast_float-LICENSE-MIT",
]) read(name);
const names = new Set(manifest.files.filter(f => f.name.startsWith("video/")).map(f => basename(f.name)));
const client = mac ? "libmpv.2.dylib" : windows ? "libmpv-2.dll" : "libmpv.so.2";
if (!names.has(client)) throw new Error("Missing libmpv");
const directory = dirname(find((mac ? "Frameworks/" : "video/") + client));
for (const file of readdirSync(directory)) {
  if (/\.(dll|dylib|so(?:\.\d+)*)$/i.test(file) && !names.has(file)) {
    throw new Error("Unlisted video library: " + file);
  }
}
if (!names.has(mac ? "libplacebo.387.dylib" : windows ? "libplacebo-387.dll" : "libplacebo.so.387")) {
  throw new Error("Missing private libplacebo");
}
for (const component of ["avcodec", "avfilter", "avformat", "avutil", "swresample", "swscale"]) {
  const prefix = windows ? component + "-" : "lib" + component + ".";
  if (![...names].some(name => name.startsWith(prefix))) throw new Error("Missing shared " + component);
}
for (const name of names) {
  if (/^libfreetype[.-]/i.test(name) && read("freetype/FTL.TXT") !== readFileSync(join(here, "FTL.TXT"), "utf8")) {
    throw new Error("Incorrect FreeType license");
  }
  if (/^libintl[.-]/i.test(name)) read("gettext/libintl-LGPL-2.1.txt");
  if (/^libglib-2\.0[.-]/i.test(name)) read("glib/LGPL-2.1-or-later.txt");
  if (/^(?:lib)?(?:x264|x265|xvidcore|vidstab|rubberband)[.-]/i.test(name)) {
    throw new Error("Unexpected video dependency: " + name);
  }
}
for (const {name, sha256} of manifest.files) {
  // Tauri signs the frameworks after staging. Verify the final seal separately.
  if (mac && name.startsWith("video/")) checkMachLinks(find("Frameworks/" + basename(name)), names);
  else if (digest(find(name)) !== sha256) throw new Error("Mismatched video file " + name);
}
const env = { ...process.env, PATH: "" };
for (const key of ["DYLD_LIBRARY_PATH", "DYLD_FALLBACK_LIBRARY_PATH", "LD_LIBRARY_PATH", "OXY_VIDEO_RUNTIME"]) delete env[key];
run(program, ["--check-video-runtime"], { env, timeout: 15000 });
console.log("Verified in-process libmpv", mpv.version, manifest.host, root);
