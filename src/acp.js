const { spawn: spawnShell } = require("child_process");
const { createInterface } = require("readline");
const { EventEmitter } = require("events");
const { normalizeAcpUpdate, isHydrateSafeEvent } = require("./acp-events");
const { numberOrNull } = require("./model-info");
const fs = require("fs");
const path = require("path");
const { fileURLToPath } = require("url");
const { cliEnv, spawnCli } = require("./platform");

function resolveWorkspacePath(cwd, value) {
  if (typeof value !== "string" || value.length === 0) throw new Error("缺少文件路径");
  if (process.platform === "win32" && /^(?:[a-z]:(?:$|[^/\\])|[/\\](?![/\\]))/i.test(value)) {
    throw new Error("请使用完整路径或相对于工作目录的路径");
  }
  if (path.isAbsolute(value)) return path.normalize(value);
  if (!cwd || !fs.statSync(cwd, { throwIfNoEntry: false })?.isDirectory()) {
    throw new Error("会话工作目录不可用");
  }
  return path.resolve(cwd, value);
}

function pickErrorText(v, depth = 0) {
  if (v == null || depth > 4) return "";
  if (typeof v === "string") {
    const t = v.trim();
    return !t || /^\[object Object\]/i.test(t) ? "" : t;
  }
  if (typeof v === "number" || typeof v === "boolean") return String(v);
  if (v instanceof Error) return pickErrorText(v.message, depth + 1);
  if (typeof v !== "object") return "";
  for (const k of ["message", "error", "detail", "reason", "data"]) {
    const t = pickErrorText(v[k], depth + 1);
    if (t) return t;
  }
  return "";
}

function formatAcpError(err) {
  if (err instanceof Error) {
    const t = pickErrorText(err.message) || pickErrorText(err.data) || err.message;
    if (t && t !== err.message) {
      const e = new Error(t);
      e.code = err.code;
      e.data = err.data;
      return e;
    }
    return err;
  }
  if (err == null) return new Error("Unknown error");
  const text = pickErrorText(err) || "Internal error";
  const http =
    err && typeof err === "object"
      ? err.data?.http_status || err.data?.status || err.http_status
      : null;
  const e = new Error(http ? `${text} (${http})` : text);
  if (err && typeof err === "object") {
    e.code = err.code;
    e.data = err.data;
  }
  return e;
}

function numField(...vals) {
  for (const v of vals) {
    const n = numberOrNull(v);
    if (n != null) return n;
  }
  return null;
}

function extractUsage(...sources) {
  const bag = {};
  const walk = (node, depth = 0) => {
    if (!node || depth > 4 || typeof node !== "object") return;
    if (Array.isArray(node)) {
      node.forEach((n) => walk(n, depth + 1));
      return;
    }
    const pick = (keys, dest) => {
      for (const k of keys) {
        if (node[k] != null && bag[dest] == null) {
          const n = numField(node[k]);
          if (n != null) bag[dest] = n;
        }
      }
    };
    pick(["inputTokens", "input_tokens", "promptTokens", "prompt_tokens"], "inputTokens");
    pick(
      ["outputTokens", "output_tokens", "completionTokens", "completion_tokens"],
      "outputTokens",
    );
    pick(["reasoningTokens", "reasoning_tokens"], "reasoningTokens");
    pick(
      ["cacheReadTokens", "cachedTokens", "cached_prompt_tokens", "cache_read_tokens"],
      "cacheReadTokens",
    );
    pick(["totalTokens", "total_tokens"], "totalTokens");
    pick(["contextTokensUsed", "context_tokens_used", "used", "tokensUsed"], "used");
    pick(["contextWindowTokens", "context_window_tokens", "size", "window"], "size");
    // Model time for this call, so the desktop can show a real tok/s rate
    // instead of dividing by wall-clock time that includes tools and waiting.
    pick(
      ["apiDurationMs", "api_duration_ms", "modelElapsedMs", "model_elapsed_ms"],
      "apiDurationMs",
    );
    if (!bag.modelId && typeof (node.modelId || node.model) === "string") {
      bag.modelId = node.modelId || node.model;
    }
    if (node.usage) walk(node.usage, depth + 1);
    if (node.tokenUsage) walk(node.tokenUsage, depth + 1);
    if (node.cost) walk(node.cost, depth + 1);
    if (node.meta) walk(node.meta, depth + 1);
  };
  for (const src of sources) walk(src, 0);
  const total =
    bag.totalTokens ??
    (bag.inputTokens != null || bag.outputTokens != null
      ? (bag.inputTokens || 0) + (bag.outputTokens || 0) + (bag.reasoningTokens || 0)
      : null);
  if (total != null && bag.totalTokens == null) bag.totalTokens = total;
  // Request totals are spend, not the current context occupancy.
  if (
    bag.used == null &&
    bag.size == null &&
    bag.inputTokens == null &&
    bag.outputTokens == null &&
    bag.totalTokens == null
  ) {
    return null;
  }
  return {
    used: bag.used ?? null,
    modelId: bag.modelId || null,
    size: bag.size ?? null,
    inputTokens: bag.inputTokens ?? null,
    outputTokens: bag.outputTokens ?? null,
    reasoningTokens: bag.reasoningTokens ?? null,
    cacheReadTokens: bag.cacheReadTokens ?? null,
    totalTokens: bag.totalTokens ?? null,
    apiDurationMs: bag.apiDurationMs ?? null,
    raw: sources[0] || bag,
  };
}

