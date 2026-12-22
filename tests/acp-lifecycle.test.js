const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");
const ts = require("typescript");
const { AcpClient } = require("../src/acp");

function transport() {
  const client = new AcpClient({ cliPath: "grok", cwd: process.cwd() });
  const writes = [];
  let killed = false;
  client.sessionId = "s";
  client.started = true;
  client.proc = {
    stdin: { writable: true, write: (line) => writes.push(JSON.parse(line)) },
    kill: () => {
      killed = true;
    },
  };
  const activity = [];
  client.on("activity", ({ busy }) => activity.push(busy));
  return { client, writes, activity, killed: () => killed };
}

function update(client, value, meta = {}) {
  client.handleNotification("_x.ai/session/update", {
    sessionId: "s",
    update: value,
    _meta: meta,
  });
}

test("ACP file callbacks resolve relative paths against the session directory", async (t) => {
  const workDir = path.resolve("fixture-workspace");
  const target = path.join(workDir, "notes", "status.txt");
  const explicit = path.resolve("fixture-other", "status.txt");
  const { client, writes } = transport();
  client.cwd = workDir;
  t.mock.method(fs, "statSync", (dir) => {
    assert.equal(dir, workDir);
    return { isDirectory: () => true };
  });
  const mkdir = t.mock.method(fs.promises, "mkdir", async () => {});
  const write = t.mock.method(fs.promises, "writeFile", async () => {});
  const read = t.mock.method(fs.promises, "readFile", async () => "fixture text");
  await client.handleServerRequest({
    id: 1,
    method: "fs/write_text_file",
    params: { path: "notes/status.txt", content: "fixture text" },
  });
  await client.handleServerRequest({
    id: 2,
    method: "fs/read_text_file",
    params: { path: "notes/status.txt" },
  });
  await client.handleServerRequest({
    id: 3,
    method: "fs/write_text_file",
    params: { path: explicit, content: "explicit file" },
  });
  assert.equal(mkdir.mock.calls[0].arguments[0], path.dirname(target));
  assert.equal(write.mock.calls[0].arguments[0], target);
  assert.equal(read.mock.calls[0].arguments[0], target);
  assert.equal(write.mock.calls[1].arguments[0], explicit);
  assert.deepEqual(
    writes.map((message) => message.result),
    [{}, { content: "fixture text" }, {}],
  );
});

test("reasoning effort uses the CLI's standard config option", async () => {
  const client = new AcpClient({ cliPath: "grok", cwd: process.cwd() });
  client.sessionId = "s";
  const requests = [];
  client.request = async (method, params) => {
    requests.push({ method, params });
    return { ok: true };
  };
  await client.setEffort("xhigh");
  assert.deepEqual(requests, [
    {
      method: "session/set_config_option",
      params: { sessionId: "s", configId: "reasoning_effort", value: "xhigh" },
    },
  ]);
  client.dispose();
});

test("anonymous late fragments stay idle and an explicit anonymous wake settles", async () => {
  const { client } = transport();
  const pending = client.prompt("question");
  update(client, { sessionUpdate: "agent_message_chunk", content: { text: "answer" } });
  update(client, { sessionUpdate: "turn_completed", prompt_id: "first", stop_reason: "end_turn" });
  await pending;
  assert.equal(client.isBusy(), false);
  update(client, { sessionUpdate: "agent_thought_chunk", content: { text: "late fragment" } });
  assert.equal(client.isBusy(), false);
  update(client, { sessionUpdate: "user_message_chunk", _meta: { syntheticPrompt: true } });
  update(client, { sessionUpdate: "agent_message_chunk", content: { text: "background reply" } });
  assert.equal(client.isBusy(), true);
  update(client, { sessionUpdate: "turn_completed" });
  assert.equal(client.isBusy(), false);
  client.dispose();
});

