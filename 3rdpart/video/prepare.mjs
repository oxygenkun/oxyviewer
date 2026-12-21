// Build the standalone libmpv sidecar. Keep the restricted photo FFmpeg build separate.
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { copyFileSync, existsSync, mkdirSync, mkdtempDisposableSync, readFileSync, readdirSync, writeFileSync } from "node:fs";
import { basename, dirname, join, relative } from "node:path";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("../../", import.meta.url));
const stage = join(root, "target/video-runtime");
const run = (program, args, options = {}) => execFileSync(program, args, {
  cwd: root, encoding: "utf8", maxBuffer: 16 * 1024 * 1024, ...options,
});
const digest = file => createHash("sha256").update(readFileSync(file)).digest("hex");
const win = {
  url: "https://github.com/shinchiro/mpv-winbuild-cmake/releases/download/20261210/mpv-dev-x86_64-20261210-git-afd386480c.7z",
  sha256: "9f7cb0c52e4e1297aa5ab2e33fe59273b81646a8d93b9361042d8d4c875d3af5",
};

const loader = {
  url: "https://sdk.lunarg.com/sdk/download/1.4.321.0/windows/VulkanRT-X64-1.4.321.0-Components.zip",
  sha256: "f8ba79303face4b72a2f302f1a46e8c918995b54fbf24c0c9fc6c3d3ef525dca",
};

function unpack(work, source, files) {
  const archive = join(stage, source.sha256 + "-" + basename(source.url));
  if (!existsSync(archive)) run("curl.exe", ["-fL", "--retry", "3", source.url, "-o", archive]);
  if (digest(archive) !== source.sha256) throw new Error("Invalid runtime archive checksum for " + source.url);
  run("tar.exe", ["-xf", archive, "-C", work, ...files]);
}

function windowsLibrary(work, env) {
  unpack(work, win, ["libmpv-2.dll"]);
  // The pinned libmpv PE import table requires this loader at process
  // startup even with D3D11 selected. Keep it local to the app directory.
  const prefix = "VulkanRT-X64-1.4.321.0-Components/";
  unpack(work, loader, [prefix + "x64/vulkan-1.dll", prefix + "VulkanRT-License.txt"]);
  for (const file of ["x64/vulkan-1.dll", "VulkanRT-License.txt"])
    copyFileSync(join(work, prefix, file), join(work, basename(file)));
  const dll = join(work, "libmpv-2.dll");
  // The archive's .dll.a is for MinGW. Generate a native MSVC import lib
  // from the public mpv exports, without running the downloaded binary.
  const vswhere = join(env["ProgramFiles(x86)"], "Microsoft Visual Studio/Installer/vswhere.exe");
  const vs = run(vswhere, ["-latest", "-products", "*", "-requires", "Microsoft.VisualStudio.Component.VC.Tools.x86.x64", "-property", "installationPath"]).trim();
  const version = readFileSync(join(vs, "VC/Auxiliary/Build/Microsoft.VCToolsVersion.default.txt"), "utf8").trim();
  const bin = join(vs, "VC/Tools/MSVC", version, "bin/Hostx64/x64");
  const symbols = [...run(join(bin, "dumpbin.exe"), ["/exports", dll]).matchAll(/^\s*\d+\s+[\da-f]+\s+[\da-f]+\s+(mpv_\w+)/gim)].map(m => m[1]);
  if (!symbols.includes("mpv_render_context_render")) throw new Error("Missing libmpv render API");
  const def = join(work, "mpv.def");
  writeFileSync(def, ["LIBRARY libmpv-2.dll", "EXPORTS", ...symbols, ""].join("\n"));
  run(join(bin, "lib.exe"), ["/machine:x64", "/def:" + def, "/out:" + join(work,"mpv.lib")]);
  env.LIB = [work, env.LIB].filter(Boolean).join(";");
  return [dll, join(work, "vulkan-1.dll")];
}

