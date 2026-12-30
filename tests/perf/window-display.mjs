import { execFileSync } from "node:child_process";

// Like tests/cameras/window.py, only reject a confirmed console lock.
// GPUI and WebKit both need window frame callbacks. Never log session data.
function consoleLocked(run = execFileSync) {
  const options = { timeout: 1500, stdio: ["pipe", "pipe", "ignore"] };
  let users;
  try {
    const input = run("/usr/sbin/ioreg", ["-n", "Root", "-d1", "-a"], options);
    users = JSON.parse(run("/usr/bin/plutil", ["-extract", "IOConsoleUsers", "json", "-o", "-", "-"],
      { ...options, input, encoding: "utf8" }));
  } catch {
    return false;
  }
  return Array.isArray(users) && users.some(user =>
    user?.kCGSSessionOnConsoleKey === true && user.CGSSessionScreenIsLocked === true);
}

export function checkWindowDisplay(platform = process.platform, run) {
  if (platform === "darwin" && consoleLocked(run)) {
    const error = new Error("macOS display locked. Unlock before running window checks.");
    error.displayLocked = true;
    throw error;
  }
}

// The GPUI driver can wait several minutes for a long replay. Only query
// macOS after an entire interval with no output, allowing for deliberate dwell.
export function watchWindowProgress(progress, onLocked, { platform = process.platform, run, dwellMs = 0 } = {}) {
  if (platform !== "darwin") return () => {};
  let previous = progress();
  const timer = setInterval(() => {
    const current = progress();
    if (current === null) {
      clearInterval(timer);
    } else if (current === previous && consoleLocked(run)) {
      clearInterval(timer);
      onLocked();
    }
    previous = current;
  }, 5000 + dwellMs);
  return () => clearInterval(timer);
}
