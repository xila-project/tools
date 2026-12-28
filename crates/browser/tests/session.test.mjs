// Tests of the built module with a simulated board. The rules of the session have
// their tests in crates/console: these tests check the names and the types.
// `mise run test:browser` builds the module first.

import assert from "node:assert/strict";
import { createHash, randomBytes } from "node:crypto";
import { readFile } from "node:fs/promises";
import { test } from "node:test";
import { crc32 } from "node:zlib";

const module = new URL("../../../target/browser-module/", import.meta.url);
const { ConsoleSession, default: start, serialSettings } = await import(
  new URL("xila_tools_browser.js", module)
);
const { memory } = await start({
  module_or_path: await readFile(new URL("xila_tools_browser_bg.wasm", module)),
});
// Node.js removes the types. The page uses the module that this file started.
const { connect } = await import("./page.ts");

const DONE = [0x82];
const states = {
  "account-required": 0,
  "sign-in-required": 1,
  disabled: 2,
  unprivileged: 3,
  privileged: 4,
};

const little = (value, size) =>
  Array.from({ length: size }, (_, index) => Math.floor(value / 256 ** index) % 256);
const field = (value) => {
  const bytes = Buffer.from(value);
  return [...little(bytes.length, 2), ...bytes];
};
const failure = (code, text) => [0x83, code, ...field(text)];
const property = (identifier, value) => [0x8a, identifier, ...field(value)];
const welcome = (state, services = 1) => [0x81, 5, states[state], ...little(512, 2), services];

function frame(number, body) {
  const bytes = Buffer.from([number, ...body]);
  return Buffer.from(`~XC${Buffer.concat([bytes, Buffer.from(little(crc32(bytes), 4))]).toString("base64")}\n`);
}

/** A session and the board at the other end of its cable. */
class Board {
  now = 1000.125;
  number = 0;

  constructor(options) {
    this.session = new ConsoleSession(options);
  }

  static open(state, options) {
    const board = new Board(options);
    board.session.open();
    board.expect(0x01, [5, 5]);
    board.answer(welcome(state));
    const status = { state, fileTransfer: true, debugging: false };
    assert.deepEqual(board.events(), [completed("open", { status })]);
    return board;
  }

  /** The session sent this request and nothing else. */
  expect(kind, body) {
    const [prefix, content] = [Buffer.from("~XC"), this.session.takeOutput()];
    assert.ok(content, "the session sent nothing");
    assert.equal(this.session.takeOutput(), undefined);
    assert.deepEqual(Buffer.from(content.subarray(0, 3)), prefix);
    const bytes = Buffer.from(Buffer.from(content.subarray(3)).toString(), "base64");
    this.number = bytes[0];
    assert.equal(bytes[1], kind);
    if (body) {
      assert.deepEqual([...bytes.subarray(2, -4)], body);
    }
  }

  answer(...bodies) {
    this.session.receive(Buffer.concat(bodies.map((body) => frame(this.number, body))), this.now);
  }

  events() {
    const events = [];
    for (let event; (event = this.session.nextEvent()); ) {
      events.push(event);
    }
    return events;
  }

  /** The only event is a failure of this kind. */
  expectFailure(type, code, message) {
    const [event, ...others] = this.events();
    assert.deepEqual(others, []);
    assert.equal(event.type, type);
    assertError(event.error, code, message);
  }
}

const completed = (request, fields) => ({ type: "completed", result: { request, ...fields } });

function assertError(error, code, message) {
  assert.ok(error instanceof Error);
  assert.equal(error.code, code);
  if (message !== undefined) {
    assert.equal(error.message, message);
  }
  return true;
}
const throwing = (code) => (error) => assertError(error, code);

test("the settings of the serial port", () => {
  assert.deepEqual(serialSettings(), {
    baudRate: 115200,
    dataTerminalReady: true,
    requestToSend: true,
  });
});