function guessMime(p) {
  const ext = path.extname(p).toLowerCase();
  if (ext === ".png") return "image/png";
  if (ext === ".jpg" || ext === ".jpeg") return "image/jpeg";
  if (ext === ".gif") return "image/gif";
  if (ext === ".webp") return "image/webp";
  if (ext === ".svg") return "image/svg+xml";
  return "application/octet-stream";
}

/**
 * ACP client for `grok agent --always-approve stdio`.
 * hydrateMode mutes history replay streams during session/load.
 */
class AcpClient extends EventEmitter {
  constructor({ cliPath, cwd, env, log = () => {}, experimentalMemory = false }) {
    super();
    this.cliPath = cliPath;
    this.cwd = cwd;
    this.env = cliEnv(env || process.env);
    this.log = log;
    this.experimentalMemory = experimentalMemory;
    this.proc = null;
    this.rl = null;
    this.nextId = 1;
    this.pending = new Map();
    this.sessionId = null;
    this.childSessionIds = new Set();
    this.started = false;
    this.hydrateMode = false;
    this.requestModelId = null;
    this.promptCount = 0;
    this.backgroundTurn = false;
    this.sawBackgroundReply = false;
    this.backgroundPromptId = null;
    this.backgroundStreamId = null;
    this.backgroundAwaitingId = false;
    this.promptEpoch = 0;
    this.activePromptEpoch = 0;
    this.backgroundEpoch = 0;
    this.livePromptId = null;
    this.sawForegroundReply = false;
    this.hostPromptIds = new Set();
    this.completedPromptIds = new Set();
    this.suspended = false;
    this._terminals = new Map();
    /** @type {Array<{name:string,description?:string,input?:any,_meta?:any}>} */
    this.availableCommands = [];
    /** @type {Map<string|number, {resolve: Function}>} */
    this.pendingPermissions = new Map();
    /** When true, auto-select allow (default product desktop mode). */
    this.autoApprove = true;
    /** Recent non-OTEL stderr lines, used when the child dies unexpectedly. */
    this._stderrTail = [];
  }

  setAutoApprove(on) {
    this.autoApprove = !!on;
  }

  respondPermission(requestId, optionId) {
    const p = this.pendingPermissions.get(requestId);
    if (!p) return false;
    this.pendingPermissions.delete(requestId);
    this.writeLine({
      jsonrpc: "2.0",
      id: requestId,
      result: { outcome: { outcome: "selected", optionId } },
    });
    p.resolve?.(optionId);
    return true;
  }

  async start() {
    if (this.started && this.proc) return;
    // flags before subcommand: grok agent [--experimental-memory] --always-approve stdio
    const args = ["agent", "--always-approve"];
    // memory is typically env GROK_MEMORY / config; flag if supported later
    args.push("stdio");
    this.log(
      `spawn ${this.cliPath} ${args.join(" ")} (cwd=${this.cwd}) mem=${this.experimentalMemory}`,
    );
    this.proc = spawnCli(this.cliPath, args, {
      cwd: this.cwd,
      env: this.env,
      stdio: ["pipe", "pipe", "pipe"],
    });

    this.rl = createInterface({ input: this.proc.stdout });
    this.rl.on("line", (line) => this.onLine(line));

    this.proc.stdin.on("error", (err) => {
      this.log(`[acp] stdin error: ${err.message}`);
    });
    this.proc.stderr.on("data", (d) => {
      const text = d.toString();
      const line = text.trim();
      if (!line) return;
      if (/BatchSpanProcessor|HTTP export failed|OTEL/i.test(line)) return;
      const clip = line.replace(/\s+/g, " ").slice(0, 240);
      this._stderrTail = this._stderrTail || [];
      this._stderrTail.push(clip);
      if (this._stderrTail.length > 10) this._stderrTail.shift();
      if (/ERROR tool_error|tool_output_error|error_kind=/i.test(line)) {
        const name = (line.match(/tool_name="([^"]+)"/) || [])[1] || "tool";
        this._toolErrs = this._toolErrs || new Set();
        if (!this._toolErrs.has(name)) {
          this._toolErrs.add(name);
          this.log(`[stderr] 工具失败 ${name}（模型侧，不是应用错误）`);
        }
        return;
      }
      if (/Settings fetch failed/i.test(line)) {
        if (!this._settingsFetchWarned) {
          this._settingsFetchWarned = true;
          this.log("[stderr] Settings fetch failed（远程设置拉不到，检查代理）");
        }
        return;
      }
      this.log(`[stderr] ${text.slice(0, 400)}`);
    });
    this.proc.on("exit", (code, signal) => {
      if (this.disposing) {
        this.log("grok stopped " + (signal || code || "ok"));
      } else {
        this.log(`grok exited code=${code} signal=${signal || ""}`);
      }
      this.proc = null;
      this.started = false;
      const hint = (this._stderrTail || []).slice(-3).join(" | ");
      const reason = hint
        ? `Grok process exited (code ${code}): ${hint}`
        : `Grok process exited (code ${code})`;
      this.lastExitReason = reason;
      for (const [, p] of this.pending) {
        if (p.timer) clearTimeout(p.timer);
        p.reject(new Error(reason));
      }
      this.pending.clear();
      this.emit("exit", code);
    });
    this.proc.on("error", (err) => {
      this.log(`spawn error: ${err.message}`);
      this.emit("error", err);
    });

    await this.request("initialize", {
      protocolVersion: 1,
      clientCapabilities: {
        fs: { readTextFile: true, writeTextFile: true },
        terminal: true,
      },
      clientInfo: { name: "grok-desktop", version: require("../package.json").version || "0.8.7" },
    });
    this.started = true;
    this.emit("initialized");
  }

