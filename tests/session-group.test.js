const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");

const cwd = "D:\\Program Files (x86)\\示例项目\\Sample Files\\Demo\\v2";
const cliGroup =
  "D%3A%5CProgram%20Files%20%28x86%29%5C%E7%A4%BA%E4%BE%8B%E9%A1%B9%E7%9B%AE%5CSample%20Files%5CDemo%5Cv2";

function withHome(t) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "grok-session-group-"));
  const previous = process.env.GROK_HOME;
  process.env.GROK_HOME = root;
  const sessions = require("../src/sessions");
  sessions.invalidateSessionIndex();
  t.after(() => {
    if (previous == null) delete process.env.GROK_HOME;
    else process.env.GROK_HOME = previous;
    sessions.invalidateSessionIndex();
    fs.rmSync(root, { recursive: true, force: true });
  });
  return { root, sessions };
}

test("session group encoding matches the CLI for parentheses", () => {
  const sessions = require("../src/sessions");
  assert.equal(sessions.sessionGroupName(cwd), cliGroup);
  assert.notEqual(cliGroup, encodeURIComponent(cwd));
});

test("one session id stays one row, and the title is written into the CLI directory", (t) => {
  const { root, sessions } = withHome(t);
  const id = "01900000-0000-7000-8000-000000000003";
  const cliDir = path.join(root, "sessions", cliGroup, id);
  const stubDir = path.join(root, "sessions", encodeURIComponent(cwd), id);
  fs.mkdirSync(cliDir, { recursive: true });
  fs.mkdirSync(stubDir, { recursive: true });
  fs.writeFileSync(
    path.join(cliDir, "summary.json"),
    JSON.stringify({
      info: { id, cwd },
      created_at: "2026-11-01T10:56:01.100Z",
      num_chat_messages: 1,
    }),
  );
  fs.writeFileSync(path.join(cliDir, "chat_history.jsonl"), "{}\n");
  fs.writeFileSync(
    path.join(stubDir, "summary.json"),
    JSON.stringify({
      info: { id, cwd },
      generated_title: "新对话",
      created_at: "2026-11-01T10:56:01.100Z",
      num_chat_messages: 0,
    }),
  );
  fs.writeFileSync(path.join(stubDir, "desktop-ui.json"), JSON.stringify({ draft: "keep" }));
  sessions.invalidateSessionIndex();

  const rows = sessions
    .listSessions({ limit: 20, includeInternal: true })
    .filter((row) => row.id === id);
  assert.equal(rows.length, 1);
  assert.equal(path.resolve(rows[0].dir), path.resolve(cliDir));

  const saved = sessions.ensureSessionSummary({ id, cwd, title: "新对话" });
  assert.equal(path.resolve(saved.dir), path.resolve(cliDir));
  assert.equal(fs.existsSync(stubDir), false);
  const summary = JSON.parse(fs.readFileSync(path.join(cliDir, "summary.json"), "utf8"));
  assert.equal(summary.generated_title, "新对话");
  assert.equal(fs.existsSync(path.join(cliDir, "chat_history.jsonl")), true);
  const ui = JSON.parse(fs.readFileSync(path.join(cliDir, "desktop-ui.json"), "utf8"));
  assert.equal(ui.draft, "keep");
});

test("delete removes every directory for that session id", (t) => {
  const { root, sessions } = withHome(t);
  const id = "01900000-0000-7000-8000-000000000002";
  const cliDir = path.join(root, "sessions", cliGroup, id);
  const stubDir = path.join(root, "sessions", encodeURIComponent(cwd), id);
  for (const dir of [cliDir, stubDir]) {
    fs.mkdirSync(dir, { recursive: true });
    fs.writeFileSync(
      path.join(dir, "summary.json"),
      JSON.stringify({ info: { id, cwd }, generated_title: "新对话", num_chat_messages: 1 }),
    );
  }
  fs.writeFileSync(path.join(cliDir, "updates.jsonl"), "{}\n");
  sessions.deleteSessionDir(id);
  assert.equal(fs.existsSync(cliDir), false);
  assert.equal(fs.existsSync(stubDir), false);
});

test("a new summary is created in the CLI group", (t) => {
  const { root, sessions } = withHome(t);
  const saved = sessions.ensureSessionSummary({ id: "fresh", cwd, title: "新对话" });
  assert.equal(path.basename(path.dirname(saved.dir)), cliGroup);
  assert.equal(fs.existsSync(path.join(root, "sessions", encodeURIComponent(cwd))), false);
});