test("each value of the identity has its name", () => {
  const values = [
    [1, "test-board", { board: "test-board" }],
    [2, "0.1.0", { version: "0.1.0" }],
    [3, "0123abc", { commit: "0123abc" }],
    [4, "2026-12-28", { buildDate: "2026-12-28" }],
    [5, "test-target", { target: "test-target" }],
    [6, "sha256:00", { flashLayout: "sha256:00" }],
    [7, "fr", { locale: "fr" }],
    [8, "4096", { storageSize: 4096 }],
    [9, "1024", { storageFree: 1024 }],
    [10, "1", { storageFormat: 1 }],
    [11, "root", { userName: "root" }],
  ];
  const board = Board.open("privileged");
  // A value that the board does not give is not a member of the object.
  for (const sent of [values, values.slice(0, 1)]) {
    board.session.describe();
    board.expect(0x0b, []);
    board.answer(...sent.map(([identifier, value]) => property(identifier, value)), DONE);
    const identity = Object.assign({}, ...sent.map(([, , member]) => member));
    assert.deepEqual(board.events(), [completed("describe", { identity })]);
  }
});

test("a user signs in and allows management", () => {
  // JavaScript has UTF-16 text and the board UTF-8.
  const password = `${randomBytes(8).toString("hex")}é€😀`;
  const credentials = [...field("alice"), ...field(password)];
  for (const [state, method, request, kind] of [
    ["sign-in-required", "authenticate", "authenticate", 0x0c],
    ["account-required", "createFirstAccount", "create-first-account", 0x0d],
  ]) {
    const board = Board.open(state);
    board.session[method]("alice", password);
    board.expect(0x01);
    board.answer(welcome(state));
    board.expect(kind, credentials);
    board.answer(welcome("disabled"));
    const disabled = { state: "disabled", fileTransfer: true, debugging: false };
    assert.deepEqual(board.events(), [completed(request, { status: disabled })]);

    board.session.enable();
    board.expect(0x0e, []);
    board.answer(welcome("privileged", 3));
    const status = { state: "privileged", fileTransfer: true, debugging: true };
    assert.deepEqual(board.events(), [completed("enable", { status })]);
  }
});

test("the board and the module refuse a sign-in", () => {
  let board = Board.open("sign-in-required");
  board.session.authenticate("alice", randomBytes(8).toString("hex"));
  board.expect(0x01);
  board.answer(welcome("sign-in-required"));
  board.expect(0x0c);
  board.answer(failure(6, "Refused."));
  board.expectFailure("failed", "authentication-failed", "Refused.");
  assert.throws(
    () => board.session.authenticate("alice", randomBytes(100).toString("hex")),
    throwing("credentials-too-long"),
  );

  board = Board.open("account-required");
  assert.throws(() => board.session.createFirstAccount("alice", ""), throwing("invalid-argument"));
  assert.throws(() => board.session.list("/"), throwing("not-permitted"));
  assert.equal(board.session.takeOutput(), undefined);
});

test("files and directories", () => {
  const board = Board.open("privileged");
  const { session } = board;
  const content = randomBytes(300);
  const digest = createHash("sha256").update(content).digest();

  session.statistics("/file");
  board.expect(0x02, field("/file"));
  board.answer([0x84, 0, ...little(2 ** 40, 8)]);
  assert.deepEqual(board.events(), [
    completed("statistics", { statistics: { kind: "file", size: 2 ** 40 } }),
  ]);

  session.list("/");
  board.expect(0x03, field("/"));
  const kinds = [
    "file",
    "directory",
    "character-device",
    "block-device",
    "pipe",
    "socket",
    "symbolic-link",
  ];
  board.answer(...kinds.map((name, kind) => [0x85, kind, ...little(kind, 8), ...field(name)]), DONE);
  const entries = kinds.map((name, size) => ({ name, kind: name, size }));
  assert.deepEqual(board.events(), [completed("list", { entries })]);

  session.read("/file");
  board.expect(0x02);
  board.answer([0x84, 0, ...little(content.length, 8)]);
  board.expect(0x04, field("/file"));
  board.answer([0x86, ...field(content)], [0x87, 1, ...digest]);
  assert.deepEqual(board.events(), [
    { type: "progress", bytes: 300 },
    completed("read", { content: new Uint8Array(content) }),
  ]);

  session.write("/file", content, 0o640);
  board.expect(0x05, [...field("/file"), ...little(content.length, 8), ...little(0o640, 2)]);
  board.answer(DONE);
  board.expect(0x06, field(content.subarray(0, 176)));
  board.answer(DONE);
  board.expect(0x06, field(content.subarray(176)));
  board.answer(DONE);
  board.expect(0x07, [1, ...digest]);
  board.answer(DONE);
  assert.deepEqual(board.events(), [
    { type: "progress", bytes: 176 },
    { type: "progress", bytes: 300 },
    completed("write"),
  ]);
  for (const mode of [0o1000, 0x10000, -1, 1.5, Number.NaN]) {
    assert.throws(() => session.write("/file", content, mode), throwing("invalid-argument"));
  }

  session.remove("/file");
  board.expect(0x08, field("/file"));
  // The next request starts before the page reads the event of this one.
  board.answer(DONE);
  session.list("/");
  board.expect(0x03);
  board.answer(DONE);
  assert.deepEqual(board.events(), [completed("remove"), completed("list", { entries: [] })]);
});