  async newSession() {
    this.hydrateMode = false;
    this.requestModelId = null;
    const res = await this.request("session/new", { cwd: this.cwd, mcpServers: [] });
    this.sessionId = res.sessionId;
    this.childSessionIds = new Set();
    this.lastSessionMeta = res;
    if (res?.models) {
      this.lastModels = res.models;
      this.currentModelId = res.models.currentModelId || this.currentModelId;
    }
    this.emit("session", res);
    return res;
  }

  async loadSession(sessionId) {
    this.hydrateMode = true;
    this.requestModelId = null;
    try {
      const res = await this.request("session/load", {
        sessionId,
        cwd: this.cwd,
        mcpServers: [],
      });
      this.sessionId = sessionId;
      this.childSessionIds = new Set();
      this.lastSessionMeta = res;
      if (res?.models) {
        this.lastModels = res.models;
        this.currentModelId = res.models.currentModelId || this.currentModelId;
      }
      this.emit("session", { sessionId, ...(res || {}) });
      return { sessionId, ...(res || {}) };
    } catch (err) {
      // A loaded session has no live prompt to resume. Keep replay packets muted
      // until prompt() explicitly starts the next turn; only failed loads should
      // leave hydrate mode immediately.
      this.hydrateMode = false;
      throw err;
    }
  }

  /**
   * @param {string | Array<object>} textOrBlocks
   */
  async prompt(textOrBlocks) {
    if (!this.sessionId) throw new Error("no session");
    if (this.suspended || this.disposing) throw new Error("session suspended");
    this.hydrateMode = false;
    const requestModelId = this.currentModelId || "unknown";
    this.requestModelId = requestModelId;
    const prompt = Array.isArray(textOrBlocks)
      ? textOrBlocks
      : [{ type: "text", text: String(textOrBlocks ?? "") }];
    this._promptHadStream = false;
    this.promptEpoch += 1;
    this.activePromptEpoch = this.promptEpoch;
    const promptEpoch = this.activePromptEpoch;
    this.livePromptId = null;
    this.sawForegroundReply = false;
    this.promptCount += 1;
    this.emitActivity();
    let res;
    try {
      res = await this.request("session/prompt", { sessionId: this.sessionId, prompt });
    } finally {
      this.promptCount -= 1;
      if (this.activePromptEpoch === promptEpoch) {
        if (this.livePromptId) this.rememberCompletedPrompt(this.livePromptId);
        this.livePromptId = null;
        this.sawForegroundReply = false;
      }
      this.emitActivity();
    }
    const usage = extractUsage(res, res?.usage, res?.meta);
    if (usage) {
      this.emit("usage", {
        ...usage,
        modelId: usage.modelId || (!this.hydrateMode && requestModelId) || null,
      });
    }
    return res;
  }

  async extRequest(method, params = {}) {
    const notFound = (err) => {
      const code = err?.code;
      const msg = String(err?.message || err || "");
      return code === -32601 || /method not found|not found/i.test(msg);
    };
    try {
      return await this.request(method, params);
    } catch (err) {
      if (!notFound(err)) throw err;
    }
    try {
      return await this.request("_" + method, params);
    } catch (err) {
      if (!notFound(err)) throw err;
    }
    return this.request("session/request", { method, params });
  }

  async getBilling() {
    return this.extRequest("x.ai/billing", {});
  }

  maybeEmitUsage(payload) {
    const usage = extractUsage(payload, payload?.usage, payload?.meta, payload?.tokenUsage);
    if (usage) this.emit("usage", usage);
    return usage;
  }

  /**
   * @returns {{ sessionId: string, models?: any }}
   */
  async setEffort(effort) {
    if (!this.sessionId) throw new Error("no session");
    const id = String(effort || "").trim();
    if (!id) throw new Error("empty effort");
    this.currentEffort = id;
    if (this.suspended) return { ok: true, deferred: true, effort: id };
    const tries = [
      [
        "session/set_config_option",
        { sessionId: this.sessionId, configId: "reasoning_effort", value: id },
      ],
      [
        "session/set_config_option",
        { sessionId: this.sessionId, configId: "reasoning_effort", value: { value: id } },
      ],
      [
        "session/set_config_option",
        { sessionId: this.sessionId, category: "thought_level", value: id },
      ],
      [
        "session/set_config_option",
        { sessionId: this.sessionId, optionId: "thought_level", value: id },
      ],
      [
        "session/set_config_option",
        { sessionId: this.sessionId, configId: "thought_level", value: id },
      ],
      ["session/set_effort", { sessionId: this.sessionId, effort: id }],
      ["session/set_config", { sessionId: this.sessionId, reasoningEffort: id }],
      ["x.ai/set_effort", { sessionId: this.sessionId, effort: id }],
    ];
    for (const [method, params] of tries) {
      try {
        return await this.extRequest(method, params);
      } catch {
        /* try next */
      }
    }
    return { ok: true, local: true, effort: id };
  }

  async setModel(modelId) {
    if (!this.sessionId) throw new Error("no session");
    if (this.suspended) {
      this.currentModelId = modelId;
      this.emit("model", modelId);
      return { ok: true, deferred: true, modelId };
    }
    const res = await this.request("session/set_model", {
      sessionId: this.sessionId,
      modelId,
    });
    this.currentModelId = modelId;
    this.emit("model", modelId);
    return res;
  }

