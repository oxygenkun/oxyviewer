import { copyFileSync, cpSync, existsSync, mkdirSync, readdirSync, writeFileSync } from "node:fs";
import { basename, dirname, join } from "node:path";
import { here, run, shell } from "./build.mjs";

// Package-manager notices can describe a whole suite or point to a file
// omitted from the binary package. Match the libraries we actually ship.
export function stageRuntimeTerms(names, notices) {
  const lgpl = join(notices, "ffmpeg/COPYING.LGPLv2.1");
  const materials = [
    [/^libfreetype[.-]/i, "freetype/FTL.TXT", join(here, "FTL.TXT")],
    [/^libintl[.-]/i, "gettext/libintl-LGPL-2.1.txt", lgpl],
    [/^libglib-2\.0[.-]/i, "glib/LGPL-2.1-or-later.txt", lgpl],
  ];
  for (const [library, relative, source] of materials) {
    if (!names.some(name => library.test(name))) continue;
    const dest = join(notices, relative);
    mkdirSync(dirname(dest), { recursive: true });
    if (!existsSync(dest)) copyFileSync(source, dest);
  }
}

export function checkMachLinks(file, libraries) {
  // The first two lines are the filename and the dylib's own install ID.
  for (const line of run("otool", ["-L", file]).trimEnd().split("\n").slice(2)) {
    const path = line.trim().split(" (compatibility")[0];
    if (path.startsWith("/System/Library/") || path.startsWith("/usr/lib/")) continue;
    if (path === "@loader_path/" + basename(path) && libraries.has(basename(path))) continue;
    throw new Error("Unresolved video dependency: " + path);
  }
}

export function stageMac(prefix, dir, notices) {
  const lib = join(dir, "libmpv.2.dylib");
  copyFileSync(join(prefix, "lib", basename(lib)), lib);
  run("install_name_tool", ["-id", "@loader_path/" + basename(lib), lib], { stdio: "pipe" });
  const log = run("dylibbundler", ["-x", lib, "-b", "-cd", "-d", dir + "/", "-p", "@loader_path/"], { stdio: "pipe" });
  const names = new Set(readdirSync(dir));
  for (const name of names) {
    const file = join(dir, name);
    checkMachLinks(file, names);
    // dylibbundler can collapse several Swift rpaths into one. Newer
    // versions of dyld reject duplicated LC_RPATH commands.
    const seen = new Set();
    const paths = run("otool", ["-l", file]).matchAll(/^\s*path (.+) \(offset /gm);
    for (const [, path] of paths) {
      if (seen.has(path)) run("install_name_tool", ["-delete_rpath", path, file]);
      seen.add(path);
    }
    run("codesign", ["--force", "--sign", "-", file], { stdio: "pipe" });
  }
  const packages = new Set();
  for (const [, path, formula, version] of log.matchAll(/ from (.*?\/Cellar\/([^/]+)\/([^/]+))\//g)) {
    if (packages.has(formula + "@" + version)) continue;
    packages.add(formula + "@" + version);
    const dest = join(notices, formula);
    mkdirSync(dest, { recursive: true });
    for (const file of readdirSync(path, { withFileTypes: true })) {
      if (file.isFile() && /^(copying|licen[sc]e|copyright|notice|lgpl|sbom[.])/i.test(file.name)) {
        copyFileSync(join(path, file.name), join(dest, file.name));
      }
    }
  }
  return [...packages].sort();
}

export function stageLinux(prefix, dir, notices) {
  const lib = join(prefix, "lib");
  const needed = new Set(["libmpv.so.2", "libplacebo.so.387"]);
  for (const name of needed) {
    const file = join(dir, name);
    copyFileSync(join(lib, name), file);
    for (const dep of run("patchelf", ["--print-needed", file]).trim().split("\n")) {
      if (/^lib(avcodec|avutil|avfilter|avformat|swscale|swresample)\.so\./.test(dep)) needed.add(dep);
    }
    run("patchelf", ["--force-rpath", "--set-rpath", "$ORIGIN", file]);
  }
  const dependencies = run("ldd", [join(dir, "libmpv.so.2")], {env: {...process.env, LD_LIBRARY_PATH: ""}});
  if (dependencies.includes("not found")) throw new Error(dependencies);
  const packages = run("pkg-config", ["--modversion", "libass", "dav1d"]);
  writeFileSync(join(notices, "system-libraries.txt"), "libass, dav1d\n" + packages + dependencies);
  return packages.trim().split("\n");
}

// Traverse only the UCRT64 import closure, never the MSYS shell's DLLs.
// The runtime loader searches this directory and System32 exclusively.
export function stageWindows(prefix, dir, notices) {
  const msys = dirname(dirname(dirname(shell)));
  const ucrt = join(msys, "ucrt64");
  const bin = join(ucrt, "bin");
  const packages = new Set();
  const files = new Map();
  for (const path of [bin, join(prefix, "bin")]) {
    for (const entry of readdirSync(path)) files.set(entry.toLowerCase(), join(path, entry));
  }
  const needed = new Set(["libmpv-2.dll"]);
  for (const name of needed) {
    const input = files.get(name);
    if (!input || (/^(libmpv|libplacebo|avcodec|avformat|avfilter|avutil|swresample|swscale)-/.test(name) && dirname(input) === bin)) {
      throw new Error("Missing private video library: " + name);
    }
    copyFileSync(input, join(dir, name));
    const imports = run(join(bin, "objdump.exe"), ["-p", input]);
    for (const [, dep] of imports.matchAll(/DLL Name:\s*(\S+)/gi)) {
      const key = dep.toLowerCase();
      if (files.has(key)) needed.add(key);
      else if (!/^(api-|ext-)/.test(key) && !existsSync(join(process.env.SystemRoot, "System32", key))) {
        throw new Error("Unresolved video DLL: " + dep);
      }
    }
    if (dirname(input) !== bin) continue;
    const pkg = run(shell, ["--login", "-c", 'pacman -Q "$(pacman -Qoq "/ucrt64/bin/$1")"', "bash", basename(input)],
      { env: { ...process.env, MSYSTEM: "UCRT64", CHERE_INVOKING: "1", LC_ALL: "C" } }).trim();
    packages.add(pkg);
    const formula = pkg.split(" ")[0].replace(/^mingw-w64-ucrt-x86_64-/, "");
    const path = join(ucrt, "share/licenses", formula);
    if (existsSync(path)) cpSync(path, join(notices, formula), {recursive: true});
  }
  return [...packages].sort();
}
