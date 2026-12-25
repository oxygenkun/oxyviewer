"use strict";
const { build, photos, budgets, gaps, rechecks = [] } = JSON.parse(document.getElementById("data").textContent);
const $ = (id) => document.getElementById(id);
const names = {
  SONY: "Sony",
  CANON: "Canon",
  NIKON: "Nikon",
  PANASONIC: "LUMIX",
  RICOH: "Ricoh",
  SIGMA: "Sigma",
  FUJIFILM: "Fujifilm",
};
const labels = {
  cameraMake: "品牌",
  cameraModel: "机型",
  iso: "ISO",
  capturedAt: "拍摄时间",
  aperture: "光圈",
  exposureTime: "曝光时间",
  focalLength: "焦距",
  lensMake: "镜头品牌",
  lensModel: "镜头型号",
  exposureCompensation: "曝光补偿",
  colorTemperature: "色温",
  tint: "色偏",
  dynamicRangeOptimizer: "动态范围优化",
  chromaSubsampling: "色度采样",
  releaseMode: "拍摄模式",
  sequenceNumber: "连拍序号",
};
const services = { metadata: "元信息", thumbnail: "缩略图", preview: "稳定预览", full: "全图" };
const groups = { raw: "常见 RAW", jpeg: "JPG", heif: "HIF / HEIF" };
const stages = {
  "single.full": "单图全分辨率",
  "paged.first": "分页首块",
  "paged.scan": "分页遍历",
  "paged.region": "分页后续区域",
};
function stage(key) {
  if (stages[key]) return stages[key];
  const parts = key.split(".");
  return [groups[parts[0]], parts.at(-2) === "first" ? "首次" : "重复", services[parts.at(-1)]]
    .filter(Boolean)
    .join(" · ");
}
function el(tag, text, cls) {
  const node = document.createElement(tag);
  if (text != null) node.textContent = text;
  if (cls) node.className = cls;
  return node;
}
function decimal(x) {
  return typeof x === "number" ? Number(x.toFixed(3)) : (x ?? "—");
}
function button(name, action) {
  const b = el("button", name);
  b.onclick = action;
  return b;
}
function result(r) {
  if (!r.file) return "缺样";
  if (r.render.status !== "passed" || r.metadataErrors.length) return "失败";
  return r.render.renditionDifferences ? "色调差异" : "全部通过";
}
const all = [...photos, ...gaps];
for (const r of all) {
  r.status = result(r);
  r.search = [
    r.model,
    r.file,
    r.capture?.lensModel,
    r.errors?.join(" "),
    r.render?.errors,
    r.metadataErrors?.join(" "),
    r.relatedFile,
  ]
    .join(" ")
    .toLowerCase();
}
const byName = new Map(photos.map((r) => [r.file, r]));
function detailTable(titles, rows) {
  const table = el("table"),
    head = el("tr");
  for (const title of titles) head.append(el("th", title));
  table.append(head);
  for (const row of rows) {
    const tr = el("tr");
    for (const value of row) tr.append(el("td", value ?? "—"));
    table.append(tr);
  }
  return table;
}
function openDetails(r) {
  const node = $("details");
  node.replaceChildren();
  $("title").textContent = r.file || r.model;
  node.append(el("p", [names[r.brand], r.model, r.format, r.status].join("　")));
  if (r.source) {
    const a = el("a", r.file ? "查看样片来源" : "查看规格来源");
    a.href = r.source;
    a.target = "_blank";
    a.rel = "noreferrer";
    node.append(a);
  }
  if (!r.file) {
    const outputs = {
      capture: "直接拍摄",
      "in-camera conversion": "机内转换",
      "camera TIFF": "相机 TIFF，生成方式待核实",
    };
    node.append(el("p", outputs[r.output] || r.output), el("p", r.targetModels));
    if (r.relatedFile && byName.has(r.relatedFile)) {
      node.append(
        el("p", "相近机型的同格式样片"),
        button(r.relatedFile, () => openDetails(byName.get(r.relatedFile))),
      );
    }
  } else {
    if (r.render.renditionDifferences)
      node.append(el("p", "机内图或 FFmpeg 与所选显影路径存在色调差异。", "warn"));
    for (const message of [...r.errors, ...r.metadataErrors, r.render.errors, r.overBudget].filter(
      Boolean,
    ))
      node.append(el("p", message, "bad"));
    if (r.limit) node.append(el("p", r.limit));
    node.append(
      el("h2", "画幅与色差"),
      detailTable(
        ["阶段", "尺寸或误差", "对照"],
        [
          ["缩略图", r.thumbnail, "预览 " + r.preview],
          ["全图", r.full, "EXIF " + (r.orientation ?? "—") + " / 容器旋转 " + (r.rotation ?? "—")],
          ["渲染整图 Δ", decimal(r.render.frameMAE), r.render.frameReference],
          ["渲染局部 Δ", decimal(r.render.regionMAE), r.render.reference],
          ["预览与全图 Δ", decimal(r.transitionMAE), "平均通道差"],
          ["全图 Δ", r.cameraMAE, r.cameraReference],
          ["同文件 Δ", decimal(r.detailMAE), r.detailReference],
          ["读回区域", r.region, "亮度细节比 " + decimal(r.edgeRatio || null)],
          ["原始局部 Δ", r.companionMAE, r.companion],
          ["系统局部 Δ", r.systemMAE, "辅助诊断"],
        ],
      ),
    );
    node.append(
      el("h2", "服务计时 · 毫秒"),
      detailTable(
        ["项目", "首次", "重复"],
        [
          ...Object.entries(services).map(([k, v]) => [v, decimal(r.ms[0][k]), decimal(r.ms[1][k])]),
          ["批量元信息", ...r.batchMs.map(decimal)],
        ],
      ),
    );
    node.append(
      el(
        "p",
        "预览后端 " +
          (r.backend || "—") +
          "　解码 " +
          decimal(r.decode) +
          "　编码写入 " +
          decimal(r.encode) +
          "　像素准备 " +
          decimal(r.pixels),
        "sub",
      ),
    );
    if (r.pages)
      node.append(
        el(
          "p",
          r.pages +
            " 个区域　首块 " +
            decimal(r.firstPage) +
            "　最慢后续区域 " +
            decimal(r.slowestRegion),
        ),
      );
    node.append(
      el("h2", "元信息对照"),
      detailTable(
        ["字段", "检查器", "ExifTool 参考值"],
        Object.entries(r.expected).map(([k, v]) => [labels[k] || k, r.capture[k], v]),
      ),
    );
    node.append(el("p", r.record || ""), el("p", "SHA-256　" + r.hash, "sub"));
  }
  if (!$("panel").open) $("panel").showModal();
  $("panel").scrollTop = 0;
}
function coverage(samples, missing) {
  const native = samples.filter((r) => !r.compatibility);
  const covered = new Set(native.map((r) => JSON.stringify([r.brand, r.group, r.family]))).size;
  const total = covered + missing.length;
  return { covered, total, percent: total ? ((100 * covered) / total).toFixed(1) + "%" : "—" };
}

