const http = require("http");
const fs = require("fs");
const path = require("path");

const ROOT = path.resolve(__dirname, "..", "..");
const PAGE = path.join(__dirname, "index.html");
const STATUS = path.join(__dirname, "status.json");
const PORT = 8765;

const DEFAULTS = {
  "renderer/index.html": {
    status: "partial",
    pin: true,
    rust: ["native/crates/grok-native/src/shell.rs"],
    note: "聊天、侧栏、顶栏、设置的骨架在 shell.rs。这一轮补侧栏拖动手柄，顶栏「子代理」「计划」不再被标签挤掉。",
  },
  "renderer/app.js": {
    status: "partial",
    pin: true,
    rust: ["native/crates/grok-native/src/shell.rs"],
    note: "交互大多在 shell.rs。发送、右键、模型和侧栏已经接上一部分，整份 app.js 还没逐函数搬完。",
  },
  "renderer/styles.css": {
    status: "partial",
    rust: ["native/crates/grok-native/src/shell.rs"],
    note: "颜色和间距写在绘制里，不是同一份 CSS。侧栏默认宽 336，拖动范围 280–480。",
  },
  "renderer/polish.css": {
    status: "todo",
    rust: ["native/crates/grok-native/src/shell.rs"],
    note: "抛光样式还没逐条对照。",
  },
  "renderer/boot.js": {
    status: "partial",
    pin: true,
    rust: ["native/crates/grok-native/src/shell.rs", "native/crates/grok-native/src/desktop.rs"],
    note: "启动会读设置。Electron 把侧栏宽度放在 localStorage。GPU 这一轮只留在窗口内存，不改 settings.json。",
  },
  "renderer/a11y.js": { status: "todo", rust: [], note: "跳过链接和读屏标签还没搬。" },
  "renderer/composer-model.js": {
    status: "partial",
    rust: [
      "native/crates/grok-native/src/shell.rs",
      "native/crates/grok-native/src/slash.rs",
      "native/crates/grok-native/src/input.rs",
    ],
    note: "输入框、斜杠菜单、访问模式和模型菜单有了。插队和附件还没接。",
  },
  "renderer/history-model.js": {
    status: "partial",
    rust: ["native/crates/grok-native/src/history.rs"],
    note: "历史行、思考折叠和工具分组已有；可加载更早对话，不再把正文截到 1800 字。历史解析仍未逐项对齐。",
  },
  "renderer/i18n.js": {
    status: "partial",
    rust: ["native/crates/grok-native/src/shell.rs"],
    note: "中文文案散在各个模块，没有单独的语言表。",
  },
  "renderer/markdown.js": {
    status: "partial",
    rust: ["native/crates/grok-native/src/markdown.rs"],
    note: "标题、段落、代码块和表格有绘制。还没逐条对上样式。",
  },
  "renderer/markdown-preview.js": {
    status: "partial",
    rust: ["native/crates/grok-native/src/markdown.rs"],
    note: "对话里的 markdown 有。单独的预览页还没做。",
  },
  "renderer/session-store.js": {
    status: "partial",
    rust: ["native/crates/grok-native/src/sessions.rs"],
    note: "会话列表和删除走同一套会话目录。",
  },
  "renderer/sidebar-model.js": {
    status: "partial",
    rust: ["native/crates/grok-native/src/sidebar.rs", "native/crates/grok-native/src/projects.rs"],
    note: "项目分组和会话行有。宽度拖拽这一轮加在 shell.rs。",
  },
  "renderer/stream-model.js": {
    status: "partial",
    rust: ["native/crates/grok-native/src/acp.rs"],
    note: "助手、思考和工具的流式片段按会话隔离；支持停止。插话、队列和完整附件流程仍未移植。",
  },
  "renderer/time-format.js": {
    status: "partial",
    rust: ["native/crates/grok-native/src/time_format.rs"],
    note: "时间格式有对照模块，还没逐函数打对号。",
  },
  "renderer/tool-presentation.js": {
    status: "partial",
    rust: ["native/crates/grok-native/src/tools.rs"],
    note: "工具卡片有。分组默认收起。输出按原文逐行画，不再把空格折掉。",
  },
  "main.js": {
    status: "partial",
    pin: true,
    rust: [
      "native/crates/grok-native/src/main.rs",
      "native/crates/grok-native/src/desktop.rs",
      "native/crates/grok-native/src/acp.rs",
    ],
    note: "窗口、设置和部分 IPC 有对照。Electron 主进程还在，没有改它。",
  },
  "preload.js": {
    status: "todo",
    rust: [],
    note: "GPU 窗口没有 Electron preload。这里的能力还没逐条落到 Rust。",
  },
  "src/acp.js": {
    status: "partial",
    pin: true,
    rust: ["native/crates/grok-native/src/acp.rs"],
    note: "stdio、session/load、session/prompt、轮次结束和审批选择已接入；插话、完整附件和其它协议能力仍未对齐。",
  },
  "src/acp-events.js": {
    status: "partial",
    rust: ["native/crates/grok-native/src/acp.rs"],
    note: "会话更新里的助手、思考、工具事件有。",
  },
  "src/sessions.js": {
    status: "partial",
    rust: ["native/crates/grok-native/src/sessions.rs", "native/crates/grok-native/src/desktop.rs"],
    note: "列表、打开、重命名、删除走同一套会话文件。",
  },
  "src/settings.js": {
    status: "partial",
    rust: ["native/crates/grok-native/src/desktop.rs"],
    note: "会读 settings.json。写入目前有访问模式、模型和置顶归档。其余开关还没接。",
  },
  "src/usage.js": {
    status: "partial",
    rust: ["native/crates/grok-native/src/usage.rs"],
    note: "顶栏只画已经读到的用量。不编造限额数字。",
  },
  "src/goal-state.js": {
    status: "partial",
    pin: true,
    rust: ["native/crates/grok-native/src/work.rs"],
    note: "计划和子代理从磁盘读。完成的子代理留在列表里，角标只数进行中。不写假的目标文件。",
  },
  "src/project-dirs.js": {
    status: "partial",
    rust: ["native/crates/grok-native/src/projects.rs"],
    note: "项目目录可以附加。",
  },
  "src/skills.js": {
    status: "partial",
    rust: ["native/crates/grok-native/src/library.rs"],
    note: "技能列表有一页。",
  },
  "src/memory.js": {
    status: "partial",
    rust: ["native/crates/grok-native/src/library.rs"],
    note: "记忆列表有一页。",
  },
  "src/plugins.js": {
    status: "partial",
    rust: ["native/crates/grok-native/src/shell.rs"],
    note: "插件页有入口，内容还没接上。",
  },
  "src/model-info.js": {
    status: "partial",
    rust: [
      "native/crates/grok-native/src/model_info.rs",
      "native/crates/grok-native/src/desktop.rs",
    ],
    note: "模型名单和思考档位有。",
  },
  "src/model-preference.js": {
    status: "partial",
    rust: ["native/crates/grok-native/src/desktop.rs"],
    note: "当前模型和思考档会写进 summary.json 和 config.toml。",
  },
  "src/commands-zh.js": {
    status: "partial",
    rust: ["native/crates/grok-native/src/slash.rs"],
    note: "斜杠命令菜单有。/goal 放进输入框，并在工具条画出 /goal · 目标模式。",
  },
  "src/diff.js": {
    status: "partial",
    rust: ["native/crates/grok-native/src/diff.rs"],
    note: "差异模块在，还没逐函数打对号。",
  },
  "src/diagnostics.js": {
    status: "partial",
    pin: true,
    rust: ["native/crates/grok-native/src/cli.rs"],
    note: "CMD 旁的文字来自 grok --version。探测 4 秒，跳过只有目录的那一行。",
  },
  "src/locale.js": {
    status: "partial",
    rust: ["native/crates/grok-native/src/desktop.rs"],
    note: "跟 settings.json 的 locale。",
  },
  "src/search.js": {
    status: "partial",
    rust: ["native/crates/grok-native/src/shell.rs"],
    note: "侧栏标题过滤有。全文检索还没对齐。",
  },
  "src/locate-path.js": {
    status: "partial",
    rust: ["native/crates/grok-native/src/paths.rs"],
    note: "路径模块在，还没逐函数打对号。",
  },
  "src/security.js": { status: "todo", rust: [], note: "路径审批还没搬。" },
  "src/file-preview.js": { status: "todo", rust: [], note: "文件预览还没搬。" },
  "src/file-store.js": { status: "todo", rust: [], note: "附件存储还没搬。" },
  "src/hooks.js": { status: "todo", rust: [], note: "钩子还没搬。" },
  "src/mcp.js": { status: "todo", rust: [], note: "MCP 还没搬。" },
  "src/cli-update.js": { status: "todo", rust: [], note: "CLI 更新还没搬。" },
  "src/app-icon.js": { status: "todo", rust: [], note: "图标切换还没搬。" },
  "src/context-usage.js": { status: "todo", rust: [], note: "不编造上下文百分比，这一份还没接。" },
  "src/platform.js": { status: "todo", rust: [], note: "平台差异还没搬。" },
  "src/zh-hant.js": { status: "todo", rust: [], note: "繁体转换还没搬。" },
  "package.json": {
    status: "hold",
    rust: ["native/crates/grok-native/Cargo.toml"],
    note: "Electron 版本保持 0.2.26。这一轮不改版本号，也不打包。",
  },
};

