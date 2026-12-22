// Isolated Memory/Skills window comparison. Never loads the production main process,
// calls a real model, or reads/writes the user's Grok account and settings.
const fs = require("node:fs");
const path = require("node:path");
const project = path.resolve(__dirname, "../..");
const headless = process.argv.includes("--headless-reference");
const mode = headless || process.argv.includes("--reference") ? "reference" : "native";
const fixture = path.join(project, "native/target/library-parity-20261116", mode);
const grokHome = path.join(fixture, "grok-home");
const settingsFile = path.join(fixture, "appdata/grok-desktop/settings.json");
const writeOnce = (file, content) => {
  fs.mkdirSync(path.dirname(file), { recursive: true });
  if (!fs.existsSync(file)) fs.writeFileSync(file, content);
};
const initialSettings = {
  locale: "zh",
  localeChosen: true,
  theme: "light",
  palette: "paper",
  accessMode: "safe",
  checkUpdates: false,
  setupDismissed: true,
  closeToTray: false,
  minimizeToTray: false,
  notifyOnDone: false,
  experienceMemory: true,
  openTabs: [],
  windowBounds: { x: 80, y: 70, width: 1280, height: 800 },
};
writeOnce(settingsFile, JSON.stringify(initialSettings, null, 2));
writeOnce(path.join(grokHome, "config.toml"), "# Isolated UI fixture\n[memory]\nenabled = true\n");
writeOnce(
  path.join(grokHome, "memory/entries.json"),
  JSON.stringify(
    {
      version: 1,
      items: [
        {
          id: "fixture-note",
          type: "note",
          title: "回复偏好",
          body: "回复使用中文。\n保留多行内容。",
          createdAt: "2026-11-16T01:00:00.000Z",
          updatedAt: "2026-11-16T01:00:00.000Z",
        },
        {
          id: "fixture-exp",
          type: "experience",
          title: "窗口状态经验",
          category: "desktop",
          body: "现象：输出完成后状态仍运行。\n根因：结束事件没有释放对应请求。\n做法：匹配轮次并结束状态。",
          createdAt: "2026-11-16T00:00:00.000Z",
          updatedAt: "2026-11-16T00:00:00.000Z",
        },
      ],
    },
    null,
    2,
  ),
);
writeOnce(
  path.join(grokHome, "skills/fixture-guide/SKILL.md"),
  "---\nname: fixture-guide\nshort-description: 隔离测试技能\ndescription: 一份用于逐页对照的说明\n---\n\n# 对照步骤\n\n" +
    Array.from({ length: 55 }, (_, i) => `${i + 1}. 验证正文编辑、滚动与换行。`).join("\n") +
    "\n",
);
writeOnce(
  path.join(fixture, "fake-grok.cjs"),
  `
if (process.argv.includes('--version')) { console.log('grok fixture 1.0'); process.exit(0); }
if (process.argv.includes('--json')) { console.log('[]'); process.exit(0); }
const readline = require('node:readline').createInterface({input:process.stdin});
readline.on('line', line => { const req=JSON.parse(line); if(req.id!=null) process.stdout.write(JSON.stringify({jsonrpc:'2.0',id:req.id,result:{}})+'\\n'); });
`,
);
writeOnce(
  path.join(fixture, "fake-grok.cmd"),
  `@echo off\r\nnode "${path.join(fixture, "fake-grok.cjs")}" %*\r\n`,
);
if (mode === "native") {
  fs.writeFileSync(
    path.join(fixture, "fake-grok.cmd"),
    `@echo off\r\nnode "${path.join(project, "native/scripts/fixture-cli.cjs")}" %*\r\n`,
  );
  if (process.argv.includes("--seed-chat")) {
    const cwd = path.join(fixture, "project");
    fs.mkdirSync(cwd, { recursive: true });
    for (const [id, title] of [
      ["11111111-1111-4111-8111-111111111111", "互调调用方"],
      ["22222222-2222-4222-8222-222222222222", "互调被调方"],
    ]) {
      const dir = path.join(grokHome, "sessions", id);
      fs.mkdirSync(dir, { recursive: true });
      fs.writeFileSync(
        path.join(dir, "summary.json"),
        JSON.stringify({
          info: { id, cwd },
          generated_title: title,
          created_at: "2026-11-16T00:00:00Z",
          num_chat_messages: 2,
          current_model_id: "grok-4.7",
          reasoning_effort: "high",
        }),
      );
      writeOnce(
        path.join(dir, "chat_history.jsonl"),
        JSON.stringify({
          type: "user",
          content: "隔离验证会话",
          created_at: "2026-11-16T00:00:00Z",
        }) +
          "\n" +
          JSON.stringify({
            type: "assistant",
            content: "已准备好离线验证。",
            created_at: "2026-11-16T00:00:01Z",
          }) +
          "\n",
      );
    }
  }
  if (process.argv.includes("--seed-navigation")) {
    const id = "33333333-3333-4333-8333-333333333333";
    const cwd = path.join(fixture, "project");
    const dir = path.join(grokHome, "sessions", id);
    const now = new Date().toISOString();
    const history = Array.from({ length: 12 }, (_, i) => [
      { type: "user", content: `历史问题 ${i + 1}`, created_at: now },
      { type: "assistant", content: `历史回复 ${i + 1} · 文件见 src/example.txt`, created_at: now },
    ]).flat();
    writeOnce(
      path.join(dir, "summary.json"),
      JSON.stringify({
        info: { id, cwd },
        generated_title: "历史与计划核对",
        created_at: now,
        num_chat_messages: history.length,
        current_model_id: "grok-4.7",
        reasoning_effort: "high",
      }),
    );
    writeOnce(
      path.join(dir, "chat_history.jsonl"),
      history.map((row) => JSON.stringify(row)).join("\n") + "\n",
    );
    writeOnce(
      path.join(dir, "desktop-plan.json"),
      JSON.stringify({
        entries: [
          { content: "读取旧记录", status: "completed" },
          { content: "核对历史定位", status: "in_progress" },
          { content: "确认结束状态", status: "pending" },
        ],
      }),
    );
    writeOnce(
      path.join(dir, "subagents/fixture-agent/meta.json"),
      JSON.stringify({
        subagent_id: "fixture-agent",
        description: "历史检查",
        status: "completed",
        started_at: now,
        completed_at: now,
      }),
    );
    writeOnce(
      path.join(dir, "subagents/fixture-agent/output.json"),
      JSON.stringify({ output: "子代理已完成隔离检查。" }),
    );
    writeOnce(path.join(cwd, "src/example.txt"), "这是隔离测试文件。\n");
    const current = JSON.parse(fs.readFileSync(settingsFile, "utf8"));
    fs.writeFileSync(
      settingsFile,
      JSON.stringify({ ...current, lastActiveId: id, openTabs: [id] }, null, 2),
    );
  }
  if (process.argv.includes("--seed-recovered")) {
    const id = "44444444-4444-4444-8444-444444444444";
    const dir = path.join(grokHome, "sessions", id);
    const cwd = path.join(fixture, "project");
    const now = new Date().toISOString();
    const rows = Array.from({ length: 12 }, (_, at) => [
      { type: "user", content: `恢复问题 ${at + 1}`, created_at: now },
      { type: "assistant", content: `恢复回复 ${at + 1}`, created_at: now },
    ]).flat();
    fs.mkdirSync(dir, { recursive: true });
    fs.writeFileSync(
      path.join(dir, "summary.json"),
      JSON.stringify({
        info: { id, cwd },
        generated_title: "压缩历史恢复核对",
        created_at: now,
        num_chat_messages: rows.length,
        current_model_id: "grok-4.7",
        reasoning_effort: "high",
      }),
    );
    fs.writeFileSync(
      path.join(dir, "chat_history.jsonl"),
      rows
        .slice(-6)
        .map((row) => JSON.stringify(row))
        .join("\n") + "\n",
    );
    fs.writeFileSync(
      path.join(dir, "updates.jsonl"),
      rows
        .map((row, at) =>
          JSON.stringify({
            created_at: now,
            params: {
              sessionId: id,
              _meta: { eventId: `recovered-${at}` },
              update: {
                sessionUpdate: row.type === "user" ? "user_message_chunk" : "agent_message_chunk",
                content: { type: "text", text: row.content },
              },
            },
          }),
        )
        .join("\n") + "\n",
    );
    const settings = JSON.parse(fs.readFileSync(settingsFile, "utf8"));
    settings.lastActiveId = id;
    settings.openTabs = [id];
    fs.writeFileSync(settingsFile, JSON.stringify(settings, null, 2));
  }
}
const isolatedEnv = {
  ...process.env,
  GROK_HOME: grokHome,
  APPDATA: path.join(fixture, "appdata"),
  USERPROFILE: path.join(fixture, "user"),
  HOME: path.join(fixture, "user"),
  GROK_CLI: path.join(fixture, "fake-grok.cmd"),
};
fs.mkdirSync(isolatedEnv.USERPROFILE, { recursive: true });