test("the output of a program is not the log", () => {
  const board = Board.open("privileged");
  for (const [size, isOutputComplete] of [
    [6, true],
    [7, false],
  ]) {
    board.session.run("package", ["list", "two words"]);
    board.expect(0x09, [...field("package"), ...field("list\0two words")]);
    board.answer(DONE);
    board.session.receive(Buffer.from("Log\r\n"), board.now);
    board.answer([0x86, ...field("Output")], [0x88, ...little(-1, 4), ...little(size, 4)]);
    assert.deepEqual(board.events(), [
      { type: "text", text: new Uint8Array(Buffer.from("Log\n")) },
      { type: "output", output: new Uint8Array(Buffer.from("Output")) },
      completed("run", { exitStatus: -1, isOutputComplete }),
    ]);
  }
  board.session.run("server", [], 500);
  board.expect(0x09);
  board.answer(DONE);
  board.session.advance(board.now + 500);
  board.expectFailure("closed", "no-answer");
});

test("each failure of the board has its code", () => {
  const board = Board.open("privileged");
  for (const [number, code] of [
    [0, "invalid-argument"],
    [1, "not-found"],
    [2, "permission-denied"],
    [3, "transfer-damaged"],
    [4, "transfer-damaged"],
    [5, "failed"],
  ]) {
    board.session.remove("/file");
    board.expect(0x08);
    board.answer(failure(number, "Text of the board."));
    board.expectFailure("failed", code, "Text of the board.");
  }
});

test("the times keep the session open", () => {
  const board = Board.open("privileged");
  const { session } = board;
  assert.equal(session.lastAnswer(), board.now);
  assert.equal(session.nextDeadline(), board.now + 3000);
  session.advance(board.now + 2999);
  assert.equal(session.takeOutput(), undefined);
  // The time of `nextDeadline` is sufficient, without an error of the rounding.
  board.now = session.nextDeadline();
  session.advance(board.now);
  board.expect(0x01);
  board.answer(welcome("disabled"));
  assert.equal(session.lastAnswer(), board.now);
  const status = { state: "disabled", fileTransfer: true, debugging: false };
  assert.deepEqual(board.events(), [{ type: "status", status }]);

  session.end();
  assert.throws(() => session.describe(), throwing("busy"));
  board.expect(0x0a, []);
  board.answer(DONE);
  assert.deepEqual(board.events(), [{ type: "closed" }]);
  assert.equal(session.nextDeadline(), undefined);
  assert.throws(() => session.describe(), throwing("not-permitted"));

  // The same object opens a session again.
  session.open();
  board.expect(0x01);
  board.answer(welcome("privileged"));
  board.events();
  session.interrupt();
  assert.deepEqual([...session.takeOutput()], [0x03]);
  assert.deepEqual(board.events(), [{ type: "closed" }]);
  session.free();
});

