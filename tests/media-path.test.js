"use strict";

const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("fs");
const os = require("os");
const path = require("path");
const { pathToFileURL } = require("url");
const { AcpClient } = require("../src/acp");

function client() {
  return new AcpClient({ cliPath: "grok", cwd: process.cwd() });
}

test("extractMedia does not stat paths mentioned in text", () => {
  const calls = [];
  const orig = fs.existsSync;
  fs.existsSync = (p) => {
    calls.push(String(p));
    return false;
  };
  try {
    const c = client();
    const media = [];
    c.on("mediaContent", (item) => media.push(item));
    const started = Date.now();
    c.extractMedia({
      text: "https://example.com/assets/preview.gif\n//cdn.example.com/i/abc.webp\nD:\\no\\such\\shot.png",
      nested: { path: "\\\\server\\share\\a.png" },
      web: { path: "https://example.com/pic.webp" },
    });
    assert.ok(Date.now() - started < 500);
    assert.equal(media.length, 0);
    assert.equal(calls.length, 0);
  } finally {
    fs.existsSync = orig;
  }
});

test("extractMedia shows image blocks and resource files, not paths mentioned in text", () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "gd-media-"));
  const file = path.join(dir, "shot.png");
  fs.writeFileSync(file, Buffer.from([0x89, 0x50, 0x4e, 0x47]));
  try {
    const c = client();
    const media = [];
    c.on("mediaContent", (item) => media.push(item));
    c.extractMedia({ text: "see " + file, nested: { path: file } });
    assert.equal(media.length, 0);
    c.extractMedia({ type: "resource", uri: pathToFileURL(file).href });
    c.extractMedia({ type: "image", mimeType: "image/png", data: "abc" });
    assert.equal(media.length, 2);
    assert.equal(media[0].kind, "path");
    assert.equal(media[0].path, file);
    assert.equal(media[0].mimeType, "image/png");
    assert.equal(media[1].kind, "base64");
    assert.equal(media[1].data, "abc");
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
});