if (process.argv.includes("--seed")) {
  console.log(JSON.stringify({ mode, fixture }));
} else if (mode === "native") {
  const child = require("node:child_process").spawn(
    path.join(project, "native/target/debug/grok-native.exe"),
    [],
    {
      cwd: fixture,
      env: isolatedEnv,
      windowsHide: true,
      detached: true,
      stdio: [
        "ignore",
        fs.openSync(path.join(fixture, "stdout.log"), "a"),
        fs.openSync(path.join(fixture, "stderr.log"), "a"),
      ],
    },
  );
  child.unref();
  console.log(JSON.stringify({ mode, pid: child.pid, fixture }));
} else {
  Object.assign(process.env, isolatedEnv);
  require("node:os").homedir = () => isolatedEnv.USERPROFILE;
  const memory = require(path.join(project, "src/memory"));
  const skills = require(path.join(project, "src/skills"));
  const readSettings = () => JSON.parse(fs.readFileSync(settingsFile, "utf8"));
  const handlers = {
    "settings:get": () => ({
      desktop: readSettings(),
      grok: {},
      models: [],
      grokHome,
      systemLocale: "zh-CN",
    }),
    "settings:saveDesktop": (patch) => {
      const settings = { ...readSettings(), ...patch };
      fs.writeFileSync(settingsFile, JSON.stringify(settings, null, 2));
      return settings;
    },
    "app:info": () => ({
      grokCli: "isolated-fixture",
      grokHome,
      desktopVersion: "0.2.26",
      memoryEnabled: memory.isEnabledInConfig(),
    }),
    "app:diagnose": () => ({
      cli: path.join(fixture, "fake-grok.cmd"),
      cliExists: true,
      cliVersion: "grok fixture 1.0",
      loggedIn: false,
      authHint: "未找到登录凭据",
      loginHint: "在终端执行：grok login  （或 grok login --oauth）",
      grokHome,
      desktopVersion: "0.2.26",
      ok: false,
    }),
    "app:checkUpdate": () => ({ current: "0.2.26", update: false }),
    "sessions:list": () => [],
    "wallpaper:list": () => [],
    "commands:list": () => ({ commands: [] }),
    "account:usage": () => ({}),
    "account:profile": () => ({}),
    "app:isOccluded": () => false,
    "memory:list": () => memory.listMemoryFiles(),
    "memory:listEntries": (opts) => memory.listEntries(opts),
    "memory:upsertEntry": (entry) => memory.upsertEntry(entry),
    "memory:deleteEntry": (id) => memory.deleteEntry(id),
    "memory:setEnabled": (enabled) => memory.setEnabled(enabled),
    "skills:list": (opts) => skills.listSkills(opts?.cwd),
    "skills:read": (name) => skills.readSkill(name),
    "skills:create": (value) => skills.createSkill(value),
    "skills:write": (value) => skills.writeSkill(value.name, value.markdown),
  };
  if (headless) {
    const pages = process.argv.slice(process.argv.indexOf("--headless-reference") + 1);
    require("./reference-renderer-fixture.cjs")
      .capture({ project, fixture, handlers, pages })
      .catch((error) => {
        console.error(error.message);
        process.exitCode = 1;
      });
  } else {
    const { app, BrowserWindow, ipcMain, Menu } = require("electron");
    app.setPath("userData", path.join(fixture, "electron-cache"));
    for (const match of fs
      .readFileSync(path.join(project, "preload.js"), "utf8")
      .matchAll(/ipcRenderer\.invoke\("([^"]+)"/g)) {
      const channel = match[1];
      ipcMain.handle(channel, (_event, ...args) =>
        handlers[channel] ? handlers[channel](...args) : { ok: true },
      );
    }
    app.whenReady().then(async () => {
      Menu.setApplicationMenu(null);
      const window = new BrowserWindow({
        width: 1280,
        height: 800,
        minWidth: 800,
        minHeight: 520,
        title: "Electron 页面对照（隔离数据）",
        autoHideMenuBar: true,
        webPreferences: {
          preload: path.join(project, "preload.js"),
          contextIsolation: true,
          nodeIntegration: false,
          sandbox: true,
        },
      });
      window.on("page-title-updated", (event) => event.preventDefault());
      await window.loadFile(path.join(project, "renderer/index.html"));
      console.log(JSON.stringify({ mode, pid: process.pid, fixture }));
    });
    app.on("window-all-closed", () => app.quit());
  }
}
