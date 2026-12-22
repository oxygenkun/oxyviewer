import { execFileSync } from "node:child_process";
import { checkDependencies } from "./dependencies.mjs";

const mode = process.argv[2];
if (mode !== "generate" && mode !== "check") {
  throw new Error("Use contracts.mjs generate or check");
}
checkDependencies();
const flags = mode === "check" ? ["--check"] : [];
execFileSync("cargo", [
  "run", "--locked", "-p", "oxy-core", "--features", "contracts",
  "--bin", "export-contracts", "--", ...flags,
], { stdio: "inherit" });
execFileSync("cargo", [
  "run", "--locked", "-p", "oxyviewer", "--example", "export_commands", "--", ...flags,
], { stdio: "inherit" });