test("an accepted user turn settles cancellation without output or RPC response", async () => {
  const { client } = transport();
  const pending = client.prompt("question");
  update(
    client,
    { sessionUpdate: "user_message_chunk", content: { text: "question" } },
    { promptId: "accepted" },
  );
  update(client, {
    sessionUpdate: "turn_completed",
    prompt_id: "accepted",
    stop_reason: "cancelled",
  });
  assert.deepEqual(await pending, { stopReason: "cancelled" });
  assert.equal(client.isBusy(), false);
  client.dispose();
});

test("the answered turn releases session/prompt before a later background wake", async () => {
  const { client, writes } = transport();
  const pending = client.prompt("work");
  const request = writes.at(-1);
  update(
    client,
    { sessionUpdate: "agent_message_chunk", content: { text: "final answer" } },
    { promptId: "user-1" },
  );
  update(client, { sessionUpdate: "turn_completed", prompt_id: "user-1", stop_reason: "end_turn" });
  let settled = false;
  pending.then(() => {
    settled = true;
  });
  await new Promise((resolve) => setImmediate(resolve));
  assert.equal(settled, true);
  assert.equal(client.isBusy(), false);
  update(client, { sessionUpdate: "user_message_chunk", _meta: { syntheticPrompt: true } });
  update(
    client,
    { sessionUpdate: "agent_message_chunk", content: { text: "no change" } },
    { promptId: "task-completed-t1" },
  );
  update(client, {
    sessionUpdate: "turn_completed",
    prompt_id: "task-completed-t1",
    stop_reason: "end_turn",
  });
  assert.deepEqual(await pending, { stopReason: "end_turn" });
  assert.equal(client.isBusy(), false);
  client.onLine(JSON.stringify({ id: request.id, result: { stopReason: "end_turn" } }));
  assert.equal(client.isBusy(), false);
  client.dispose();
});

test("foreground end_turn releases the renderer while an interjection and later background wake retain their own lifecycle", async () => {
  const { client, writes, activity } = transport();
  const pending = client.prompt("work");
  const request = writes.at(-1);
  update(
    client,
    { sessionUpdate: "agent_thought_chunk", content: { text: "thinking" } },
    { promptId: "foreground" },
  );
  update(client, { sessionUpdate: "user_message_chunk", _meta: { interjection: true } });
  update(
    client,
    { sessionUpdate: "agent_message_chunk", content: { text: "answer" } },
    { promptId: "foreground" },
  );
  update(client, {
    sessionUpdate: "turn_completed",
    prompt_id: "foreground",
    stop_reason: "end_turn",
  });
  // The same ACP read can already contain the wake, before prompt()'s finally.
  update(client, { sessionUpdate: "user_message_chunk", _meta: { syntheticPrompt: true } });
  await pending;
  assert.equal(client.pending.has(request.id), false);
  assert.equal(client.promptCount, 0);
  assert.equal(client.isBusy(), true);
  update(
    client,
    { sessionUpdate: "agent_message_chunk", content: { text: "background summary" } },
    { promptId: "task-completed-t1" },
  );
  update(client, {
    sessionUpdate: "turn_completed",
    prompt_id: "task-completed-t1",
    stop_reason: "end_turn",
  });
  assert.equal(client.isBusy(), false);
  assert.equal(activity.at(-1), false);
  client.dispose();
});

test("a matching cancelled foreground turn also releases its request", async () => {
  const { client } = transport();
  const pending = client.prompt("work");
  update(
    client,
    { sessionUpdate: "agent_message_chunk", content: { text: "partial" } },
    { promptId: "user-1" },
  );
  update(client, {
    sessionUpdate: "turn_completed",
    prompt_id: "old-background",
    stop_reason: "cancelled",
  });
  assert.equal(client.isBusy(), true);
  update(client, {
    sessionUpdate: "turn_completed",
    prompt_id: "user-1",
    stop_reason: "cancelled",
  });
  assert.deepEqual(await pending, { stopReason: "cancelled" });
  assert.equal(client.isBusy(), false);
  client.dispose();
});