function populate() {
  const { covered, total, percent } = coverage(photos, gaps);
  $("coverage").append(
    "清单覆盖率　",
    el("b", percent),
    "　" + covered + " / " + total + " 组",
  );
  $("build").textContent = "OXYVIEWER　/　RELEASE　" + build.slice(0, 12);
  const distinct = (key) => [...new Set(all.map((r) => r[key]).filter(Boolean))].sort();
  for (const key of ["brand", "format", "detailReference"]) {
    const select = $(key === "detailReference" ? "reference" : key);
    for (const value of distinct(key))
      select.add(new Option(key === "brand" ? names[value] : value, value));
  }
  for (const key of distinct("brand")) {
    const set = photos.filter((r) => r.brand === key),
      count = set.filter((r) => r.render.status === "passed").length;
    const b = button("", () => {
      $("brand").value = $("brand").value === key ? "" : key;
      render();
    });
    b.dataset.brand = key;
    const bar = el("progress");
    bar.max = set.length || 1;
    bar.value = count;
    const combos = coverage(set, gaps.filter((r) => r.brand === key));
    bar.setAttribute("aria-label", names[key] + " 渲染通过数");
    b.append(
      el("b", names[key]),
      count + " / " + set.length + " 张",
      bar,
      el("small", "覆盖 " + combos.covered + " / " + combos.total + " 组"),
    );
    $("brands").append(b);
  }
  const passed = budgets.filter((r) => r.status === "pass").length;
  $("score").textContent = "全量性能预算　" + passed + " / " + budgets.length + " 项达标";
  for (const scope of new Set(rechecks.map((r) => r.scope))) {
    const key = scope + ".first.preview";
    const full = budgets.find((r) => r.stage === key);
    const runs = rechecks.filter((r) => r.scope === scope);
    const label = groups[scope] + " 首次预览 P95 · ms";
    const line = el("p", label + "　全量 " + decimal(full.p95Ms), "sub");
    for (const [index, run] of runs.entries()) {
      const preview = run.stages.find((r) => r.stage === key);
      line.append("　专项 " + (index + 1) + "　" + decimal(preview.p95Ms));
      if (run.errors) line.append(el("span", "　" + run.errors + " 项异常", "bad"));
    }
    line.append("　预算 " + full.limitMs);
    $("rechecks").append(line);
  }
  for (const r of budgets) {
    const tr = el("tr");
    for (const key of [
      "stage",
      "count",
      "limitMs",
      "p50Ms",
      "p95Ms",
      "p99Ms",
      "p100Ms",
      "aboveLimit",
      "slowest",
    ]) {
      const cell = el("td", key === "stage" ? stage(r[key]) : decimal(r[key]));
      if (key === "p95Ms")
        cell.className = r.status === "pass" ? "ok" : r.status === "fail" ? "bad" : "";
      tr.append(cell);
    }
    $("budgets").append(tr);
  }
}
function stat(id, label, value, cls) {
  const item = el("span");
  item.append(el("b", value, cls), " " + label);
  $(id).append(item);
}
function matches(r) {
  if ($("brand").value && r.brand !== $("brand").value) return false;
  if ($("format").value && r.format !== $("format").value) return false;
  const ref = $("reference").value;
  if (ref === "同次拍摄配对" ? !r.companion?.startsWith("paired ") : ref && ref !== r.detailReference)
    return false;
  if (!r.search.includes($("search").value.trim().toLowerCase())) return false;
  const key = $("status").value;
  switch (key) {
    case "渲染通过":
      return r.render?.status === "passed";
    case "色调差异":
      return r.render?.renditionDifferences;
    case "整图超限":
      return r.errors?.some((e) => e.startsWith("full RGB MAE"));
    case "同文件超限":
      return r.patchFailed;
    case "元信息异常":
      return r.metadataErrors?.length;
    case "分页大图":
      return r.pages;
    case "预览超时":
      return r.overBudget;
    case "仅兼容性":
      return r.compatibility;
    case "近似机型":
      return r.relatedFile;
    default:
      return !key || key === r.status;
  }
}
let sortKey = "cameraMAE",
  direction = -1,
  found = [];
