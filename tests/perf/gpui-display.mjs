import { execFileSync } from "node:child_process";

// Like tests/cameras/window.py, only reject a confirmed console lock.
// GPUI needs display callbacks even in smoke mode. Never log session data.
export function checkWindowDisplay(platform = process.platform, run = execFileSync) {
  if (platform !== "darwin") return;
  const options = { timeout: 1500, stdio: ["pipe", "pipe", "ignore"] };
  let users;
  try {
    const input = run("/usr/sbin/ioreg", ["-n", "Root", "-d1", "-a"], options);
    users = JSON.parse(run("/usr/bin/plutil", ["-extract", "IOConsoleUsers", "json", "-o", "-", "-"],
      { ...options, input, encoding: "utf8" }));
  } catch {
    return;
  }
  if (Array.isArray(users) && users.some(user =>
    user?.kCGSSessionOnConsoleKey === true && user.CGSSessionScreenIsLocked === true)) {
    throw new Error("macOS display locked. Unlock before running GPUI window checks.");
  }
}
