// Make an isolated macOS measurement build. Never patch the Cargo registry or
// the workspace used by the normal viewer. Fail on an unfamiliar renderer.
import { execFileSync } from "node:child_process";
import { cpSync, mkdirSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

if (process.platform !== "darwin") throw new Error("Metal capture requires macOS");
const root = fileURLToPath(new URL("../../../", import.meta.url));
process.chdir(root);
const host = execFileSync("rustc", ["-vV"], { encoding: "utf8" }).match(/^host: (.+)$/m)[1];
function packages(args) {
  return JSON.parse(execFileSync("cargo", [
    "metadata", "--offline", "--format-version=1", "--filter-platform", host, ...args,
  ], { encoding: "utf8", maxBuffer: 32 * 1024 * 1024 })).packages;
}
const locked = packages(["--locked"]);
const parent = resolve("target/browse-zoom");
mkdirSync(parent, { recursive: true });
const dir = mkdtempSync(join(parent, "metal-"));
const app = "apps/desktop-gpui";
for (const name of ["gpui", "gpui_platform_apple"]) {
  const pkg = locked.find(p => p.name === name && p.version === "0.3.0" && p.source?.startsWith("registry+"));
  if (!pkg) throw new Error("Expected pinned " + name + " 0.3.0");
  cpSync(dirname(pkg.manifest_path), join(dir, name), { recursive: true });
}
for (const path of ["Cargo.lock", "Cargo.toml", "apps/desktop/src-tauri/tauri.conf.json",
  ...["src", "Cargo.toml", "app.rc", "build.rs"].map(file => join(app, file))]) {
  cpSync(path, join(dir, path), { recursive: true });
}

function replace(file, anchor, replacement) {
  const target = join(dir, file);
  const text = readFileSync(target, "utf8");
  if (text.split(anchor).length !== 2) throw new Error("Recheck the Metal probe in " + file);
  writeFileSync(target, text.replace(anchor, () => replacement));
}

const members = readFileSync("Cargo.toml", "utf8").match(/^members = \[[^\]]+\]/m);
if (!members) throw new Error("Expected an explicit workspace member list");
replace("Cargo.toml", members[0], 'members = ["apps/desktop-gpui"]\nexclude = ["gpui", "gpui_platform_apple"]');
writeFileSync(join(dir, "Cargo.toml"),
  '\n[patch.crates-io]\ngpui = {path = "gpui"}\ngpui_platform_apple = {path = "gpui_platform_apple"}\n',
  { flag: "a" });
replace(app + "/Cargo.toml", 'name = "oxyviewer-gpui"', 'name = "oxyviewer-gpui-mtl"');
for (const name of ["oxy-core", "oxy-media"]) {
  replace(app + "/Cargo.toml", '"../../crates/' + name + '"', JSON.stringify(resolve("crates", name)));
}

// The stamp follows the rendered scene across swaps. Rendering again without
// submitting the scene must not move an old stamp onto the next drawable.
replace("gpui/src/scene.rs", "pub struct Scene {", `pub struct Scene {
    #[doc(hidden)]
    pub oxy_frame: Option<(usize, fn(usize, u8, f64) -> usize)>,`);
replace("gpui/src/scene.rs", "        self.paint_operations.clear();",
  "        self.oxy_frame = None;\n        self.paint_operations.clear();");
writeFileSync(join(dir, "gpui/src/window.rs"), `
impl Window {
    #[doc(hidden)]
    pub fn oxy_stamp(&mut self, key: usize, record: fn(usize, u8, f64) -> usize) {
        self.next_frame.scene.oxy_frame = Some((key, record));
    }
}
`, { flag: "a" });

