// Keep the native UI's translated content identical to the Electron renderer.
// Development/build tool only; the native executable embeds the resulting JSON.
const fs = require("node:fs");
const path = require("node:path");
const root = path.resolve(__dirname, "../..");
require(path.join(root, "src/locale.js"));
require(path.join(root, "src/zh-hant.js"));
require(path.join(root, "renderer/i18n.js"));
const commands = require(path.join(root, "src/commands-zh.js"));
for (const [name, data] of [
  ["ui-catalog", globalThis.GrokI18n.STRINGS],
  [
    "slash-catalog",
    {
      commands: commands.commandsForRenderer([]),
      groups: commands.GROUP_META,
      order: commands.GROUP_ORDER,
    },
  ],
]) {
  const output = path.join(root, `native/crates/grok-native/resources/${name}.json`);
  const content = JSON.stringify(data, null, 2) + "\n";
  if (process.argv.includes("--check")) {
    if (
      !fs.existsSync(output) ||
      fs.readFileSync(output, "utf8").replace(/\r\n/g, "\n") !== content
    ) {
      throw new Error(`${name}.json is stale; run node native/scripts/sync-ui-catalog.cjs`);
    }
  } else {
    fs.mkdirSync(path.dirname(output), { recursive: true });
    fs.writeFileSync(output, content);
  }
}