test("the options change the limits", () => {
  const board = Board.open("privileged", {
    frames: "long",
    answerTimeout: 1500,
    maximumSize: 299,
  });
  const content = randomBytes(300);
  board.session.write("/file", content);
  board.expect(0x05, [...field("/file"), ...little(content.length, 8), 0xff, 0xff]);
  board.answer(DONE);
  board.expect(0x06, field(content));
  board.answer(failure(5, "Full."));
  board.expectFailure("failed", "failed", "Full.");

  board.session.read("/file");
  board.expect(0x02);
  board.answer([0x84, 0, ...little(300, 8)]);
  board.expectFailure("failed", "too-large");

  board.session.describe();
  board.expect(0x0b);
  // The time of a request starts with the first value that the page gives after it.
  board.session.advance(board.now);
  assert.equal(board.session.nextDeadline(), board.now + 1500);
  board.session.advance(board.now + 1500);
  board.expectFailure("closed", "no-answer");
});

test("another version of the protocol closes the session", () => {
  for (const [version, code] of [
    [4, "board-older"],
    [6, "module-older"],
  ]) {
    const board = new Board();
    board.session.open();
    board.expect(0x01);
    board.answer([0x89, version, version]);
    board.expectFailure("closed", code);
  }
});

test("the module overwrites the content of a file and the received bytes", () => {
  const contains = (bytes) => Buffer.from(memory.buffer).includes(bytes);
  const board = Board.open("privileged");
  // More than one block of the digest, which keeps a part of the last block.
  const content = Buffer.from(randomBytes(512).toString("hex"));
  const parts = [0, 1, 2, 3, 4, 5, 6, 7].map((index) => content.subarray(index * 128, index * 128 + 64));
  board.session.write("/file", content);
  board.expect(0x05);
  assert.ok(contains(content));
  board.answer(failure(5, "Full."));
  board.expectFailure("failed", "failed");
  assert.deepEqual(parts.filter(contains), []);

  assert.throws(() => board.session.write("/file", content, 0o1000), throwing("invalid-argument"));
  assert.deepEqual(parts.filter(contains), []);

  const received = frame(board.number + 1, [0x86, ...field(randomBytes(300))]);
  board.session.receive(received, board.now);
  assert.ok(!contains(received.subarray(3, 67)));
  assert.ok(!contains(received.subarray(-65, -1)));
});

test("the loop of a page", async (context) => {
  let now = 5000;
  context.mock.method(performance, "now", () => now);
  context.mock.timers.enable({ apis: ["setTimeout"] });
  const pass = (time) => {
    for (const end = now + time; now < end; ) {
      now += 1;
      context.mock.timers.tick(1);
    }
  };
  const sent = [];
  let receive;
  const port = {
    open: async () => {},
    setSignals: async () => {},
    write: (bytes) => sent.push(Buffer.from(Buffer.from(bytes.subarray(3)).toString(), "base64")),
    onReceive: (callback) => {
      receive = callback;
      return () => {
        receive = undefined;
      };
    },
  };
  /** The page sent this request and nothing else. */
  const answer = (kind, ...bodies) => {
    assert.deepEqual(sent.map((bytes) => bytes[1]), [kind]);
    const [[number]] = sent.splice(0);
    receive(Buffer.concat(bodies.map((body) => frame(number, body))));
  };
  const events = [];
  let react;
  const page = await connect(port, (event) => {
    events.push(event.type);
    react?.(event);
  });
  answer(0x01, welcome("privileged"));

  // The timer keeps the session open, and repeats a request 3 seconds after its start.
  pass(3000);
  answer(0x01, welcome("privileged"));
  pass(2900);
  page.request((session) => session.remove("/file"));
  assert.equal(sent.length, 1);
  pass(2990);
  assert.equal(sent.length, 1);
  pass(20);
  assert.deepEqual(sent.splice(0, 1)[0], sent[0]);
  // The function for the events can start the next request.
  react = ({ type }) => {
    react = undefined;
    assert.equal(type, "completed");
    page.request((session) => session.list("/"));
  };
  answer(0x08, DONE);
  answer(0x03, DONE);
  assert.throws(() => page.request((session) => session.enable()), throwing("not-permitted"));
  assert.deepEqual(events, ["completed", "completed", "completed"]);

  // A removed cable during a request. The function for the events closes the page.
  page.request((session) => session.list("/"));
  react = () => page.close();
  page.request((session) => session.interrupt());
  assert.equal(events.at(-1), "closed");
  assert.equal(receive, undefined);
  // No timer uses the released session.
  pass(60_000);
  page.close();
});
