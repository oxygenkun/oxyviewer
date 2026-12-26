// Compile a private FFmpeg + libmpv. System mpv and photo libraries are
// never candidates. Only the archive for FFmpeg is shared with photo builds.
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, mkdirSync, readFileSync, renameSync, rmSync } from "node:fs";
import { join } from "node:path";

export const here = import.meta.dirname;
export const root = join(here, "../..");
export const stage = join(root, "target/video-runtime");
export const mac = process.platform === "darwin";
export const windows = process.platform === "win32";
export const mpv = JSON.parse(readFileSync(join(here, "source.json")));
export const placebo = JSON.parse(readFileSync(join(here, "placebo.json")));
export const ffmpeg = JSON.parse(readFileSync(join(here, "../ffmpeg/source.json")));
export const run = (cmd, args, options = {}) => execFileSync(cmd, args, {
  cwd: root, encoding: "utf8", maxBuffer: 32 * 1024 * 1024, ...options,
});
export const sha = data => createHash("sha256").update(data).digest("hex");
export const digest = file => sha(readFileSync(file));
export const shell = windows ? process.env.OXY_FFMPEG_BASH ?? "C:/msys64/usr/bin/bash.exe" : "bash";

function unpack(source, archive, dest) {
  if (!existsSync(archive)) {
    mkdirSync(join(archive, ".."), { recursive: true });
    const tmp = archive + "." + process.pid;
    try {
      run(windows ? "curl.exe" : "curl", ["-fL", "--retry", "3", "-o", tmp, source.url], { stdio: "inherit" });
      if (digest(tmp) !== source.sha256) throw new Error("Invalid download: " + source.url);
      renameSync(tmp, archive);
    } finally {
      rmSync(tmp, { force: true });
    }
  }
  if (digest(archive) !== source.sha256) throw new Error("Invalid cached archive: " + archive);
  mkdirSync(dest, { recursive: true });
  run(windows ? "tar.exe" : "tar", ["-xf", archive, "--strip-components=1", "-C", dest]);
}

export function buildLibraries(host, work) {
  unpack(ffmpeg, join(root, "target/ffmpeg", host, "ffmpeg-" + ffmpeg.version + ".tar.xz"), join(work, "ffmpeg"));
  unpack(mpv, join(stage, "mpv-" + mpv.version + ".tar.gz"), join(work, "mpv"));
  unpack(placebo, join(stage, "libplacebo-" + placebo.version + ".tar.gz"), join(work, "libplacebo"));
  for (const [name, source] of Object.entries(placebo.submodules)) {
    unpack(source, join(stage, name + "-" + source.version + ".tar.gz"), join(work, "libplacebo/3rdparty", name));
  }
  // mpv 0.42 references the Vulkan-only MetalLayer even in a GL-only build.
  if (mac) run("patch", ["-p1", "-i", join(here, "mac-no-vulkan.patch")], {cwd: join(work, "mpv")});
  const path = file => file.replaceAll("\\", "/");
  run(shell, [...(windows ? ["--login"] : []), path(join(here, "build.sh")), host, path(work), path(join(here, "mpv-lut.patch"))], {
    env: { ...process.env, MSYSTEM: "UCRT64", CHERE_INVOKING: "1" }, stdio: "inherit",
  });
}

export function validateConfig(platform, mpvConfig, ffConfig) {
  const enabled = {
    darwin: ["GL_COCOA", "VIDEOTOOLBOX_GL", "COREAUDIO", "AVFOUNDATION"],
    win32: ["D3D11", "D3D_HWACCEL", "WASAPI", "SHADERC", "SPIRV_CROSS"],
    linux: ["GL", "EGL", "VAAPI_DRM", "CUDA_INTEROP", "PULSE"],
  }[platform];
  const check = (config, name, value) => {
    if (!new RegExp("^#define " + name + " " + value + "\\s*$", "m").test(config)) {
      throw new Error("Video build requires " + name + "=" + value);
    }
  };
  check(mpvConfig, "HAVE_GPL", 0);
  check(mpvConfig, "HAVE_X11", 0);
  for (const flag of ["LUA", "JAVASCRIPT", "CPLUGINS"]) check(mpvConfig, "HAVE_" + flag, 0);
  for (const flag of enabled) check(mpvConfig, "HAVE_" + flag, 1);
  for (const flag of ["GPL", "NONFREE", "VERSION3", "NETWORK", "LIBX264", "LIBX265"]) check(ffConfig, "CONFIG_" + flag, 0);
  for (const codec of ["H264", "HEVC", "PRORES", "LIBDAV1D", "VP9", "AAC", "OPUS", "FLAC", "RAWVIDEO"]) {
    check(ffConfig, "CONFIG_" + codec + "_DECODER", 1);
  }
  for (const format of ["MATROSKA", "MOV", "AVI", "YUV4MPEGPIPE", "MPEGTS"]) check(ffConfig, "CONFIG_" + format + "_DEMUXER", 1);
  const hw = {darwin: "VIDEOTOOLBOX", win32: "D3D11VA", linux: "VAAPI"}[platform];
  for (const codec of ["HEVC", "H264"]) check(ffConfig, "CONFIG_" + codec + "_" + hw + "_HWACCEL", 1);
}
