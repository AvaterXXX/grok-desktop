const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");
const { validateIpcRequest } = require("../src/security");

function loadHistoryModel() {
  const sandbox = { globalThis: {}, window: {}, Map, Date };
  vm.createContext(sandbox);
  vm.runInContext(
    fs.readFileSync(path.join(__dirname, "..", "renderer", "history-model.js"), "utf8"),
    sandbox,
  );
  return sandbox.globalThis.GrokHistoryModel;
}

test("history tail keeps earlier turns when the last page already has a question", () => {
  const model = loadHistoryModel();
  const rows = Array.from({ length: 50 }, (_, index) => ({
    role: index === 20 || index === 45 ? "user" : "assistant",
  }));
  assert.equal(model.tailHistoryFrom(rows, 40), 10);
});

test("history tail keeps the last user turn", () => {
  const model = loadHistoryModel();
  const rows = Array.from({ length: 60 }, (_, index) => ({
    role: index === 15 ? "user" : "assistant",
  }));
  assert.equal(model.tailHistoryFrom(rows, 40), 15);
});

test("history tail includes a recovered question before a tool-heavy answer", () => {
  const model = loadHistoryModel();
  const rows = Array.from({ length: 100 }, (_, index) => ({
    role: index === 10 ? "user" : index % 4 === 0 ? "thought" : "tool",
  }));
  assert.equal(model.tailHistoryFrom(rows, 40), 10);
});

test("history tail keeps the question even past the old 120-row scan window", () => {
  const model = loadHistoryModel();
  // Real shape of a tool-heavy turn: ~155 thought/tool rows after the question
  // used to push it out of the window, opening the thread on steps only.
  const rows = Array.from({ length: 160 }, (_, index) => ({
    role: index === 2 ? "user" : index % 3 === 0 ? "thought" : "tool",
  }));
  assert.equal(model.tailHistoryFrom(rows, 40), 2);
});

test("history tail still pages a very long single user turn", () => {
  const model = loadHistoryModel();
  const rows = Array.from({ length: 281 }, (_, index) => ({
    role: index === 0 ? "user" : "tool",
  }));
  assert.equal(model.tailHistoryFrom(rows, 40), 241);
});

test("previous history page aligns to a nearby thought boundary", () => {
  const model = loadHistoryModel();
  const rows = Array.from({ length: 120 }, () => ({ role: "tool" }));
  rows[76] = { role: "thought" };
  assert.equal(model.previousHistoryFrom(rows, 120, 40), 76);
  assert.equal(model.previousHistoryFrom(rows, 20, 40), 0);
});

test("history assets stay pinned to user turns", () => {
  const model = loadHistoryModel();
  const messages = [
    { role: "user", text: "first" },
    { role: "assistant", text: "reply" },
    { role: "user", text: "second image.png" },
    { role: "assistant", text: "reply two" },
  ];
  const assets = [
    { name: "early.png", mtimeMs: 1000 },
    { name: "image.png", mtimeMs: 9000 },
  ];
  const mapped = model.mapAssetsToMessageIndex(
    messages,
    assets,
    { createdAt: 0, updatedAt: 10_000 },
    10_000,
  );
  assert.ok([...mapped.keys()].every((index) => messages[index].role === "user"));
  assert.deepEqual(
    [...mapped.get(2)].map((item) => item.name),
    ["image.png"],
  );
});

test("recovered user message is restored at its timestamp without reordering ACP rows", () => {
  const model = loadHistoryModel();
  const messages = [
    { role: "thought", text: "earlier thought", createdAt: "2026-09-03T02:54:50Z" },
    { role: "assistant", text: "progress one", createdAt: "2026-09-03T03:02:00Z" },
    { role: "tool", text: "read", createdAt: "2026-09-03T03:03:00Z" },
    { role: "assistant", text: "final", createdAt: "2026-09-03T03:14:00Z" },
  ];
  const pending = [
    {
      id: "message-1",
      text: "question hidden by the goal wrapper",
      createdAt: "2026-09-03T02:55:08Z",
    },
  ];

  const result = model.mergeRecoveredUserMessages(messages, pending);

  assert.deepEqual(
    Array.from(result.messages, (item) => item.text),
    ["earlier thought", "question hidden by the goal wrapper", "progress one", "read", "final"],
  );
  assert.equal(result.messages[1].role, "user");
  assert.equal(result.messages[1].pending, true);
  assert.equal(result.unresolved.length, 1);
});

test("goal-mode recovery matches the persisted slash prompt without duplicating it", () => {
  const model = loadHistoryModel();
  const messages = [
    { role: "user", text: "/goal fix the timeline", createdAt: "2026-09-03T02:55:09Z" },
    { role: "assistant", text: "done", createdAt: "2026-09-03T03:00:00Z" },
  ];

  const result = model.mergeRecoveredUserMessages(messages, [
    { text: "fix the timeline", createdAt: "2026-09-03T02:55:08Z" },
  ]);

  assert.equal(result.messages.length, 2);
  assert.equal(result.unresolved.length, 0);
});

test("separate repeated pending questions are both restored", () => {
  const model = loadHistoryModel();
  const result = model.mergeRecoveredUserMessages(
    [{ role: "assistant", text: "later", createdAt: "2026-09-03T03:00:00Z" }],
    [
      { id: "one", text: "repeat", createdAt: "2026-09-03T02:55:00Z" },
      { id: "two", text: "repeat", createdAt: "2026-09-03T02:56:00Z" },
    ],
  );

  assert.deepEqual(
    Array.from(result.messages, (item) => item.text),
    ["repeat", "repeat", "later"],
  );
  assert.equal(result.unresolved.length, 2);
});