test("a later follow-up id still releases the prompt an older pin would ignore", async () => {
  const { client, activity } = transport();
  const pending = client.prompt("work");
  update(client, { sessionUpdate: "user_message_chunk", _meta: { syntheticPrompt: true } });
  update(
    client,
    { sessionUpdate: "agent_thought_chunk", content: { text: "old" } },
    { promptId: "task-completed-old" },
  );
  update(client, { sessionUpdate: "user_message_chunk", _meta: { syntheticPrompt: true } });
  update(
    client,
    { sessionUpdate: "agent_thought_chunk", content: { text: "new" } },
    { promptId: "task-completed-new" },
  );
  update(client, {
    sessionUpdate: "turn_completed",
    prompt_id: "task-completed-old",
    stop_reason: "end_turn",
  });
  assert.equal(client.isBusy(), true);
  update(client, {
    sessionUpdate: "turn_completed",
    prompt_id: "task-completed-new",
    stop_reason: "end_turn",
  });
  assert.deepEqual(await pending, { stopReason: "end_turn" });
  assert.equal(client.isBusy(), false);
  assert.equal(activity.at(-1), false);
  client.dispose();
});

test("a finished background follow-up does not release a newer prompt", async () => {
  const { client, writes } = transport();
  const first = client.prompt("work");
  const firstResult = first.then(
    () => "resolved",
    () => "rejected",
  );
  update(client, { sessionUpdate: "user_message_chunk", _meta: { syntheticPrompt: true } });
  update(
    client,
    { sessionUpdate: "agent_thought_chunk", content: { text: "scan" } },
    { promptId: "task-completed-old" },
  );
  const second = client.prompt("next");
  const secondReq = writes.at(-1);
  update(client, {
    sessionUpdate: "turn_completed",
    prompt_id: "task-completed-old",
    stop_reason: "end_turn",
  });
  let secondSettled = false;
  second.then(() => {
    secondSettled = true;
  });
  await new Promise((resolve) => setImmediate(resolve));
  assert.equal(client.isBusy(), true);
  assert.equal(secondSettled, false);
  client.onLine(JSON.stringify({ id: secondReq.id, result: { stopReason: "end_turn" } }));
  await second;
  assert.equal(client.isBusy(), true);
  client.dispose();
  assert.equal(client.isBusy(), false);
  assert.equal(await firstResult, "rejected");
});

test("a foreground turn can finish while an older background turn is still active", async () => {
  const { client, activity } = transport();
  update(client, { sessionUpdate: "user_message_chunk", _meta: { syntheticPrompt: true } });
  update(
    client,
    { sessionUpdate: "agent_thought_chunk", content: { text: "background" } },
    { promptId: "task-completed-old" },
  );
  const pending = client.prompt("new request");
  update(
    client,
    { sessionUpdate: "agent_message_chunk", content: { text: "answer" } },
    { promptId: "foreground" },
  );
  update(client, {
    sessionUpdate: "turn_completed",
    prompt_id: "foreground",
    stop_reason: "end_turn",
  });
  assert.deepEqual(await pending, { stopReason: "end_turn" });
  assert.equal(client.isBusy(), true);
  update(client, {
    sessionUpdate: "turn_completed",
    prompt_id: "task-completed-old",
    stop_reason: "end_turn",
  });
  assert.equal(client.isBusy(), false);
  assert.equal(activity.at(-1), false);
  client.dispose();
});

