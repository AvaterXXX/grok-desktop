// Run the current renderer and CSS with isolated, read-only IPC answers.
const fs = require("node:fs");
const path = require("node:path");
const http = require("node:http");
const { spawn } = require("node:child_process");
const { once } = require("node:events");

const mime = {
  ".js": "text/javascript",
  ".css": "text/css",
  ".html": "text/html",
  ".svg": "image/svg+xml",
  ".png": "image/png",
  ".jpg": "image/jpeg",
  ".webp": "image/webp",
  ".ico": "image/x-icon",
};
const library = new Set(["chat", "memory", "skills", "plugins"]);
const settings = new Set([
  "profile",
  "general",
  "appearance",
  "model",
  "permissions",
  "privacy",
  "mcp",
  "automation",
  "about",
]);
const section = new Set(["settings-memory", "settings-skills", "settings-plugins"]);

async function capture({ project, fixture, handlers, pages }) {
  if (!pages.length) pages = ["chat", "memory", "skills", "about"];
  if (pages.some((page) => !library.has(page) && !settings.has(page) && !section.has(page)))
    throw new Error("Unknown reference page");
  const preload = fs.readFileSync(path.join(project, "preload.js"), "utf8");
  const source = fs.readFileSync(path.join(project, "renderer/index.html"), "utf8");
  const answers = {};
  const reads = /\b(?:list|get|read|appInfo|diagnose|checkUpdate|account|isOccluded)[A-Za-z]*/;
  for (const [, name, channel] of preload.matchAll(
    /^\s+(\w+):[^;\r\n]*?ipcRenderer\.invoke\("([^"]+)"/gm,
  )) {
    if (reads.test(name) && handlers[channel]) answers[name] = handlers[channel]();
  }
  Object.assign(answers, {
    listInstalledPlugins: [],
    listAvailablePlugins: { plugins: [] },
    listMcp: [],
    listHooks: [],
  });
  const bridge = `
    const answers = ${JSON.stringify(answers)};
    window.grokDesktop = new Proxy({}, { get(_, method) {
      if (method === 'platform') return 'win32';
      if (method.startsWith('on')) return () => () => {};
      return async () => answers[method] ?? {};
    }});
  `;
  const route = `
    const page = new URLSearchParams(location.search).get('page');
    setTimeout(() => {
      if (['chat', 'memory', 'skills', 'plugins'].includes(page)) switchView(page);
      else { switchView('settings'); showSettingsPanel(page.replace(/^settings-/, '')); }
    }, 200);
  `;
  const html = source
    .replace(
      '<script src="boot.js">',
      '<script src="fixture-bridge.js"></script><script src="boot.js">',
    )
    .replace("</body>", '<script src="fixture-route.js"></script></body>');
  const server = http.createServer((req, res) => {
    const name = new URL(req.url, "http://127.0.0.1").pathname;
    if (name === "/renderer/index.html")
      return res.writeHead(200, { "Content-Type": "text/html; charset=utf-8" }).end(html);
    if (name === "/renderer/fixture-bridge.js" || name === "/renderer/fixture-route.js") {
      return res
        .writeHead(200, { "Content-Type": "text/javascript; charset=utf-8" })
        .end(name.endsWith("bridge.js") ? bridge : route);
    }
    if (
      !/^\/(renderer|src|assets)\/[A-Za-z0-9/_.-]+$/.test(name) ||
      name.split("/").includes("..") ||
      !mime[path.extname(name)]
    ) {
      return res.writeHead(404).end();
    }
    let content;
    try {
      content = fs.readFileSync(path.join(project, name.slice(1)));
    } catch {
      return res.writeHead(404).end();
    }
    res.writeHead(200, { "Content-Type": mime[path.extname(name)] }).end(content);
  });
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  try {
    const chrome = path.join(process.env.ProgramFiles, "Google/Chrome/Application/chrome.exe");
    for (const page of pages) {
      const png = path.join(fixture, `renderer-${page}.png`);
      const before = fs.statSync(png, { throwIfNoEntry: false })?.mtimeMs;
      const child = spawn(
        chrome,
        [
          "--headless",
          "--disable-gpu",
          "--disable-extensions",
          "--disable-background-networking",
          "--no-first-run",
          "--no-default-browser-check",
          `--user-data-dir=${path.join(fixture, "headless-profile")}`,
          "--virtual-time-budget=1000",
          "--window-size=1280,800",
          `--screenshot=${png}`,
          `http://127.0.0.1:${server.address().port}/renderer/index.html?page=${page}`,
        ],
        { windowsHide: true, stdio: ["ignore", "ignore", "ignore"] },
      );
      const timeout = setTimeout(() => child.kill(), 15000);
      let code;
      try {
        [code] = await once(child, "exit");
      } finally {
        clearTimeout(timeout);
      }
      const after = fs.statSync(png, { throwIfNoEntry: false })?.mtimeMs;
      if (code !== 0 || after == null || after === before)
        throw new Error(`Reference renderer failed on ${page} (exit ${code})`);
      console.log(png);
    }
  } finally {
    server.close();
  }
}

module.exports = { capture };
