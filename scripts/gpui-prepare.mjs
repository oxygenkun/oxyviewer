import { existsSync, readFileSync } from "node:fs";
import { run, shell, windows } from "../3rdpart/video/build.mjs";
import { prepareLocalVideo } from "../3rdpart/video/prepare.mjs";
import { checkDependencies } from "./dependencies.mjs";

export function ensureWindowsVideoTools({
  interactive = process.stdin.isTTY && process.stdout.isTTY && !process.env.CI,
  execute = run,
} = {}) {
  const manifest = new URL("../3rdpart/video/msys2-packages.txt", import.meta.url);
  const windowsPackages = readFileSync(manifest, "utf8").trim().split(/\s+/);
  const pacman = (args, stdio) => execute(shell, ["--login", "-c", 'exec pacman "$@"', "bash", ...args], {
    env: { ...process.env, MSYSTEM: "UCRT64", CHERE_INVOKING: "1" }, stdio,
  });
  const missing = () => {
    const installed = new Set(pacman(["-Qq"], "pipe").split(/\r?\n/));
    return windowsPackages.filter(name => !installed.has(name));
  };
  try {
    const packages = missing();
    if (!packages.length) return true;
    console.warn("Missing MSYS2 video tools:", packages.join(" "));
    if (!interactive) return false;
    // Let pacman show the complete transaction and ask before making changes.
    pacman(["-S", "--needed", "--", ...packages], "inherit");
    return missing().length === 0;
  } catch (error) {
    if (error.signal) throw error;
    console.warn("MSYS2 video setup did not complete:", error.message);
    return false;
  }
}

export function prepareGpui({
  optionalVideo = false, check = checkDependencies, prepare = prepareLocalVideo,
} = {}) {
  check({ allowLocalVcpkg: true, prepareSubmodules: true });
  prepare({
    optional: optionalVideo,
    ensureTools: windows ? () => existsSync(shell) && ensureWindowsVideoTools() : undefined,
  });
}

if (import.meta.main) {
  try {
    prepareGpui();
    console.log("GPUI development environment ready.");
  } catch (error) {
    console.error(error.message);
    process.exitCode = error.status || 1;
  }
}