test("only the parent reply settles after a background turn in the same generation", async () => {
  const { client, writes } = transport();
  const pending = client.prompt("work");
  const request = writes.at(-1);
  update(
    client,
    { sessionUpdate: "agent_message_chunk", content: { text: "working" } },
    { promptId: "parent" },
  );
  update(
    client,
    { sessionUpdate: "user_message_chunk", _meta: { syntheticPrompt: true } },
    { promptId: "background" },
  );
  update(client, { sessionUpdate: "turn_completed", promptId: "background" });
  client.handleNotification("_x.ai/session_notification", {
    sessionId: "child",
    update: { sessionUpdate: "turn_completed", promptId: "parent" },
  });
  assert.equal(client.pending.has(request.id), true);
  update(client, { sessionUpdate: "turn_completed", promptId: "parent" });
  assert.deepEqual(await pending, { stopReason: "end_turn" });
  assert.equal(client.isBusy(), false);
  client.dispose();
});

test("completion on the session notification channel releases only its own turn", async () => {
  const { client } = transport();
  const chunks = [];
  client.on("messageChunk", (text) => chunks.push(text));
  const pending = client.prompt("work");
  update(
    client,
    { sessionUpdate: "agent_message_chunk", content: { text: "answer" } },
    { promptId: "user-1" },
  );
  client.handleNotification("_x.ai/session_notification", {
    sessionId: "s",
    update: { sessionUpdate: "turn_completed", promptId: "user-1", stopReason: "end_turn" },
  });
  assert.deepEqual(await pending, { stopReason: "end_turn" });
  update(
    client,
    { sessionUpdate: "agent_message_chunk", content: { text: "late packet" } },
    { promptId: "user-1" },
  );
  assert.equal(client.isBusy(), false);
  assert.deepEqual(chunks, ["answer"]);
  client.dispose();
});

test("an unnumbered completion closes an answered parent and remembers its stream ID", async () => {
  const { client } = transport();
  const pending = client.prompt("question");
  update(client, { sessionUpdate: "user_message_chunk", promptId: "parent" });
  update(client, { sessionUpdate: "turn_completed" });
  assert.equal(client.pending.size, 1);
  update(client, {
    sessionUpdate: "agent_message_chunk",
    promptId: "parent",
    content: { text: "answer" },
  });
  update(client, { sessionUpdate: "turn_completed", promptId: "another" });
  assert.equal(client.pending.size, 1);
  update(client, { sessionUpdate: "turn_completed" });
  assert.equal(client.pending.size, 0);
  await pending;
  update(client, {
    sessionUpdate: "agent_message_chunk",
    promptId: "parent",
    content: { text: "late" },
  });
  assert.equal(client.isBusy(), false);
  client.dispose();
});

test("an idle deadline distinguishes an accepted input from actual output", async () => {
  const { client, writes } = transport();
  const unanswered = client.prompt("question");
  update(client, { sessionUpdate: "user_message_chunk", content: { text: "question" } });
  const first = writes.at(-1).id;
  client.failPending(first, client.pending.get(first));
  await assert.rejects(unanswered, /timeout/);
  assert.equal(client._promptHadStream, true);
  const answered = client.prompt("next");
  update(client, {
    sessionUpdate: "agent_message_chunk",
    content: { type: "text", text: "answer" },
  });
  const second = writes.at(-1).id;
  client.failPending(second, client.pending.get(second));
  assert.equal((await answered).timedOut, true);
  assert.equal(client.isBusy(), false);
  client.dispose();
});

test("a completion with an ID releases a reply streamed without IDs", async () => {
  const { client } = transport();
  const pending = client.prompt("work");
  update(client, { sessionUpdate: "agent_message_chunk", content: { text: "answer" } });
  update(client, {
    sessionUpdate: "turn_completed",
    promptId: "task-completed-old",
    stopReason: "end_turn",
  });
  assert.equal(client.isBusy(), true);
  update(client, { sessionUpdate: "turn_completed", promptId: "current", stopReason: "end_turn" });
  assert.deepEqual(await pending, { stopReason: "end_turn" });
  assert.equal(client.isBusy(), false);
  client.dispose();
});