export function checkMachLinks(file, libraries) {
  // Skip the first line and a dylib's own install ID.
  const links = run("otool", ["-L", file]).trimEnd().split("\n").slice(file.endsWith(".dylib") ? 2 : 1);
  for (const line of links) {
    const path = line.trim().split(" (compatibility")[0];
    if (path.startsWith("/System/Library/") || path.startsWith("/usr/lib/")) continue;
    if (path === "@executable_path/../Frameworks/" + basename(path) && libraries.has(basename(path))) continue;
    throw new Error(`Unresolved runtime dependency in ${file}: ${path}`);
  }
}

export async function withVideoRuntime(configFile, target, bundleApp) {
  mkdirSync(stage, { recursive: true });
  using work = mkdtempDisposableSync(join(stage, "package-"));
  return await bundleApp(prepareVideo(configFile, target, work.path));
}

function buildHelper(work, { target, release }) {
  const host = run("rustc", ["--print", "host-tuple"]).trim();
  if (target && target !== host) throw new Error("Build the video runtime on the target architecture");
  const env = { ...process.env };
  const manifest = { host, libraries: [] };
  let libraries = [];
  if (process.platform === "win32") {
    if (host !== "x86_64-pc-windows-msvc") throw new Error("Expected Windows x64 MSVC");
    libraries = windowsLibrary(work, env);
    manifest.sources = [win, loader];
    manifest.libraries = libraries.map(file => ({ name: basename(file), sha256: digest(file) }));
  } else {
    const libdir = run("pkg-config", ["--variable=libdir", "mpv"]).trim();
    manifest.clientApi = run("pkg-config", ["--modversion", "mpv"]).trim();
    if (!manifest.clientApi.startsWith("2.")) throw new Error("libmpv client API 2.x required");
    env.LIBRARY_PATH = [libdir, env.LIBRARY_PATH].filter(Boolean).join(":");
  }
  // Cargo knows the effective target directory, including user overrides.
  const output = run("cargo", [
    "build", "--locked", "--message-format=json-render-diagnostics",
    ...(release ? ["--release"] : []), ...(target ? ["--target", target] : []),
    "-p", "oxy-media", "--bin", "oxy-video", "--features", "video-helper",
  ], { env, stdio: ["ignore", "pipe", "inherit"] });
  const { executable } = output.trim().split("\n").map(line => JSON.parse(line))
    .find(event => event.reason === "compiler-artifact" && event.target.name === "oxy-video" && event.executable) ?? {};
  if (!executable) throw new Error("Cargo did not produce oxy-video");
  return { executable, env, manifest, libraries };
}

function checkRuntime(program, env) {
  const version = run(program, ["--check-runtime"], { env, timeout: 15000 }).trim();
  if (!version.startsWith("oxy-video ")) throw new Error("Video runtime did not initialize");
  return version;
}

export function prepareLocalVideo({ target, release = false, optional = false } = {}) {
  if (optional && process.platform !== "win32") {
    try {
      run("pkg-config", ["--modversion", "mpv"], { stdio: "ignore" });
    } catch {
      console.warn("Skipping video playback. Install pkg-config and libmpv development files, then run pnpm video:prepare" + (release ? " --release" : ""));
      return;
    }
  }
  mkdirSync(stage, { recursive: true });
  using work = mkdtempDisposableSync(join(stage, "local-"));
  const { executable, env, libraries } = buildHelper(work.path, { target, release });
  for (const file of libraries) {
    const dest = join(dirname(executable), basename(file));
    if (!existsSync(dest) || digest(dest) !== digest(file)) copyFileSync(file, dest);
  }
  console.log(checkRuntime(executable, env), executable);
}

if (import.meta.main) {
  prepareLocalVideo({ release: process.argv.includes("--release"), optional: process.argv.includes("--optional") });
}