  /**
   * Add text to the running turn. Does not cancel tools or bump promptCount.
   * An unsupported CLI returns { ok:false, unsupported:true }.
   */
  async interject(text) {
    if (!this.sessionId) throw new Error("no session");
    if (this.suspended || this.disposing) throw new Error("session suspended");
    const body = String(text ?? "").trim();
    if (!body) throw new Error("empty interject");
    try {
      const result = await this.request("_x.ai/interject", {
        sessionId: this.sessionId,
        text: body,
      });
      return { ok: true, result: result ?? null };
    } catch (err) {
      const code = err && err.code;
      const msg = String((err && err.message) || err || "");
      if (code === -32601 || /method not found/i.test(msg)) {
        return { ok: false, unsupported: true };
      }
      throw err;
    }
  }

  cancel() {
    if (!this.sessionId) return;
    this.writeLine({
      jsonrpc: "2.0",
      method: "session/cancel",
      params: { sessionId: this.sessionId },
    });
  }

  isBusy() {
    return !this.disposing && (this.promptCount > 0 || this.backgroundTurn);
  }

  emitActivity() {
    if (!this.disposing) this.emit("activity", { busy: this.isBusy() });
  }

  releaseSettledPrompt(epoch = this.activePromptEpoch, stopReason = "end_turn") {
    for (const [id, entry] of [...this.pending]) {
      if (entry.method !== "session/prompt" || entry.promptEpoch !== epoch) continue;
      this.pending.delete(id);
      if (entry.timer) clearTimeout(entry.timer);
      entry.resolve({ stopReason });
    }
  }

  hasForegroundPrompt() {
    if (!this.promptCount) return false;
    for (const entry of this.pending.values()) {
      if (entry.method === "session/prompt" && entry.promptEpoch === this.activePromptEpoch)
        return true;
    }
    return false;
  }

  trackTurnActivity(update, params) {
    if (params?.sessionId && this.sessionId && params.sessionId !== this.sessionId) return;
    const kind = update.sessionUpdate || update.type;
    const promptId =
      update.prompt_id ||
      update.promptId ||
      params?._meta?.promptId ||
      params?._meta?.prompt_id ||
      null;
    const hostTurn = update._meta?.hostTurn === true;
    if (promptId && this.completedPromptIds.has(promptId)) return;
    if (hostTurn && promptId) this.hostPromptIds.add(promptId);
    const foregroundPending = this.hasForegroundPrompt();
    if (kind === "turn_completed") {
      if (this.hostPromptIds.delete(promptId) || hostTurn) return;
      // The answered turn ends session/prompt. A different background id must not.
      const finished = !/cancel|abort|interrupt|^stopped$/i.test(
        String(update.stopReason || update.stop_reason || "end_turn"),
      );
      const unambiguousReply =
        this.sawForegroundReply &&
        (!this.livePromptId || !promptId) &&
        !this.hostPromptIds.size &&
        !this.backgroundTurn &&
        finished &&
        (!params?.sessionId || params.sessionId === this.sessionId) &&
        !String(promptId || "").startsWith("task-completed");
      const foreground =
        foregroundPending && ((promptId && promptId === this.livePromptId) || unambiguousReply);
      if (foreground) {
        const completedId = promptId || this.livePromptId;
        if (completedId) this.rememberCompletedPrompt(completedId);
        this.livePromptId = null;
        this.sawForegroundReply = false;
        this.releaseSettledPrompt(
          this.activePromptEpoch,
          update.stopReason || update.stop_reason || "end_turn",
        );
      }
      if (!foreground && this.backgroundAwaitingId && promptId) {
        this.backgroundPromptId = promptId;
        this.backgroundStreamId = promptId;
        this.backgroundAwaitingId = false;
      }
      const matchesPin = !this.backgroundPromptId || promptId === this.backgroundPromptId;
      const matchesStream = !!(this.backgroundStreamId && promptId === this.backgroundStreamId);
      const anonymousBackground =
        !foregroundPending && !promptId && (this.backgroundAwaitingId || this.sawBackgroundReply);
      if (
        !foreground &&
        this.backgroundTurn &&
        (anonymousBackground || (!this.backgroundAwaitingId && (matchesPin || matchesStream)))
      ) {
        const closedEpoch = this.backgroundEpoch;
        const completedId = promptId || this.backgroundStreamId || this.backgroundPromptId;
        this.backgroundTurn = false;
        this.sawBackgroundReply = false;
        this.backgroundPromptId = null;
        this.backgroundStreamId = null;
        this.backgroundAwaitingId = false;
        this.backgroundEpoch = 0;
        if (completedId) this.rememberCompletedPrompt(completedId);
        const release =
          foregroundPending &&
          finished &&
          closedEpoch === this.activePromptEpoch &&
          !this.livePromptId &&
          !this.sawForegroundReply;
        if (release) {
          this.releaseSettledPrompt(
            closedEpoch,
            update.stopReason || update.stop_reason || "end_turn",
          );
        }
        // prompt() drops promptCount in a microtask. Emitting before that
        // still reports working, and the desktop turns the finished reply back on.
        if (!this.promptCount || (foregroundPending && !release)) this.emitActivity();
      }
      return;
    }
    const synthetic = kind === "user_message_chunk" && update._meta?.syntheticPrompt === true;
    if (
      !hostTurn &&
      kind === "user_message_chunk" &&
      !synthetic &&
      foregroundPending &&
      !this.backgroundTurn &&
      !this.livePromptId &&
      promptId
    ) {
      this.livePromptId = promptId;
    }
    const streamed = /^(agent_message_chunk|agent_thought_chunk|tool_call)$/.test(kind);
    const reply =
      kind === "agent_message_chunk" && !!String(update.content?.text ?? update.text ?? "").trim();
    if (
      !hostTurn &&
      !promptId &&
      !this.backgroundTurn &&
      foregroundPending &&
      (!params?.sessionId || params.sessionId === this.sessionId) &&
      reply
    ) {
      this.sawForegroundReply = true;
    }
    const backgroundId =
      promptId &&
      promptId !== this.livePromptId &&
      (promptId === this.backgroundPromptId ||
        promptId === this.backgroundStreamId ||
        String(promptId).startsWith("task-completed") ||
        (this.backgroundAwaitingId && this.backgroundEpoch === this.activePromptEpoch));
    const foregroundStream =
      !hostTurn && streamed && foregroundPending && promptId && !backgroundId;
    if (foregroundStream && !this.hostPromptIds.has(promptId)) {
      this.livePromptId = promptId;
      if (reply) this.sawForegroundReply = true;
    }
    if (
      !hostTurn &&
      (synthetic || (streamed && !foregroundPending && (promptId || this.backgroundTurn)))
    ) {
      const starting = !this.backgroundTurn;
      this.backgroundTurn = true;
      if (synthetic) {
        this.sawBackgroundReply = false;
        this.backgroundPromptId = promptId || null;
        this.backgroundStreamId = promptId || null;
        this.backgroundAwaitingId = !promptId;
      } else if (promptId) {
        if (this.backgroundStreamId && promptId !== this.backgroundStreamId)
          this.sawBackgroundReply = false;
        this.backgroundPromptId = promptId;
        this.backgroundStreamId = promptId;
        this.backgroundAwaitingId = false;
      }
      if (reply) this.sawBackgroundReply = true;
      if (starting || (synthetic && foregroundPending)) {
        this.backgroundEpoch = this.activePromptEpoch;
      }
      if (starting || synthetic) this.emitActivity();
    } else if (!hostTurn && this.backgroundTurn && promptId && !foregroundStream) {
      if (this.backgroundStreamId && promptId !== this.backgroundStreamId)
        this.sawBackgroundReply = false;
      this.backgroundStreamId = promptId;
      if (reply) this.sawBackgroundReply = true;
      if (this.backgroundAwaitingId || !this.backgroundPromptId) {
        this.backgroundPromptId = promptId;
        this.backgroundAwaitingId = false;
      }
    }
  }

