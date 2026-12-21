// Verify an extracted package, including a real libmpv initialization.
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, readFileSync, readdirSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { checkMachLinks } from "./prepare.mjs";

const root = resolve(process.argv[2]);
const files = readdirSync(root, { recursive: true }).map(name => join(root, name));
const find = suffix => {
  const matches = files.filter(file => file.replaceAll("\\", "/").endsWith("/" + suffix));
  if (matches.length !== 1) throw new Error("Expected exactly one " + suffix);
  return matches[0];
};
const mac = process.platform === "darwin";
const win = process.platform === "win32";
const helper = find(mac ? "MacOS/oxy-video-player" : win ? "oxy-video.exe" : "bin/oxy-video");
const manifest = JSON.parse(readFileSync(find("licenses/video/runtime.json"), "utf8"));
find("licenses/video/prepare.mjs");
if (mac || win) {
  for (const notice of ["Copyright", "LICENSE.GPL", "LICENSE.LGPL"]) find("licenses/video/mpv/" + notice);
}
if (mac) {
  const names = new Set(manifest.libraries.map(lib => lib.name));
  if (!names.has("libmpv.2.dylib")) throw new Error("Missing libmpv");
  for (const file of [helper, ...[...names].map(n => find("Frameworks/" + n))]) checkMachLinks(file, names);
}
if (win) {
  find("licenses/video/VulkanRT-License.txt");
  const digest = file => createHash("sha256").update(readFileSync(file)).digest("hex");
  for (const name of ["libmpv-2.dll", "vulkan-1.dll"]) {
    const dll = join(dirname(helper), name);
    if (!existsSync(dll) || digest(dll) !== manifest.libraries.find(lib => lib.name === name)?.sha256)
      throw new Error("Mismatched video DLL " + name);
  }
}
const env = { ...process.env };
for (const key of ["DYLD_LIBRARY_PATH", "DYLD_FALLBACK_LIBRARY_PATH", "LD_LIBRARY_PATH"]) delete env[key];
const result = execFileSync(helper, ["--check-runtime"], { env, encoding: "utf8", timeout: 15000 }).trim();
if (!manifest.version || result !== manifest.version) throw new Error("Packaged helper did not load the staged runtime");
console.log("Verified", result, manifest.host, root);