function readStatus() {
  try {
    const raw = JSON.parse(fs.readFileSync(STATUS, "utf8"));
    return {
      working: String(raw.working || ""),
      overrides: raw.overrides && typeof raw.overrides === "object" ? raw.overrides : {},
    };
  } catch {
    return { working: "", overrides: {} };
  }
}

function lineCount(full) {
  const text = fs.readFileSync(full);
  if (text.length === 0) return 0;
  let n = 1;
  for (let i = 0; i < text.length; i++) if (text[i] === 10) n++;
  if (text[text.length - 1] === 10) n--;
  return n;
}

function walk(dir, exts, out) {
  if (!fs.existsSync(dir)) return;
  for (const name of fs.readdirSync(dir)) {
    if (name === "node_modules" || name === "target") continue;
    const full = path.join(dir, name);
    const st = fs.statSync(full);
    if (st.isDirectory()) walk(full, exts, out);
    else if (exts.includes(path.extname(name).toLowerCase())) out.push(full);
  }
}

function rel(full) {
  return path.relative(ROOT, full).split(path.sep).join("/");
}

function listedFiles() {
  const found = [];
  walk(path.join(ROOT, "renderer"), [".js", ".html", ".css"], found);
  for (const name of ["main.js", "preload.js", "package.json"]) {
    const full = path.join(ROOT, name);
    if (fs.existsSync(full)) found.push(full);
  }
  walk(path.join(ROOT, "src"), [".js"], found);
  walk(path.join(ROOT, "tests"), [".js", ".html"], found);
  walk(path.join(ROOT, "scripts"), [".js"], found);
  walk(path.join(ROOT, "native", "crates", "grok-native", "src"), [".rs"], found);
  for (const extra of [
    path.join(ROOT, "native", "Cargo.toml"),
    path.join(ROOT, "native", "crates", "grok-native", "Cargo.toml"),
  ]) {
    if (fs.existsSync(extra)) found.push(extra);
  }
  return found;
}

