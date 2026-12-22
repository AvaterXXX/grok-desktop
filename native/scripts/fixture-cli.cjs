// Offline ACP fixture. Every write is confined to the supplied isolated fixture home.
const fs = require("node:fs");
const path = require("node:path");
const { randomUUID } = require("node:crypto");
const fixture = path.resolve(__dirname, "../target/library-parity-20261116/native");
const home = path.resolve(process.env.GROK_HOME || "");
if (home !== path.join(fixture, "grok-home")) throw new Error("Refusing a non-fixture GROK_HOME");
if (process.argv.includes("--version")) {
  console.log("grok fixture 1.0");
  process.exit(0);
}
if (process.argv.includes("--json")) {
  console.log("[]");
  process.exit(0);
}
const write = (value) => process.stdout.write(JSON.stringify({ jsonrpc: "2.0", ...value }) + "\n");
const row = (id, value) => {
  const dir = path.join(home, "sessions", id);
  fs.appendFileSync(
    path.join(dir, "chat_history.jsonl"),
    JSON.stringify({ ...value, created_at: new Date().toISOString() }) + "\n",
  );
  const file = path.join(dir, "summary.json"),
    summary = JSON.parse(fs.readFileSync(file, "utf8"));
  summary.num_chat_messages = (summary.num_chat_messages || 0) + 1;
  fs.writeFileSync(file, JSON.stringify(summary));
};
let session = "",
  turn = 0,
  timer;
const update = (id, value) => {
  const record = { sessionId: id, update: value };
  fs.appendFileSync(
    path.join(home, "sessions", id, "updates.jsonl"),
    JSON.stringify({
      method: "session/update",
      params: record,
      created_at: new Date().toISOString(),
    }) + "\n",
  );
  write({ method: "session/update", params: record });
};
require("node:readline")
  .createInterface({ input: process.stdin })
  .on("line", (line) => {
    const req = JSON.parse(line),
      p = req.params || {};
    const result = (value) => {
      if (req.id != null) write({ id: req.id, result: value });
    };
    fs.appendFileSync(
      path.join(fixture, "acp-requests.jsonl"),
      JSON.stringify({ method: req.method, sessionId: p.sessionId, prompt: p.prompt }) + "\n",
    );
    if (req.method === "session/new") {
      session = randomUUID();
      const dir = path.join(home, "sessions", session);
      fs.mkdirSync(dir, { recursive: true });
      fs.writeFileSync(
        path.join(dir, "summary.json"),
        JSON.stringify({
          info: { id: session, cwd: p.cwd },
          generated_title: "隔离新建对话",
          created_at: new Date().toISOString(),
          current_model_id: "grok-4.7",
          reasoning_effort: "high",
        }),
      );
      return result({ sessionId: session });
    }
    if (req.method === "session/load") {
      session = p.sessionId;
      return result({});
    }
    if (req.method === "session/cancel") {
      clearTimeout(timer);
      update(session, { sessionUpdate: "turn_completed", stop_reason: "cancelled" });
      return result({});
    }
    if (req.method !== "session/prompt") return result({});
    const id = session,
      currentTurn = ++turn;
    const text = (p.prompt || [])
      .filter((block) => block.type === "text")
      .map((block) => block.text)
      .join("\n");
    row(id, { type: "user", content: text });
    update(id, {
      sessionUpdate: "agent_thought_chunk",
      content: { type: "text", text: "正在完成隔离验证。" },
    });
    timer = setTimeout(
      () => {
        if (text.includes("模拟失败"))
          return write({ id: req.id, error: { code: -32000, message: "隔离模拟失败" } });
        const reply = text.includes("[会话互调回报]")
          ? "审计完成：隔离回报已接收，本轮结束。"
          : "隔离回复完成。\n\n这一轮已经结束，可以继续输入。";
        row(id, { type: "assistant", content: reply });
        update(id, {
          sessionUpdate: "agent_message_chunk",
          content: { type: "text", text: reply },
        });
        const usage = { input_tokens: 100, output_tokens: 24, api_duration_ms: 1200 };
        update(id, {
          sessionUpdate: "turn_completed",
          prompt_id: `fixture-${currentTurn}`,
          stop_reason: "end_turn",
          usage,
        });
        // Deliberately omit the RPC result for this phrase, reproducing the original stuck state.
        if (!text.includes("只发结束事件")) result({ stopReason: "end_turn", usage });
      },
      text.includes("慢速") ? 15000 : 1200,
    );
  });
