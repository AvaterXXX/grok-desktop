const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");

test("reopened tool stdout is text, including non-ASCII bytes", () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "grok-tool-text-"));
  const dir = path.join(root, "session");
  fs.mkdirSync(dir);
  const packet = {
    timestamp: 1789717339,
    method: "session/update",
    params: {
      update: {
        sessionUpdate: "tool_call_update",
        toolCallId: "t1",
        status: "completed",
        content: [{ type: "content", content: { type: "text", text: "found 1" } }],
        rawOutput: {
          type: "GrepSearch",
          stdout: [60, 119, 228, 184, 173],
        },
      },
    },
  };
  fs.writeFileSync(path.join(dir, "updates.jsonl"), JSON.stringify(packet) + "\n");
  try {
    const sessions = require("../src/sessions");
    const rows = sessions.loadUpdateHistoryPreview(dir);
    const tool = rows.find((row) => row.role === "tool");
    assert.equal(tool.rawOutput, "<w中");
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});