test("a response followed by a delayed old chunk does not restart the finished turn", async () => {
  const { client, writes } = transport();
  const chunks = [];
  client.on("messageChunk", (text) => chunks.push(text));
  const pending = client.prompt("work");
  const request = writes.at(-1);
  update(
    client,
    { sessionUpdate: "agent_message_chunk", content: { text: "answer" } },
    { promptId: "user-1" },
  );
  client.onLine(JSON.stringify({ id: request.id, result: { stopReason: "end_turn" } }));
  update(
    client,
    { sessionUpdate: "agent_message_chunk", content: { text: "late" } },
    { promptId: "user-1" },
  );
  await pending;
  assert.deepEqual(chunks, ["answer"]);
  assert.equal(client.isBusy(), false);
  client.dispose();
});

test("background completion wakes a tracked turn even without a desktop prompt", () => {
  const { client, activity } = transport();
  update(client, { sessionUpdate: "user_message_chunk", _meta: { syntheticPrompt: true } });
  assert.equal(client.isBusy(), true);
  update(
    client,
    { sessionUpdate: "agent_thought_chunk", content: { text: "checking" } },
    { promptId: "task-completed-t1" },
  );
  update(client, { sessionUpdate: "turn_completed", prompt_id: "old-host-command" });
  assert.equal(client.isBusy(), true);
  update(client, { sessionUpdate: "turn_completed", prompt_id: "task-completed-t1" });
  assert.equal(client.isBusy(), false);
  assert.deepEqual(activity, [true, false]);
  client.dispose();
});

test("a numbered background reply settles on an unnumbered completion in the same read", async () => {
  const { client, activity } = transport();
  const pending = client.prompt("work");
  update(client, {
    sessionUpdate: "agent_message_chunk",
    promptId: "foreground",
    content: { text: "answer" },
  });
  update(client, { sessionUpdate: "turn_completed", promptId: "foreground" });
  update(client, {
    sessionUpdate: "user_message_chunk",
    promptId: "task-completed-1",
    _meta: { syntheticPrompt: true },
  });
  update(client, { sessionUpdate: "turn_completed" });
  assert.equal(client.backgroundTurn, true);

  const answer = {
    sessionUpdate: "agent_message_chunk",
    promptId: "task-completed-1",
    content: { text: "follow-up" },
  };
  update(client, answer);
  update(client, { sessionUpdate: "turn_completed" });
  await pending;
  assert.equal(client.backgroundTurn, false);
  assert.equal(activity.at(-1), false);
  update(client, answer);
  assert.equal(client.isBusy(), false);
  client.dispose();
});

test("a fast host command cannot mark a background run idle", async () => {
  const { client, writes } = transport();
  update(client, { sessionUpdate: "user_message_chunk", _meta: { syntheticPrompt: true } });
  const command = client.prompt("/goal status");
  const request = writes.at(-1);
  update(
    client,
    {
      sessionUpdate: "agent_message_chunk",
      content: { text: "status" },
      _meta: { hostTurn: true },
    },
    { promptId: "host-status" },
  );
  update(client, { sessionUpdate: "turn_completed", prompt_id: "host-status" });
  client.onLine(JSON.stringify({ id: request.id, result: { stopReason: "end_turn" } }));
  await command;
  assert.equal(client.isBusy(), true);
  update(
    client,
    { sessionUpdate: "agent_message_chunk", content: { text: "work" } },
    { promptId: "background" },
  );
  update(client, { sessionUpdate: "turn_completed", prompt_id: "background" });
  assert.equal(client.isBusy(), false);
  client.dispose();
});

test("suspend terminates the CLI and blocks late background wakeups", async () => {
  const { client, writes, killed } = transport();
  const chunks = [];
  client.on("messageChunk", (text) => chunks.push(text));
  const prompt = client.prompt("work");
  const rejected = assert.rejects(prompt, /disposed/);
  client.suspend();
  await rejected;
  assert.equal(killed(), true);
  assert.equal(writes.at(-1).method, "session/cancel");
  assert.equal(client.sessionId, "s");
  assert.equal(client.isBusy(), false);
  update(client, { sessionUpdate: "user_message_chunk", _meta: { syntheticPrompt: true } });
  update(client, { sessionUpdate: "agent_message_chunk", content: { text: "must not continue" } });
  assert.deepEqual(chunks, []);
  await assert.rejects(client.prompt("resume"), /suspended/);
});

