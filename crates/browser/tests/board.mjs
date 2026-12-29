// The built module and a simulated board for the tests.

import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { crc32 } from "node:zlib";

const module = new URL("../../../target/browser-module/", import.meta.url);
export const { ConsoleSession, default: start, serialSettings, timeZone } = await import(
  new URL("xila_tools_browser.js", module)
);
export const { memory } = await start({
  module_or_path: await readFile(new URL("xila_tools_browser_bg.wasm", module)),
});

export const DONE = [0x82];
const states = {
  "account-required": 0,
  "sign-in-required": 1,
  disabled: 2,
  unprivileged: 3,
  privileged: 4,
};

export const little = (value, size) =>
  Array.from({ length: size }, (_, index) => Math.floor(value / 256 ** index) % 256);
export const field = (value) => {
  const bytes = Buffer.from(value);
  return [...little(bytes.length, 2), ...bytes];
};
export const failure = (code, text) => [0x83, code, ...field(text)];
export const welcome = (state, services = 1) => [0x81, 5, states[state], ...little(512, 2), services];

export function frame(number, body) {
  const bytes = Buffer.from([number, ...body]);
  return Buffer.from(`~XC${Buffer.concat([bytes, Buffer.from(little(crc32(bytes), 4))]).toString("base64")}\n`);
}

/** The number, the kind and the body of the frame that the session sent. */
export function decode(output) {
  assert.deepEqual(Buffer.from(output.subarray(0, 3)), Buffer.from("~XC"));
  const bytes = Buffer.from(Buffer.from(output.subarray(3)).toString(), "base64");
  return { number: bytes[0], kind: bytes[1], body: bytes.subarray(2, -4) };
}

/** A session and the board at the other end of its cable. */
export class Board {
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
    const output = this.session.takeOutput();
    assert.ok(output, "the session sent nothing");
    assert.equal(this.session.takeOutput(), undefined);
    const request = decode(output);
    this.number = request.number;
    assert.equal(request.kind, kind);
    if (body) {
      assert.deepEqual([...request.body], body);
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

export const completed = (request, fields) => ({ type: "completed", result: { request, ...fields } });

export function assertError(error, code, message) {
  assert.ok(error instanceof Error);
  assert.equal(error.code, code);
  if (message !== undefined) {
    assert.equal(error.message, message);
  }
  return true;
}
export const throwing = (code) => (error) => assertError(error, code);