const submit = "        if self.presents_with_transaction {\n            command_buffer.commit();";
replace("gpui_platform_apple/src/metal_renderer.rs", submit, `        if let Some((key, record)) = scene.oxy_frame {
            let serial = record(key, 0, 0.);
            let rendered = RcBlock::new(move |p: ptr::NonNull<ProtocolObject<dyn MTLCommandBuffer>>| {
                // SAFETY: Metal keeps the command buffer live throughout this callback.
                record(serial, 1, unsafe { p.as_ref() }.GPUEndTime());
            });
            let shown = RcBlock::new(move |p: ptr::NonNull<ProtocolObject<dyn MTLDrawable>>| {
                // SAFETY: The drawable is borrowed only for the duration of its callback.
                record(serial, 2, unsafe { p.as_ref() }.presentedTime());
            });
            // SAFETY: Metal copies the live blocks. Only a function and an integer cross threads.
            unsafe {
                command_buffer.addCompletedHandler(RcBlock::as_ptr(&rendered));
                drawable.addPresentedHandler(RcBlock::as_ptr(&shown));
            }
        }
` + submit);

const src = app + "/src/";
cpSync(new URL("probe.rs", import.meta.url), join(dir, src, "metal_probe.rs"));
replace(src + "main.rs", "mod diagnostics;", "mod diagnostics;\nmod metal_probe;");
const probe = src + "loupe/probe.rs";
replace(probe, "    input: Option<Instant>,", `    input: Option<Instant>,
    host_input: f64,
    host_view: LoupeView,
    visit: usize,`);
const selected = "        let selected = Instant::now();";
replace(probe, selected, "        let host_input = crate::metal_probe::now();\n" + selected);
replace(probe, "            input: None,", `            input: None,
            host_input,
            host_view: LoupeView::Fit,
            visit: usize::from(rapid),`);
const next = "            let mut next_probe = ZoomProbe::new(probe.rapid);";
replace(probe, next, next + `
            if probe.rapid {
                next_probe.visit = probe.visit + 1;
            }`);
const input = "            probe.input = Some(Instant::now());";
replace(probe, input, "            probe.host_input = crate::metal_probe::now();\n" + input);
replace(probe, "        view.input(id);", `        self.host_view = view;
        if !matches!(view, LoupeView::Actual) {
            self.host_input = crate::metal_probe::now();
        }
        view.input(id);`);
replace(probe, "impl ZoomProbe {", `impl ZoomProbe {
    pub(super) fn stamp(&self, window: &mut Window, id: usize, loupe: &Loupe, frame: &geometry::Frame, zoom: bool, photo: bool) {
        if self.input.is_some() || self.rapid {
            let level = match drawn_layer(self.host_view, loupe, frame, zoom, photo) {
                Drawn::Empty => 0,
                Drawn::Base => 1,
                Drawn::Focus => 2,
                Drawn::Target => 3,
            };
            // Zero is the Fit before a timed switch, outside the zoom sequence.
            let view = if self.input.is_some() { self.host_view as u8 } else { 0 };
            crate::metal_probe::stamp(window, id, level, self.host_input, view, self.visit);
        }
    }`);
const layer = "                probe.observe_layer(self.count, &self.loupe, frame, zoom, self.photo.is_some());";
replace(src + "loupe.rs", layer, layer +
  "\n                probe.stamp(window, self.count, &self.loupe, frame, zoom, self.photo.is_some());");

const close = "        self.close_window(window, cx);\n    }\n\n    // Native GPUI allows";
replace(src + "diagnostics.rs", close, `        if crate::metal_probe::snapshot(false) {
            cx.spawn_in(window, async move |this, cx| {
                cx.background_executor().timer(Duration::from_millis(50)).await;
                let _ = this.update_in(cx, |view, window, cx| {
                    crate::metal_probe::snapshot(true);
                    view.close_window(window, cx);
                });
            }).detach();
            return;
        }
` + close);

// Resolve the two local path overrides in the copy, then build with --locked.
const file = join(dir, "Cargo.toml");
for (const pkg of packages(["--manifest-path", file])) {
  if (pkg.name === "oxyviewer-gpui-mtl") continue;
  if (!locked.some(p => p.name === pkg.name && p.version === pkg.version)) {
    throw new Error("Version changed in the measurement build: " + pkg.name);
  }
}
console.log(file);