test("an old background completion does not end the prompt just sent", async () => {
  const { client } = transport();
  const pending = client.prompt("work");
  let settled = false;
  pending.then(() => {
    settled = true;
  });
  update(
    client,
    { sessionUpdate: "agent_message_chunk", content: { text: "late wake" } },
    { promptId: "task-completed-old" },
  );
  update(client, {
    sessionUpdate: "turn_completed",
    prompt_id: "task-completed-old",
    stop_reason: "end_turn",
  });
  await new Promise((resolve) => setImmediate(resolve));
  assert.equal(settled, false);
  assert.equal(client.isBusy(), true);
  update(
    client,
    { sessionUpdate: "agent_message_chunk", content: { text: "answer" } },
    { promptId: "user-2" },
  );
  update(client, { sessionUpdate: "turn_completed", prompt_id: "user-2", stop_reason: "end_turn" });
  assert.deepEqual(await pending, { stopReason: "end_turn" });
  assert.equal(client.isBusy(), false);
  client.dispose();
});

test("loading history never starts a live background turn", () => {
  const { client, activity } = transport();
  client.hydrateMode = true;
  update(client, { sessionUpdate: "user_message_chunk", _meta: { syntheticPrompt: true } });
  update(client, { sessionUpdate: "agent_message_chunk", content: { text: "history" } });
  assert.deepEqual(activity, []);
  assert.equal(client.isBusy(), false);
  client.dispose();
});

test("model and effort can change while suspended without restarting work", async () => {
  const { client, writes } = transport();
  client.suspend();
  const before = writes.length;
  await client.setModel("grok-4.7-build-fast");
  await client.setEffort("high");
  assert.equal(writes.length, before);
  assert.equal(client.currentModelId, "grok-4.7-build-fast");
  assert.equal(client.currentEffort, "high");
  assert.equal(client.suspended, true);
});

function sourceAst(file) {
  return ts.createSourceFile(
    file,
    fs.readFileSync(path.join(__dirname, "..", file), "utf8"),
    ts.ScriptTarget.Latest,
    true,
  );
}

test("goal clear IPC suspends its runtime after the host acknowledgement", async () => {
  const source = sourceAst("main.js");
  const handler = source.statements.find((node) =>
    node.getText(source).startsWith('handleIpc("session:run-slash",'),
  );
  const { client, writes, killed } = transport();
  const sent = [];
  let run;
  const context = vm.createContext({
    handleIpc: (_name, fn) => {
      run = fn;
    },
    activeSessionId: "s",
    activeSessionMeta: null,
    getAgent: () => client,
    getAgentEntry: () => ({ client, cwd: client.cwd }),
    findSession: () => ({ id: "s", cwd: client.cwd }),
    openingAgents: new Map(),
    checkedWorkingDirectory: (cwd) => cwd,
    path,
    send: (channel, payload) => sent.push({ channel, payload }),
    ...require("../src/goal-state"),
  });
  const ensure = source.statements.find(
    (node) => ts.isFunctionDeclaration(node) && node.name?.text === "ensurePromptAgent",
  );
  vm.runInContext(ensure.getText(source), context);
  vm.runInContext(handler.getText(source), context);
  const request = run(null, { sessionId: "s", command: "goal", args: "clear" });
  await new Promise((resolve) => setImmediate(resolve));
  const pending = writes.at(-1);
  assert.equal(pending.params.prompt[0].text, "/goal clear");
  update(client, {
    sessionUpdate: "agent_message_chunk",
    content: { text: "Goal cleared." },
    _meta: { hostTurn: true },
  });
  client.onLine(JSON.stringify({ id: pending.id, result: {} }));
  await request;
  assert.equal(killed(), true);
  assert.equal(client.suspended, true);
  assert.equal(sent.find((x) => x.channel === "session:goal").payload.status, "cleared");
});