function sideOf(id) {
  if (id.startsWith("renderer/")) return "frontend";
  if (id.startsWith("src/") || id === "main.js" || id === "preload.js") return "backend";
  if (id.startsWith("tests/")) return "test";
  if (id.startsWith("scripts/")) return "script";
  if (id.endsWith(".rs") || id.endsWith("Cargo.toml") || id === "package.json")
    return id === "package.json" ? "meta" : "rust";
  return "meta";
}

function catalog() {
  const { working, overrides } = readStatus();
  const files = [];
  const seen = new Set();
  for (const full of listedFiles()) {
    const id = rel(full);
    if (seen.has(id)) continue;
    seen.add(id);
    const base = DEFAULTS[id] || {};
    const over = overrides[id] || {};
    const spec = { ...base, ...over };
    const side = sideOf(id);
    const rust = Array.isArray(spec.rust) ? spec.rust : [];
    files.push({
      path: id,
      side,
      lines: lineCount(full),
      status: spec.status || (side === "rust" ? "module" : "todo"),
      pin: Boolean(spec.pin),
      note:
        spec.note ||
        (id.startsWith("tests/")
          ? "Node 测试还在原处。Rust 侧还没有这一份的对照测试。"
          : id.startsWith("scripts/")
            ? "脚本还在原处。"
            : id.endsWith(".rs")
              ? "这是 Rust 模块。"
              : "还没对照。"),
      rust: rust.filter((item) => typeof item === "string"),
    });
  }
  const byPath = new Map(files.map((file) => [file.path, file]));
  for (const file of files) {
    file.rust = file.rust.map((item) => ({
      path: item,
      lines: byPath.get(item) ? byPath.get(item).lines : 0,
    }));
  }
  for (const file of files) {
    if (file.side !== "rust") continue;
    const used = files
      .filter((other) => other.rust.some((item) => item.path === file.path))
      .map((other) => other.path);
    file.usedBy = used;
    if (!DEFAULTS[file.path] && !(overrides[file.path] && overrides[file.path].note)) {
      file.note = used.length
        ? "对照这些 Electron 文件：" + used.slice(0, 6).join("、")
        : "Rust 模块。还没有单独的 Electron 文件指过来。";
    }
  }
  const rank = { frontend: 0, backend: 1, test: 2, script: 3, meta: 4, rust: 5 };
  files.sort(
    (a, b) =>
      Number(b.pin) - Number(a.pin) || rank[a.side] - rank[b.side] || a.path.localeCompare(b.path),
  );
  const counted = files.filter(
    (file) => file.status === "done" || file.status === "partial" || file.status === "todo",
  );
  return {
    working,
    updated: new Date().toISOString(),
    total: counted.length,
    done: counted.filter((file) => file.status === "done").length,
    partial: counted.filter((file) => file.status === "partial").length,
    todo: counted.filter((file) => file.status === "todo").length,
    hold: files.filter((file) => file.status === "hold").length,
    modules: files.filter((file) => file.status === "module").length,
    files,
  };
}