const columns = {
  status: "结果",
  brand: "品牌",
  model: "EXIF 机型 / 目标",
  format: "格式",
  file: "文件名",
  full: "全图尺寸",
  orientation: "EXIF",
  rotation: "旋转",
  transitionMAE: "切换 Δ",
  cameraMAE: "全图 Δ",
  detailMAE: "同文件 Δ",
  metadata: "元信息",
  thumbnail: "缩略图",
  preview: "预览",
  delivery: "全图",
};
function value(r, key) {
  if (key === "brand") return names[r.brand];
  if (key === "delivery") return r.ms?.[0].full;
  if (Object.hasOwn(services, key) && key !== "full") return r.ms?.[$("attempt").selectedIndex][key];
  return r[key];
}
function table() {
  const keys = Object.keys(columns).filter((k) => k !== "delivery" || !$("attempt").selectedIndex);
  const header = el("tr");
  if (!keys.includes(sortKey)) {
    sortKey = "cameraMAE";
    direction = -1;
  }
  for (const k of keys) {
    const head = el("th", null, keys.indexOf(k) < 5 ? "left" : "");
    const label = columns[k] + (k === sortKey ? (direction > 0 ? " ↑" : " ↓") : "");
    if (k === sortKey) head.setAttribute("aria-sort", direction > 0 ? "ascending" : "descending");
    head.append(
      button(label, () => {
        direction = sortKey === k ? -direction : keys.indexOf(k) < 5 ? 1 : -1;
        sortKey = k;
        table();
      }),
    );
    header.append(head);
  }
  $("head").replaceChildren(header);
  found.sort((x, y) => {
    const a = value(x, sortKey),
      b = value(y, sortKey);
    if (a == null || b == null) return Number(a == null) - Number(b == null);
    return a === b ? 0 : (a > b ? 1 : -1) * direction;
  });
  const body = document.createDocumentFragment();
  for (const r of found) {
    const tr = el("tr");
    for (const k of keys) {
      const cell = el("td", null, keys.indexOf(k) < 5 ? "left" : "");
      const v = decimal(value(r, k));
      if (k === "model" || (k === "file" && r.file)) {
        const link = button(v, () => openDetails(r));
        link.title = v;
        cell.append(link);
      } else cell.textContent = v;
      if (k === "status" && r.file)
        cell.classList.add(v === "全部通过" ? "ok" : v === "色调差异" ? "warn" : "bad");
      if ((k === "cameraMAE" && r.cameraMAE > 3) || (k === "detailMAE" && r.patchFailed))
        cell.classList.add("bad");
      tr.append(cell);
    }
    body.append(tr);
  }
  if (!found.length) {
    const tr = el("tr"),
      cell = el("td", "没有匹配的记录");
    cell.colSpan = keys.length;
    tr.append(cell);
    body.append(tr);
  }
  $("body").replaceChildren(body);
  $("grid").scrollTop = 0;
}
function render() {
  found = all.filter(matches);
  for (const b of $("brands").children)
    b.setAttribute("aria-pressed", String($("brand").value === b.dataset.brand));
  const real = found.filter((r) => r.file),
    ok = real.filter((r) => r.render.status === "passed").length;
  $("totals").replaceChildren();
  stat("totals", "实拍文件", real.length, "count");
  stat("totals", "机型组", new Set(real.map((r) => r.brand + "|" + r.group)).size, "count");
  stat("totals", "渲染通过", ok, "count ok");
  stat("totals", "全部通过", real.filter((r) => r.status === "全部通过").length, "count ok");
  stat("totals", "色调差异", real.filter((r) => r.render.renditionDifferences).length, "count warn");
  const failed = real.filter((r) => r.status === "失败").length;
  stat("totals", "失败", failed, failed ? "count bad" : "count");
  stat("totals", "缺样组合", found.length - real.length, "count");
  $("metrics").replaceChildren();
  const stages = ["metadata", "thumbnail", "preview"];
  if (!$("attempt").selectedIndex) stages.push("delivery");
  for (const stage of stages) {
    const times = real.map((r) => value(r, stage)).sort((a, b) => a - b);
    stat(
      "metrics",
      (stage === "delivery" ? "全图（含分页）" : columns[stage]) + " P95 · ms",
      decimal(times[Math.ceil(times.length * 0.95) - 1]),
    );
  }
  table();
}
function csvField(value) {
  const s = String(value ?? "");
  const safe = typeof value === "string" && /^\s*[=+@-]/.test(s) ? "'" + s : s;
  return '"' + safe.replaceAll('"', '""') + '"';
}
$("download").onclick = () => {
  const keys = Object.keys(columns).filter((k) => k !== "delivery" || !$("attempt").selectedIndex);
  const rows = [
    [
      ...keys.map((k) => columns[k]),
      "渲染整图 Δ",
      "渲染局部 Δ",
      "渲染局部参照",
      "原尺寸参照",
      "错误",
      "来源",
      "SHA-256",
    ],
  ];
  for (const r of found) {
    const errors = [...(r.errors || []), ...(r.metadataErrors || []), r.render?.errors]
      .filter(Boolean)
      .join(" | ");
    rows.push([
      ...keys.map((k) => value(r, k)),
      r.render?.frameMAE,
      r.render?.regionMAE,
      r.render?.reference,
      r.detailReference,
      errors,
      r.source,
      r.hash,
    ]);
  }
  const csv = rows.map((row) => row.map(csvField).join(",")).join("\r\n");
  const a = el("a");
  a.href = URL.createObjectURL(new Blob(["\uFEFF", csv], { type: "text/csv;charset=utf-8" }));
  a.download =
    "camera-" + build.slice(0, 12) + ($("attempt").selectedIndex ? "-repeat" : "-first") + ".csv";
  a.click();
  setTimeout(() => URL.revokeObjectURL(a.href), 1000);
};
for (const node of document.querySelectorAll("input,select")) node.oninput = render;
$("reset").onclick = () => {
  for (const node of document.querySelectorAll("select")) node.selectedIndex = 0;
  $("search").value = "";
  sortKey = "cameraMAE";
  direction = -1;
  render();
};
populate();
render();