test("the next explicit prompt reconnects a suspended session exactly once", async (t) => {
  const source = sourceAst("main.js");
  const handler = source.statements.find((node) =>
    node.getText(source).startsWith('handleIpc("session:prompt",'),
  );
  const stopped = transport().client;
  stopped.suspend();
  const fresh = transport();
  t.after(() => fresh.client.dispose());
  const entry = { client: stopped, busy: false };
  let run;
  let reconnects = 0;
  const context = vm.createContext({
    handleIpc: (_name, fn) => {
      run = fn;
    },
    activeSessionId: "s",
    activeSessionMeta: null,
    getAgent: () => entry.client,
    getAgentEntry: () => entry,
    findSession: () => ({ id: "s", cwd: stopped.cwd }),
    openingAgents: new Map(),
    checkedWorkingDirectory: (cwd) => cwd,
    reviveAgent: async () => {
      reconnects++;
      entry.client = fresh.client;
      return fresh.client;
    },
    touchAgent: () => {},
    send: () => {},
    projectPromptText: (text) => text,
  });
  const ensure = source.statements.find(
    (node) => ts.isFunctionDeclaration(node) && node.name?.text === "ensurePromptAgent",
  );
  vm.runInContext(ensure.getText(source), context);
  vm.runInContext(handler.getText(source), context);
  const sent = run(null, { sessionId: "s", text: "a new user request" });
  await new Promise((resolve) => setImmediate(resolve));
  const request = fresh.writes.at(-1);
  assert.equal(request.params.prompt[0].text, "a new user request");
  fresh.client.onLine(JSON.stringify({ id: request.id, result: {} }));
  assert.equal((await sent).ok, true);
  assert.equal(reconnects, 1);
  fresh.client.dispose();
});

test("busy chrome and the idle timer honor authoritative background activity", () => {
  const source = sourceAst("renderer/app.js");
  const st = { agentBusy: true, replyIdle: true };
  const context = vm.createContext({
    sessionUi: new Map([["s", st]]),
    workingSessions: new Set(),
    promptInFlight: new Set(),
  });
  for (const name of ["sessionVisuallyBusy", "settleLiveReply"]) {
    const fn = source.statements.find(
      (node) => ts.isFunctionDeclaration(node) && node.name?.text === name,
    );
    vm.runInContext(fn.getText(source), context);
  }
  assert.equal(vm.runInContext('sessionVisuallyBusy("s")', context), true);
  // The timer must return before rendering/finalizing a still-active turn.
  vm.runInContext('settleLiveReply("s", {force:true})', context);
  st.agentBusy = false;
  assert.equal(vm.runInContext('sessionVisuallyBusy("s")', context), false);
});

test("renderer releases its foreground claim but preserves newer background activity and stop", () => {
  const source = sourceAst("renderer/app.js");
  const st = { agentBusy: true, backgroundBusy: true };
  const workingSessions = new Set(["s"]);
  const promptInFlight = new Set(["s"]);
  const context = vm.createContext({
    sessionUi: new Map([["s", st]]),
    ensureSessionUi: () => st,
    workingSessions,
    promptInFlight,
  });
  for (const name of ["finishPromptActivity", "sessionVisuallyBusy"]) {
    const fn = source.statements.find(
      (node) => ts.isFunctionDeclaration(node) && node.name?.text === name,
    );
    vm.runInContext(fn.getText(source), context);
  }
  assert.equal(vm.runInContext('finishPromptActivity("s", false)', context), true);
  assert.equal(promptInFlight.has("s"), false);
  assert.equal(vm.runInContext('sessionVisuallyBusy("s")', context), true);
  st.backgroundBusy = false;
  assert.equal(vm.runInContext('finishPromptActivity("s", true)', context), false);
  assert.equal(workingSessions.has("s"), false);
  assert.equal(vm.runInContext('sessionVisuallyBusy("s")', context), false);
  Object.assign(st, { stopped: true, backgroundBusy: true });
  assert.equal(vm.runInContext('finishPromptActivity("s", true)', context), false);
});

