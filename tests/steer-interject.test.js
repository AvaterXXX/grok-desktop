const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const { AcpClient } = require("../src/acp");
const { validateIpcRequest } = require("../src/security");

function transport() {
  const client = new AcpClient({ cliPath: "grok", cwd: process.cwd() });
  const writes = [];
  client.sessionId = "s";
  client.started = true;
  client.proc = {
    stdin: { writable: true, write: (line) => writes.push(JSON.parse(line)) },
    kill: () => {},
  };
  return { client, writes };
}

test("interject adds text to the running turn without cancelling it", async () => {
  const { client, writes } = transport();
  const pending = client.prompt("keep going");
  const steered = client.interject("also check the edge");
  const req = writes.at(-1);
  assert.equal(req.method, "_x.ai/interject");
  assert.deepEqual(req.params, { sessionId: "s", text: "also check the edge" });
  assert.equal(
    writes.some((item) => item.method === "session/cancel"),
    false,
  );
  assert.equal(client.promptCount, 1);
  assert.equal(client.isBusy(), true);
  client.onLine(JSON.stringify({ id: req.id, result: { accepted: true } }));
  assert.deepEqual(await steered, { ok: true, result: { accepted: true } });
  assert.equal(client.promptCount, 1);
  assert.equal(client.isBusy(), true);
  client.onLine(JSON.stringify({ id: writes[0].id, result: { stopReason: "end_turn" } }));
  await pending;
  assert.equal(client.isBusy(), false);
  client.dispose();
});

test("an unsupported interject leaves the running turn alone", async () => {
  const { client, writes } = transport();
  const pending = client.prompt("keep going");
  const steered = client.interject("follow up");
  const req = writes.at(-1);
  client.onLine(
    JSON.stringify({ id: req.id, error: { code: -32601, message: "Method not found" } }),
  );
  assert.deepEqual(await steered, { ok: false, unsupported: true });
  assert.equal(
    writes.some((item) => item.method === "session/cancel"),
    false,
  );
  assert.equal(client.isBusy(), true);
  client.onLine(JSON.stringify({ id: writes[0].id, result: {} }));
  await pending;
  client.dispose();
});

test("session:interject accepts text and rejects an empty note", () => {
  assert.doesNotThrow(() =>
    validateIpcRequest("session:interject", [{ sessionId: "abc-123", text: "继续看这个" }]),
  );
  assert.throws(
    () => validateIpcRequest("session:interject", [{ sessionId: "abc-123", text: "   " }]),
    /required/,
  );
});

test("mid-turn send steers and the queue button still interrupts", () => {
  const app = fs.readFileSync(path.join(__dirname, "../renderer/app.js"), "utf8");
  const steerAt = app.indexOf("async function steerRunningTurn");
  const sendAt = app.indexOf("async function send()", steerAt);
  assert.ok(steerAt > 0 && sendAt > steerAt);
  const steer = app.slice(steerAt, sendAt);
  assert.ok(steer.includes("grokDesktop.interject"));
  assert.equal(steer.includes("interruptAndSend"), false);
  assert.equal(steer.includes(".cancel("), false);
  const sendEnd = app.indexOf("async function sendNow", sendAt);
  const sendFn = app.slice(sendAt, sendEnd);
  const busy = sendFn.indexOf("if (isAgentBusy(activeId))");
  assert.ok(busy > 0);
  const branch = sendFn.slice(busy, busy + 700);
  assert.ok(branch.includes("steerRunningTurn"));
  assert.equal(branch.includes("interruptAndSend"), false);
  assert.ok(app.includes("guideSendFromQueue"));
  const guideAt = app.indexOf("async function guideSendFromQueue");
  const guide = app.slice(guideAt, guideAt + 1800);
  assert.ok(guide.includes("interruptAndSend"));
});

test("reopened history keeps a mid-turn interjection", () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "grok-steer-"));
  const dir = path.join(root, "session");
  fs.mkdirSync(dir);
  const rows = [
    { type: "user", content: [{ type: "text", text: "original question" }] },
    {
      type: "user",
      synthetic_reason: "interjection",
      content: [{ type: "text", text: "also check the edge" }],
    },
    {
      type: "user",
      synthetic_reason: "task_completed",
      content: [{ type: "text", text: "hidden system" }],
    },
  ];
  fs.writeFileSync(
    path.join(dir, "chat_history.jsonl"),
    rows.map((row) => JSON.stringify(row)).join("\n") + "\n",
  );
  try {
    const sessions = require("../src/sessions");
    const history = sessions.loadHistoryPreviewSync(dir);
    const users = history.filter((row) => row.role === "user").map((row) => row.text);
    assert.deepEqual(users, ["original question", "also check the edge"]);
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});