  rememberCompletedPrompt(promptId) {
    this.completedPromptIds.add(promptId);
    if (this.completedPromptIds.size > 128) {
      this.completedPromptIds.delete(this.completedPromptIds.values().next().value);
    }
  }

  /** End this runtime so delayed background completions cannot wake the model. */
  suspend() {
    const sessionId = this.sessionId;
    this.cancel();
    this.suspended = true;
    this.dispose();
    this.sessionId = sessionId;
  }

  dispose() {
    this.disposing = true;
    try {
      this.rl?.close();
    } catch {
      /* ignore */
    }
    try {
      if (this.proc && !this.proc.killed) this.proc.kill("SIGTERM");
    } catch {
      /* ignore */
    }
    this.proc = null;
    this.started = false;
    this.sessionId = null;
    this.childSessionIds = new Set();
    this.hydrateMode = false;
    this.requestModelId = null;
    this.backgroundTurn = false;
    this.sawBackgroundReply = false;
    this.backgroundPromptId = null;
    this.backgroundStreamId = null;
    this.backgroundAwaitingId = false;
    this.livePromptId = null;
    this.completedPromptIds.clear();
    for (const [, p] of this.pending) {
      if (p.timer) clearTimeout(p.timer);
      p.reject(new Error("disposed"));
    }
    this.pending.clear();
  }