function prepareVideo(configFile, target, work) {
  const config = JSON.parse(readFileSync(configFile, "utf8"));
  const bundle = config.bundle;
  const { executable, env, manifest, libraries } = buildHelper(work, { target, release: true });
  const mac = process.platform === "darwin";
  const windows = process.platform === "win32";
  const helper = mac ? "oxy-video-player" : "oxy-video";
  const suffix = windows ? ".exe" : "";
  const resources = bundle.resources;
  const resource = file => relative(dirname(configFile), file).replaceAll("\\", "/");
  if (windows) {
    for (const file of libraries) resources[resource(file)] = basename(file);
    resources[resource(join(work, "VulkanRT-License.txt"))] = "licenses/video/VulkanRT-License.txt";
    for (const file of ["Copyright", "LICENSE.GPL", "LICENSE.LGPL"]) {
      resources[resource(join(root, "3rdpart/video/mpv", file))] = "licenses/video/mpv/" + file;
    }
  } else if (!mac) {
    bundle.linux ??= {};
    bundle.linux.deb ??= {};
    bundle.linux.deb.depends = [...(bundle.linux.deb.depends ?? []), "libmpv2"];
  }
  const program = join(work, helper + "-" + manifest.host + suffix);
  copyFileSync(executable, program);
  if (mac) {
    const dir = join(work, "Frameworks");
    const log = run("dylibbundler", ["-x", program, "-b", "-cd", "-d", dir, "-p", "@executable_path/../Frameworks/"],
      { stdio: ["ignore", "pipe", "pipe"] });
    const names = new Set(readdirSync(dir).filter(name => name.endsWith(".dylib")));
    if (!names.has("libmpv.2.dylib")) throw new Error("libmpv missing from runtime closure");
    const libraries = [...names].map(name => join(dir, name));
    for (const file of [program, ...libraries]) {
      checkMachLinks(file, names);
      // dylibbundler can collapse several original rpaths to the same
      // path. Newer dyld rejects duplicate LC_RPATH even after signing.
      const paths = [...run("otool", ["-l", file]).matchAll(/^\s*path (.+) \(offset /gm)].map(match => match[1]);
      const seen = new Set();
      for (const path of paths) {
        if (seen.has(path)) run("install_name_tool", ["-delete_rpath", path, file], { stdio: "ignore" });
        seen.add(path);
      }
    }
    // dylibbundler modifies Mach-O load commands. The staged executable
    // and libraries need fresh signatures even before final Tauri signing.
    for (const file of [...libraries, program]) run("codesign", ["--force", "--sign", "-", file], { stdio: "ignore" });
    bundle.macOS.frameworks = [...(bundle.macOS.frameworks ?? []), ...libraries];
    manifest.libraries = libraries.map(file => ({ name: basename(file), sha256: digest(file) }));
    // Preserve the provenance and license files installed by each formula.
    const captured = new Set();
    for (const [, prefix, formula] of log.matchAll(/ from (.*?\/Cellar\/([^/]+)\/[^/]+)\//g)) {
      if (captured.has(prefix)) continue;
      captured.add(prefix);
      const destination = join(work, "licenses", formula);
      mkdirSync(destination, { recursive: true });
      for (const file of readdirSync(prefix, { withFileTypes: true })) {
        if (file.isFile() && /^(copying|licen[sc]e|copyright|notice|sbom[.])/i.test(file.name)) {
          copyFileSync(join(prefix, file.name), join(destination, file.name));
          resources[resource(join(destination, file.name))] = "licenses/video/" + formula + "/" + file.name;
        }
      }
    }
  }
  if (mac) {
    // The stage must mirror Contents/MacOS beside Contents/Frameworks.
    mkdirSync(join(work, "MacOS"));
    copyFileSync(program, join(work, "MacOS", basename(program)));
  }
  manifest.helper = digest(program);
  const testProgram = mac ? join(work, "MacOS", basename(program)) : program;
  manifest.version = checkRuntime(testProgram, env);
  const record = join(work, "runtime.json");
  writeFileSync(record, JSON.stringify(manifest, null, 2) + "\n");
  resources[resource(record)] = "licenses/video/runtime.json";
  resources[resource(fileURLToPath(import.meta.url))] = "licenses/video/prepare.mjs";
  if (mac && (env.APPLE_SIGNING_IDENTITY || bundle.macOS.signingIdentity) === "-") {
    // Ad-hoc signatures have no Team ID. Preserve the helper's own ad-hoc
    // signature so dyld can load its private libraries. The main executable
    // and the photo sidecars keep Tauri's hardened runtime.
    bundle.macOS.files = { ...bundle.macOS.files, ["MacOS/" + helper]: program };
  } else {
    bundle.externalBin.push(resource(join(work, helper)));
  }
  return config;
}