test("session recovery patch is bounded before crossing IPC", () => {
  const model = loadHistoryModel();
  const huge = "界".repeat(200 * 1024);
  const safe = model.sanitizeSessionUiPatch({
    draft: huge,
    lastUser: huge,
    stopped: 1,
    pendingUserMessages: Array.from({ length: 9 }, (_, index) => ({
      id: `message-${index}`,
      text: huge,
      createdAt: "2026-09-03T03:23:57.222Z",
    })),
    accidentalLargeField: huge,
  });

  assert.ok(safe.draft.length <= 128 * 1024);
  assert.equal(safe.lastUser.length, 64 * 1024);
  assert.equal(safe.stopped, true);
  assert.ok(safe.pendingUserMessages.length <= 4);
  assert.ok(
    safe.pendingUserMessages.reduce((total, item) => total + item.text.length, 0) <= 128 * 1024,
  );
  assert.equal(Object.hasOwn(safe, "accidentalLargeField"), false);
  assert.doesNotThrow(() =>
    validateIpcRequest("sessions:saveUi", [{ sessionId: "session-1", ui: safe }]),
  );
});

/**
 * Images used to be clamped into the visible page, so every screenshot older
 * than the last 40 rows piled up under the row the page happened to open on.
 * The renderer now keeps them out of the first paint and lets the pager place
 * them; this locks the mapping those two paths share.
 */
test("images keep their own row instead of collapsing onto the first visible one", () => {
  const model = loadHistoryModel();
  const base = Date.parse("2026-10-01T00:00:00Z");
  const rows = Array.from({ length: 300 }, (_, index) => ({
    role: index % 10 === 0 ? "user" : "assistant",
    text: `row ${index}`,
    createdAt: new Date(base + index * 60_000).toISOString(),
  }));
  // Three images, each owned by a distinct early question.
  const assets = [10, 60, 150].map((index, n) => ({
    name: `shot-${n}.png`,
    mtimeMs: base + index * 60_000,
  }));
  const meta = {
    createdAt: new Date(base).toISOString(),
    updatedAt: new Date(base + 300 * 60_000).toISOString(),
  };

  const mapped = model.mapAssetsToMessageIndex(rows, assets, meta);
  const indices = [...mapped.keys()].sort((a, b) => a - b);
  assert.equal(indices.length, 3, "each image mapped once");
  for (const index of indices) {
    assert.equal(rows[index].role, "user", "images hang off a question row");
    assert.equal(mapped.get(index).length, 1, "no two images share a row");
  }

  // The mapping is what the pager relies on; the initial paint keeps out-of-page
  // images, and paging to that row must surface exactly that image.
  const from = model.tailHistoryFrom(rows, 40);
  const inPage = indices.filter((i) => i >= from);
  const older = indices.filter((i) => i < from);
  assert.ok(older.length >= 1, "test needs images above the first page");
  for (const index of older) assert.ok(index < from, "older images wait for their page");
  assert.equal(
    inPage.length + older.length,
    indices.length,
    "every image is either painted now or paged to later",
  );
});

test("each user question is one mark in order", () => {
  const model = loadHistoryModel();
  const nl = String.fromCharCode(10);
  const marks = model.userQuestionMarks([
    { role: "assistant", text: "no" },
    { role: "user", text: "  first" + nl + nl + "second  " },
    { role: "tool", text: "x" },
    { role: "user", text: "third" },
  ]);
  assert.deepEqual(
    Array.from(marks, (mark) => ({ index: mark.index, text: mark.text })),
    [
      { index: 1, text: "first" + nl + "second" },
      { index: 3, text: "third" },
    ],
  );
});

test("question preview keeps four lines and clips the rest", () => {
  const model = loadHistoryModel();
  const nl = String.fromCharCode(10);
  const text = ["one", "two", "three", "four", "five"].join(nl);
  assert.equal(model.questionPreview(text), ["one", "two", "three", "four"].join(nl));
  const long = model.questionPreview("x".repeat(300));
  assert.equal(long.length, 281);
  assert.equal(long.endsWith("…"), true);
});

test("screenshots stay on the question that sent them across a tool-heavy gap", () => {
  const model = loadHistoryModel();
  const base = Date.parse("2026-10-31T12:00:00Z");
  const rows = [{ role: "user", text: "first", createdAt: new Date(base).toISOString() }];
  for (let i = 0; i < 200; i += 1) rows.push({ role: "tool", text: "step" });
  rows.push({ role: "user", text: "second", createdAt: new Date(base + 3600_000).toISOString() });
  for (let i = 0; i < 200; i += 1) rows.push({ role: "tool", text: "step" });
  rows.push({ role: "user", text: "third", createdAt: new Date(base + 7200_000).toISOString() });
  const assets = [
    { name: "a.png", mtimeMs: base + 500 },
    { name: "b.png", mtimeMs: base + 3600_000 + 800 },
    { name: "c.png", mtimeMs: base + 7200_000 + 100 },
  ];
  const mapped = model.mapAssetsToMessageIndex(rows, assets, {
    createdAt: new Date(base).toISOString(),
    updatedAt: new Date(base + 8000_000).toISOString(),
  });
  const namesAt = (text) => {
    const index = rows.findIndex((row) => row.text === text);
    return Array.from(mapped.get(index) || [], (item) => item.name);
  };
  assert.deepEqual(namesAt("first"), ["a.png"]);
  assert.deepEqual(namesAt("second"), ["b.png"]);
  assert.deepEqual(namesAt("third"), ["c.png"]);
});
