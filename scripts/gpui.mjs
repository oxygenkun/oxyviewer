import { execFileSync } from "node:child_process";
import { prepareLocalVideo } from "../3rdpart/video/prepare.mjs";
import { checkDependencies } from "./dependencies.mjs";
import { prepareGpui } from "./gpui-prepare.mjs";
import { bundleGpui } from "./release/gpui-windows.mjs";

const commands = {
  dev: ["run", "--locked", "-p", "oxyviewer-gpui", "--"],
  build: ["build", "--locked", "--release", "-p", "oxyviewer-gpui"],
  quality: ["run", "--locked", "--release", "-p", "oxyviewer-gpui", "--features", "quality-check", "--", "--quality"],
};

export function runGpui(mode, args, {
  setup = prepareGpui, check = checkDependencies, prepare = prepareLocalVideo, run = execFileSync,
  windows = process.platform === "win32", bundle = bundleGpui,
} = {}) {
  if (!Object.hasOwn(commands, mode)) throw new Error("Use gpui.mjs dev, build or quality");
  const packaging = mode === "build" && windows && !args.includes("--no-bundle");
  if (mode === "build") args = args.filter(arg => arg !== "--no-bundle");

  // Keep the selected VCPKG_ROOT in the parent of both Cargo invocations.
  if (mode === "dev") {
    setup({ optionalVideo: true });
  } else {
    check({ allowLocalVcpkg: true, sidecars: packaging });
    if (mode === "build") prepare({ optional: !packaging, release: true });
  }
  if (packaging) {
    // Use this invocation's executable, even with a custom Cargo target directory.
    const output = run("cargo", [...commands.build, "--message-format=json-render-diagnostics", ...args], {
      encoding: "utf8", stdio: ["inherit", "pipe", "inherit"], maxBuffer: 32 * 1024 * 1024,
    });
    const artifacts = output.trim().split(/\r?\n/).map(line => JSON.parse(line))
      .filter(item => item.reason === "compiler-artifact" && item.target.name === "oxyviewer-gpui" && item.executable);
    if (artifacts.length !== 1) throw new Error("Expected one GPUI executable from Cargo.");
    return bundle(artifacts[0].executable);
  }
  run("cargo", [...commands[mode], ...args], { stdio: "inherit" });
}

if (import.meta.main) {
  try {
    await runGpui(process.argv[2], process.argv.slice(3));
  } catch (error) {
    console.error(error.message);
    process.exitCode = error.status || 1;
  }
}