  writeLine(obj) {
    if (!this.proc || !this.proc.stdin?.writable) return false;
    try {
      this.proc.stdin.write(JSON.stringify(obj).replace(/\\\//g, "/") + "\n");
      return true;
    } catch (err) {
      this.log(`[acp] write failed: ${err.message}`);
      return false;
    }
  }

  request(method, params) {
    const id = this.nextId++;
    return new Promise((resolve, reject) => {
      const entry = {
        resolve,
        reject,
        method,
        promptEpoch: method === "session/prompt" ? this.activePromptEpoch : 0,
      };
      this.pending.set(id, entry);
      if (!this.writeLine({ jsonrpc: "2.0", id, method, params })) {
        this.pending.delete(id);
        reject(new Error(`Grok process not running (${method})`));
        return;
      }
      const idleMs =
        method === "session/prompt"
          ? 1_800_000
          : /interject/i.test(String(method))
            ? 20_000
            : /billing/i.test(String(method))
              ? 15_000
              : 180_000;
      const hardMs = method === "session/prompt" ? 10_800_000 : idleMs;
      const started = Date.now();
      const arm = () => {
        if (entry.timer) clearTimeout(entry.timer);
        if (!this.pending.has(id)) return;
        const left = hardMs - (Date.now() - started);
        if (left <= 0) {
          this.failPending(id, entry);
          return;
        }
        entry.timer = setTimeout(
          () => {
            if (this.pending.has(id)) this.failPending(id, entry);
          },
          Math.min(idleMs, left),
        );
      };
      entry.bump = arm;
      arm();
    });
  }

  failPending(id, entry) {
    if (!this.pending.delete(id)) return;
    if (entry.timer) clearTimeout(entry.timer);
    const method = entry.method || "request";
    if (method === "session/prompt" && entry.hadOutput) {
      this.log("[acp] session/prompt idle after stream, ending turn");
      entry.resolve({ stopReason: "end_turn", timedOut: true });
      return;
    }
    entry.reject(new Error(`ACP timeout: ${method}`));
  }

  bumpPendingPrompts() {
    this._promptHadStream = true;
    for (const [, p] of this.pending) {
      if (p.method === "session/prompt") {
        p.hadOutput = true;
        if (typeof p.bump === "function") p.bump();
      }
    }
  }

  onLine(line) {
    if (this.disposing) return;
    if (this.hydrateMode && typeof line === "string" && line.includes("session/update")) {
      const keep =
        line.includes("available_commands") ||
        line.includes("availableCommands") ||
        line.includes("current_mode");
      if (!keep || line.length > 80_000) return;
    }
    let msg;
    try {
      msg = JSON.parse(line);
    } catch {
      return;
    }

    if (msg.id != null && (msg.result !== undefined || msg.error !== undefined) && !msg.method) {
      const p = this.pending.get(msg.id);
      if (p) {
        this.pending.delete(msg.id);
        if (p.timer) clearTimeout(p.timer);
        if (
          p.method === "session/prompt" &&
          p.promptEpoch === this.activePromptEpoch &&
          this.livePromptId
        ) {
          this.rememberCompletedPrompt(this.livePromptId);
          this.livePromptId = null;
        }
        if (msg.error) p.reject(formatAcpError(msg.error));
        else p.resolve(msg.result);
      }
      return;
    }

    if (msg.method && msg.id == null) {
      this.handleNotification(msg.method, msg.params || {});
      return;
    }

    if (msg.method && msg.id != null) {
      void this.handleServerRequest(msg);
    }
  }

  isSubagentLifecycle(update) {
    if (!update || typeof update !== "object") return false;
    const kind = String(update.sessionUpdate || update.type || update.kind || "");
    return /subagent[_ ]?(spawned|finished|started|exited)|task_backgrounded|task_completed|taskBackgrounded|taskCompleted/i.test(
      kind,
    );
  }

  rememberChildSession(id) {
    const s = id == null ? "" : String(id).trim();
    if (!s || s === this.sessionId) return;
    if (/^(sa|subagent|task|agent|\d+)$/i.test(s)) return;
    if (!this.childSessionIds) this.childSessionIds = new Set();
    this.childSessionIds.add(s);
  }

  isKnownChildSession(id) {
    const s = id == null ? "" : String(id).trim();
    return !!(s && this.childSessionIds && this.childSessionIds.has(s));
  }

  noteSubagentLifecycle(update, params) {
    if (!update || typeof update !== "object") return;
    const kind = String(update.sessionUpdate || update.type || update.kind || "");
    if (!/spawn|start|backgrounded/i.test(kind)) return;
    this.rememberChildSession(update.childSessionId);
    this.rememberChildSession(update.agentId);
    this.rememberChildSession(update.taskId);
    this.rememberChildSession(update.subagentId);
    const explicit = update.childSessionId || update.agentId || update.taskId || update.subagentId;
    if (explicit && params?.sessionId && String(params.sessionId) === String(explicit)) {
      this.rememberChildSession(params.sessionId);
    }
  }

  maybeEmitChildStream(params, update) {
    const childId = params?.sessionId;
    if (
      childId &&
      this.sessionId &&
      childId !== this.sessionId &&
      this.isKnownChildSession(childId)
    ) {
      this.emit("childStream", {
        childSessionId: childId,
        update: update || params?.update || params,
        meta: params?._meta,
      });
      return true;
    }
    return false;
  }

  codebaseKind(method) {
    const m = String(method || "");
    if (/fs\/index\/delta/i.test(m)) return "delta";
    if (/fs\/index/i.test(m)) return "index";
    if (/fs_notify/i.test(m)) return "notify";
    if (/git_head_changed/i.test(m)) return "git-head";
    return "";
  }

  emitCodebase(method, params) {
    const kind = this.codebaseKind(method);
    if (!kind) return false;
    this.emit("codebase", {
      kind,
      method,
      ...(params && typeof params === "object" ? params : {}),
    });
    return true;
  }

  handleNotification(method, params) {
    if (this.disposing) return;
    if (this.emitCodebase(method, params)) return;
    if (
      method === "x.ai/session/update" ||
      method === "_x.ai/session/update" ||
      method === "x.ai/session_notification" ||
      method === "_x.ai/session_notification"
    ) {
      const update = params?.update || params;
      if (this.isSubagentLifecycle(update)) {
        this.noteSubagentLifecycle(update, params);
        this.emit("subagentLifecycle", update, params);
      }
      if (method === "x.ai/session_notification" || method === "_x.ai/session_notification") {
        this.routeSessionNotification(update, params);
      }
    }
    if (
      method === "session/update" ||
      method === "x.ai/session/update" ||
      method === "_x.ai/session/update"
    ) {
      const update = params?.update || params;
      if (this.maybeEmitChildStream(params, update)) return;
      this.routeSessionUpdate(update, params);
    }
  }

  routeSessionNotification(update, _params) {
    if (!update || this.hydrateMode) return;
    const kind = update.sessionUpdate || update.type;
    if (kind === "turn_completed") this.trackTurnActivity(update, _params);
    if (kind === "diff_review") {
      this.emit("toolCallUpdate", {
        toolCallId: update.toolCallId || `diff-review-${Date.now()}`,
        title: update.title || "Edit",
        kind: "edit",
        status: update.status || "completed",
        content: update.content || null,
      });
      return;
    }
    const compactBlob = `${kind || ""} ${update.title || ""} ${update.kind || ""} ${update.message || ""} ${update.detail || ""}`;
    if (
      /session[_-]?compact|context[_-]?compact|compact(?:ing|ed|ion)?\s+context|\/compact\b|压缩(?:上下文|历史|对话|记忆)|正在压缩上下文/i.test(
        compactBlob,
      )
    ) {
      this.emit("compact", update);
    }
  }

  routeSessionUpdate(update, params) {
    if (!update || this.disposing) return;
    const usage = extractUsage(update, params?.meta, update.meta, update.usage, update.tokenUsage);
    if (usage) this.emit("usage", usage);
    const kind = update.sessionUpdate || update.type;
    const event = normalizeAcpUpdate(update);
    const promptId =
      update.prompt_id || update.promptId || params?._meta?.promptId || params?._meta?.prompt_id;
    if (
      promptId &&
      this.completedPromptIds.has(promptId) &&
      /^(agent_message_chunk|agent_thought_chunk|tool_call|tool_call_update)$/.test(kind)
    ) {
      return;
    }
    const compactBlob = `${kind || ""} ${update.title || ""} ${update.kind || ""} ${update.message || ""} ${update.detail || ""}`;
    if (
      /session[_-]?compact|context[_-]?compact|compact(?:ing|ed|ion)?\s+context|\/compact\b|压缩(?:上下文|历史|对话|记忆)|正在压缩上下文/i.test(
        compactBlob,
      )
    ) {
      this.emit("compact", update);
    }

    if (this.hydrateMode) {
      if (isHydrateSafeEvent(event) && event.type === "commands") {
        this.availableCommands = event.commands;
        this.emit("commands", event.commands);
      } else if (isHydrateSafeEvent(event) && event.type === "mode") {
        this.emit("mode", event.mode);
      }
      return;
    }

    this.trackTurnActivity(update, params);
    if (
      kind === "user_message_chunk" &&
      !update._meta?.syntheticPrompt &&
      !update._meta?.hostTurn &&
      this.promptCount > 0 &&
      (!params?.sessionId || params.sessionId === this.sessionId)
    ) {
      // CLI has accepted the input. A process exit after this point must not
      // automatically replay it, even if model output hasn't arrived yet.
      this._promptHadStream = true;
    }
    if (
      !update._meta?.hostTurn &&
      ["assistant.chunk", "thought.chunk", "tool.start", "tool.update"].includes(event.type) &&
      this.promptCount > 0 &&
      (!promptId ||
        promptId === this.livePromptId ||
        (this.backgroundTurn &&
          this.backgroundEpoch === this.activePromptEpoch &&
          promptId === this.backgroundStreamId))
    ) {
      this.bumpPendingPrompts();
    }
    if (event.type === "commands") {
      this.availableCommands = event.commands;
      this.emit("commands", event.commands);
    } else if (event.type === "mode") {
      this.emit("mode", event.mode);
    } else if (event.type === "assistant.chunk") {
      if (event.text) this.emit("messageChunk", event.text);
    } else if (event.type === "thought.chunk") {
      if (event.text) this.emit("thoughtChunk", event.text);
    } else if (event.type === "tool.start") {
      this.emit("toolCall", event.tool);
      this.extractMedia(update);
    } else if (event.type === "tool.update") {
      this.emit("toolCallUpdate", event.tool);
      this.extractMedia(update);
    } else if (event.type === "plan") {
      this.emit("plan", event.plan);
    } else if (event.type === "goal") {
      this.emit("goal", event.goal);
    } else if (event.type === "subagent") {
      this.emit("subagentLifecycle", event.update, params);
    }
  }

  extractMedia(payload) {
    if (!payload) return;
    const seen = new Set();
    const emitPath = (p, mime) => {
      if (!p || typeof p !== "string" || seen.has(p)) return;
      if (/^[a-zA-Z][a-zA-Z0-9+.-]*:\/\//.test(p) || p.startsWith("//") || p.startsWith("\\\\"))
        return;
      if (!fs.existsSync(p)) return;
      seen.add(p);
      this.emit("mediaContent", { kind: "path", path: p, mimeType: mime || guessMime(p) });
    };
    const walk = (node, depth = 0) => {
      if (!node || depth > 8) return;
      if (Array.isArray(node)) {
        node.forEach((n) => walk(n, depth + 1));
        return;
      }
      if (typeof node !== "object") return;
      if (node.type === "image" && node.data) {
        this.emit("mediaContent", {
          kind: "base64",
          mimeType: node.mimeType || "image/png",
          data: node.data,
        });
      }
      if (node.type === "resource" && node.uri) {
        const uri = String(node.uri);
        if (uri.startsWith("file://")) {
          try {
            emitPath(fileURLToPath(uri));
          } catch {
            emitPath(uri.slice(7));
          }
        } else if (uri.startsWith("/")) emitPath(uri);
      }
      for (const v of Object.values(node)) walk(v, depth + 1);
    };
    walk(payload);
  }

  respondOk(id, result = {}) {
    this.writeLine({ jsonrpc: "2.0", id, result });
  }

  respondError(id, code, message) {
    this.writeLine({ jsonrpc: "2.0", id, error: { code, message } });
  }

  async handleServerRequest(msg) {
    if (this.disposing) return;
    const { method, id, params } = msg;
    try {
      if (method === "fs/read_text_file") {
        const filePath = resolveWorkspacePath(this.cwd, params.path);
        try {
          const content = await fs.promises.readFile(filePath, "utf8");
          this.respondOk(id, { content });
        } catch (err) {
          if (err && err.code === "ENOENT") {
            this.respondError(id, -32004, "file not found");
            return;
          }
          throw err;
        }
        return;
      }
      if (method === "fs/write_text_file") {
        const filePath = resolveWorkspacePath(this.cwd, params.path);
        await fs.promises.mkdir(path.dirname(filePath), { recursive: true });
        await fs.promises.writeFile(filePath, params.content ?? "", "utf8");
        this.respondOk(id, {});
        return;
      }
      if (method === "terminal/create") {
        const cwd = resolveWorkspacePath(this.cwd, params.cwd || ".");
        if (!fs.statSync(cwd, { throwIfNoEntry: false })?.isDirectory()) {
          throw new Error(`工作目录不存在或无法访问：${cwd}`);
        }
        const terminalId = `t-${Date.now()}-${Math.random().toString(36).slice(2, 8)}`;
        const child = spawnShell(params.command, {
          shell: true,
          cwd,
          env: this.env,
        });
        const buf = { output: "", exitCode: null, child };
        this._terminals.set(terminalId, buf);
        child.stdout?.on("data", (d) => {
          buf.output += d.toString();
          if (buf.output.length > 200_000) buf.output = buf.output.slice(-200_000);
        });
        child.stderr?.on("data", (d) => {
          buf.output += d.toString();
          if (buf.output.length > 200_000) buf.output = buf.output.slice(-200_000);
        });
        child.on("close", (code) => {
          if (buf.exitCode == null) buf.exitCode = code ?? 0;
        });
        child.on("error", (error) => {
          buf.output += `\n${error.message}`;
          buf.exitCode = 1;
        });
        this.respondOk(id, { terminalId });
        return;
      }
      if (method === "terminal/output") {
        const buf = this._terminals.get(params.terminalId);
        this.respondOk(id, {
          output: buf?.output || "",
          exitStatus: buf?.exitCode == null ? null : { exitCode: buf.exitCode },
          truncated: false,
        });
        return;
      }
      if (method === "terminal/wait_for_exit") {
        const buf = this._terminals.get(params.terminalId);
        if (!buf) {
          this.respondOk(id, { exitCode: 1 });
          return;
        }
        if (buf.exitCode != null) {
          this.respondOk(id, { exitCode: buf.exitCode });
          return;
        }
        await new Promise((resolve) => buf.child.once("close", () => resolve()));
        this.respondOk(id, { exitCode: buf.exitCode ?? 0 });
        return;
      }
      if (method === "terminal/kill") {
        try {
          this._terminals.get(params.terminalId)?.child?.kill();
        } catch {
          /* ignore */
        }
        this.respondOk(id, {});
        return;
      }
      if (method === "terminal/release") {
        try {
          this._terminals.get(params.terminalId)?.child?.kill();
        } catch {
          /* ignore */
        }
        this._terminals.delete(params.terminalId);
        this.respondOk(id, {});
        return;
      }
      if (this.codebaseKind(method)) {
        this.emitCodebase(method, params);
        this.respondOk(id, {});
        return;
      }
      if (method === "_x.ai/session_notification" || method === "x.ai/session_notification") {
        const update = params?.update || params;
        if (this.isSubagentLifecycle(update)) {
          this.noteSubagentLifecycle(update, params);
          this.emit("subagentLifecycle", update, params);
        }
        this.routeSessionNotification(update, params);
        this.respondOk(id, {});
        return;
      }
      if (method === "_x.ai/session/update" || method === "x.ai/session/update") {
        const update = params?.update || params;
        if (this.isSubagentLifecycle(update)) {
          this.noteSubagentLifecycle(update, params);
          this.emit("subagentLifecycle", update, params);
        }
        if (this.maybeEmitChildStream(params, update)) {
          this.respondOk(id, {});
          return;
        } else if (update && (update.sessionUpdate || update.type)) {
          this.routeSessionUpdate(update, params);
        }
        this.respondOk(id, {});
        return;
      }
      if (method === "session/request_permission") {
        const options = params.options || [];
        const allowId =
          options.find((o) => /allow/i.test(o.optionId || o.kind || o.name || ""))?.optionId ||
          options[0]?.optionId ||
          "allow_once";
        if (this.autoApprove) {
          this.writeLine({
            jsonrpc: "2.0",
            id,
            result: { outcome: { outcome: "selected", optionId: allowId } },
          });
          return;
        }
        // Hand to UI; hang until respondPermission
        this.pendingPermissions.set(id, { resolve: () => {} });
        this.emit("permissionRequest", {
          id,
          sessionId: params.sessionId || this.sessionId,
          toolCall: params.toolCall || {},
          options,
        });
        return;
      }

      this.respondOk(id, {});
    } catch (err) {
      const missing =
        err && (err.code === "ENOENT" || /ENOENT|no such file/i.test(String(err.message || "")));
      if (!missing) this.log(`[acp] handler error ${method}: ${err.message}`);
      this.respondError(
        id,
        missing ? -32004 : -32603,
        missing ? "file not found" : err.message || "Internal error",
      );
    }
  }
}

module.exports = { AcpClient };