function resolveListed(id) {
  const clean = String(id || "")
    .split("\\")
    .join("/");
  if (!clean || clean.includes("..")) return null;
  const row = catalog().files.find((file) => file.path === clean);
  if (!row) return null;
  const full = path.resolve(ROOT, ...clean.split("/"));
  const relative = path.relative(ROOT, full);
  if (!relative || relative.startsWith("..") || path.isAbsolute(relative)) return null;
  if (!fs.existsSync(full) || !fs.statSync(full).isFile()) return null;
  return full;
}

function readSlice(id, offset, limit) {
  const full = resolveListed(id);
  if (!full) return null;
  const text = fs.readFileSync(full, "utf8");
  const lines = text.split(/\r?\n/);
  if (lines.length && lines[lines.length - 1] === "" && text.endsWith("\n")) lines.pop();
  const size = Math.max(20, Math.min(160, Number(limit) || 120));
  const start = Math.max(1, Number(offset) || 1);
  const end = Math.min(lines.length, start + size - 1);
  return {
    path: id,
    lines: lines.length,
    offset: start,
    end,
    text: lines.slice(start - 1, end).join("\n"),
  };
}

function send(res, code, type, body) {
  res.writeHead(code, {
    "Content-Type": type,
    "Cache-Control": "no-store",
  });
  res.end(body);
}

const server = http.createServer((req, res) => {
  const url = new URL(req.url, "http://127.0.0.1");
  if (url.pathname === "/api/state") {
    send(res, 200, "application/json; charset=utf-8", JSON.stringify(catalog()));
    return;
  }
  if (url.pathname === "/api/code") {
    const slice = readSlice(
      url.searchParams.get("path"),
      url.searchParams.get("offset"),
      url.searchParams.get("limit"),
    );
    if (!slice) {
      send(res, 404, "application/json; charset=utf-8", JSON.stringify({ error: "没有这个文件" }));
      return;
    }
    send(res, 200, "application/json; charset=utf-8", JSON.stringify(slice));
    return;
  }
  if (url.pathname === "/" || url.pathname === "/index.html") {
    send(res, 200, "text/html; charset=utf-8", fs.readFileSync(PAGE));
    return;
  }
  send(res, 404, "text/plain; charset=utf-8", "没有这个页面");
});

server.listen(PORT, "127.0.0.1", () => {
  console.log("PORT_READY http://127.0.0.1:" + PORT + "/");
});
