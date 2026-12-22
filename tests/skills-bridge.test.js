const assert = require("node:assert/strict");
const test = require("node:test");
const vm = require("node:vm");
const fs = require("node:fs");
const path = require("node:path");

test("Skills bridge forwards the project directory and edited Markdown", async () => {
  let bridge;
  const calls = [];
  const electron = {
    contextBridge: {
      exposeInMainWorld: (_name, value) => {
        bridge = value;
      },
    },
    ipcRenderer: {
      invoke: async (...args) => {
        calls.push(args);
        return { ok: true };
      },
    },
  };
  vm.runInNewContext(fs.readFileSync(path.join(__dirname, "../preload.js"), "utf8"), {
    require: (name) => {
      assert.equal(name, "electron");
      return electron;
    },
    process: { platform: "win32" },
  });
  await bridge.listSkills({ cwd: "C:\\projects\\example" });
  await bridge.writeSkill("helper", "# 步骤\n\n保留正文和换行。\n");
  assert.deepEqual(JSON.parse(JSON.stringify(calls)), [
    ["skills:list", { cwd: "C:\\projects\\example" }],
    ["skills:write", { name: "helper", markdown: "# 步骤\n\n保留正文和换行。\n" }],
  ]);
});