test("terminal activity resets Stop, the run strip, and the busy count for the last running session", () => {
  const source = sourceAst("renderer/app.js");
  const st = { agentBusy: true, backgroundBusy: true, runLine: "Thinking…", runLineAt: 1 };
  const other = { agentBusy: true, backgroundBusy: true };
  const classes = new Set();
  const busyCounts = [];
  const workingSessions = new Set(["s", "other"]);
  const statusBar = { hidden: false, classList: { add() {}, remove() {} } };
  const send = {
    disabled: true,
    setAttribute: () => {},
    classList: {
      add: (...names) => names.forEach((x) => classes.add(x)),
      remove: (...names) => names.forEach((x) => classes.delete(x)),
    },
  };
  const context = vm.createContext({
    activeId: "s",
    sessionUi: new Map([
      ["s", st],
      ["other", other],
    ]),
    ensureSessionUi: (id) => (id === "s" ? st : other),
    workingSessions,
    promptInFlight: new Set(),
    ui: { send, input: { value: "" } },
    document: { body: { classList: { toggle() {} } } },
    grokDesktop: { setBusyCount: (count) => busyCounts.push(count) },
    ensureLastTurnActions() {},
    formatElapsedClock: () => "0:12",
    runStartedAt: new Map(),
    ensureRunTicker() {},
    pendingImages: [],
    pendingFiles: [],
    connecting: false,
    composerMode: "task",
    $: (id) => (id === "run-status" ? statusBar : null),
  });
  for (const name of [
    "sessionVisuallyBusy",
    "isAgentBusy",
    "refreshSendButtonState",
    "paintRunStatus",
    "syncBusyChrome",
    "finishPromptActivity",
    "wakeVisibleRun",
  ]) {
    const fn = source.statements.find(
      (node) => ts.isFunctionDeclaration(node) && node.name?.text === name,
    );
    vm.runInContext(fn.getText(source), context);
  }
  vm.runInContext("refreshSendButtonState(); syncBusyChrome()", context);
  assert.equal(send.disabled, false);
  assert.equal(classes.has("stop-mode"), true);
  assert.equal(statusBar.hidden, false);
  assert.equal(busyCounts.at(-1), 2);
  st.backgroundBusy = false;
  vm.runInContext(
    'finishPromptActivity("s", false); wakeVisibleRun("s"); refreshSendButtonState(); syncBusyChrome()',
    context,
  );
  assert.equal(send.disabled, true);
  assert.equal(classes.has("stop-mode"), false);
  assert.equal(statusBar.hidden, true);
  assert.equal(vm.runInContext('sessionVisuallyBusy("s")', context), false);
  assert.equal(busyCounts.at(-1), 1);
  other.backgroundBusy = false;
  vm.runInContext('finishPromptActivity("other", false); syncBusyChrome()', context);
  assert.equal(busyCounts.at(-1), 0);
});

test("stop after clear does not invent a paused goal over the clear tombstone", () => {
  const source = sourceAst("renderer/app.js");
  const fn = source.statements.find(
    (node) => ts.isFunctionDeclaration(node) && node.name?.text === "abortGoalResume",
  );
  const st = {};
  let saved = false;
  const context = vm.createContext({
    activeId: "s",
    ensureSessionUi: () => st,
    sessionAutomation: new Map(),
    setSessionAutomation: () => {
      saved = true;
    },
    ...require("../src/goal-state"),
  });
  vm.runInContext(fn.getText(source), context);
  vm.runInContext('abortGoalResume("s", {pause:true})', context);
  assert.equal(saved, false);
  assert.equal(st.skipGoalResume, true);
});
