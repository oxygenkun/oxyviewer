import { fileURLToPath } from "node:url";

export function buildArgs(args) {
  // Keep Tauri options, Cargo options and dev application arguments separate.
  const separator = args.indexOf("--");
  const options = args.slice(0, separator < 0 ? args.length : separator);
  const command = options.find((option) => !option.startsWith("-"));
  const packaging = ["build", "bundle"].includes(command);
  if ((!packaging && command !== "dev") || options.includes("--help") || options.includes("-h")) {
    return { args };
  }

  const index = options.findIndex((arg) => arg === "--target" || arg === "-t");
  const target = index >= 0 ? options[index + 1] : options.find((arg) => arg.startsWith("--target="))?.slice(9);
  if (packaging) {
    options.push("--config", fileURLToPath(new URL("../src-tauri/tauri.bundle.json", import.meta.url)));
  }
  const release = command === "dev"
    ? options.includes("--release")
    : !options.includes("--debug") && !options.includes("-d");
  const bundled = packaging && !options.includes("--no-bundle");
  const runner = separator < 0 ? [] : args.slice(separator + 1);
  if (command !== "bundle") {
    const app = runner.indexOf("--");
    const cargo = app < 0 ? runner : runner.slice(0, app);
    if (!cargo.includes("--locked") && !cargo.includes("--frozen")) runner.unshift("--locked");
  }
  if (runner.length || separator >= 0) options.push("--", ...runner);
  return { args: options, native: { target, sidecars: packaging, bundled, release } };
}
