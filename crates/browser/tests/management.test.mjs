// Tests of `manage` in the built module with a simulated board. The rules and the
// sequences have their tests in crates/management: these tests check the values, the
// events and the names.

import assert from "node:assert/strict";
import { createHash, randomBytes } from "node:crypto";
import { test } from "node:test";

import {
  Board,
  DONE,
  assertError,
  completed,
  decode,
  failure,
  field,
  frame,
  little,
  memory,
  throwing,
  timeZone,
  welcome,
} from "./board.mjs";
// Node.js removes the types. The page uses the module that `board.mjs` started.
const { connect, describe, install, operations } = await import("./page.ts");

const RECORDS = "/configuration/system/packages/installed";
const DIRECTORY = "/data/system/installation";
const SETTINGS = "/configuration/system";
const NAME = "org.example.clock";
const CONTROL_C = 0x03;
const NO_REPORT = { text: "", isComplete: true };

const digest = (bytes) => createHash("sha256").update(bytes).digest();
const archive = randomBytes(700);
const archiveDigest = digest(archive).toString("hex");
const packageKey = { generation: 1, public_key: `ed25519:WG${"Zm".repeat(20)}Y=` };
const entry = (name = NAME) =>
  Buffer.from(
    JSON.stringify({
      format_version: 5,
      name,
      version: "1.2.0",
      target: "wasm32-wasip1",
      xila_version: "0.1",
      capabilities: [],
      metadata: null,
      package_key: packageKey,
      archive: { url: "https://xila.example/clock.xpk", sha256: archiveDigest, size: 700 },
    }),
  );
const entryPath = "packages/org/example/clock/1.2.0.json";
const registryFiles = [
  ["root.json", Buffer.from("Root")],
  ["root.json.sig", Buffer.from("Signature")],
  ["index.json", Buffer.from("Index")],
  [entryPath, entry()],
  ["packages/org/example/other/1.0.0.json", Buffer.from("Not necessary")],
];
const total = 700 + 4 + 9 + 5 + entry().length;
const time = Date.UTC(2026, 11, 29, 8, 5, 3, 999);
const installation = { request: "install", archive, registryFiles, time };
const application = {
  name: NAME,
  origin: { version: "1.2.0", repository: "xila", archiveDigest },
};

function record(fields) {
  return Buffer.from(
    JSON.stringify({
      format_version: 3,
      repository: "xila",
      name: NAME,
      version: "1.2.0",
      archive_sha256: archiveDigest,
      package_key: packageKey,
      ...fields,
    }),
  );
}

/** The files and the programs of a board. */
class Device {
  directories = new Set(["/data/system", RECORDS]);
  files = new Map();
  /** Programs, and changed files with their mode. */
  log = [];
  /** `package` ends with this status and this output. */
  status = 0;
  output = "";
  hasServices = false;

  /** The answer to a request, or `undefined` when the connection is lost. */
  answer(kind, body) {
    let offset = 0;
    const text = () => {
      const start = offset + 2;
      offset = start + body.readUInt16LE(offset);
      return body.subarray(start, offset);
    };
    if (kind === 0x01) {
      return [welcome("privileged")];
    }
    if (kind === 0x06) {
      this.received.push(Buffer.from(text()));
      return [DONE];
    }
    if (kind === 0x07) {
      const content = Buffer.concat(this.received);
      assert.deepEqual(body.subarray(1), digest(content));
      this.files.delete(`${this.target}.transfer`);
      this.files.set(this.target, content);
      return [DONE];
    }
    const path = text().toString();
    switch (kind) {
      case 0x02:
        return [this.statistics(path)];
      case 0x03:
        return this.directories.has(path) ? [...this.entries(path), DONE] : [this.missing()];
      case 0x04: {
        const content = this.files.get(path);
        return [[0x86, ...field(content)], [0x87, 1, ...digest(content)]];
      }
      case 0x05:
        this.target = path;
        this.received = [];
        this.files.set(`${path}.transfer`, Buffer.of());
        this.log.push(`write ${path} ${body.readUInt16LE(offset + 8).toString(8)}`);
        return [DONE];
      case 0x08:
        if (this.directories.has(path)) {
          assert.deepEqual(this.entries(path), []);
        }
        return [this.directories.delete(path) || this.files.delete(path) ? DONE : this.missing()];
      case 0x09:
        return this.run(path, text().toString().split("\0"));
      default:
        assert.fail(`the request ${kind}`);
    }
  }

  missing() {
    return failure(1, "Not found.");
  }

  statistics(path) {
    if (this.directories.has(path)) {
      return [0x84, 1, ...little(0, 8)];
    }
    const content = this.files.get(path);
    return content ? [0x84, 0, ...little(content.length, 8)] : this.missing();
  }

  entries(path) {
    return [...this.directories, ...this.files.keys()]
      .filter((child) => child.slice(0, child.lastIndexOf("/")) === path)
      .map((child) => [
        0x85,
        ...this.statistics(child).slice(1),
        ...field(child.slice(path.length + 1)),
      ]);
  }

  run(program, commandArguments) {
    const [command, value] = commandArguments;
    this.log.push([program, ...commandArguments].join(" "));
    if (program === "package") {
      return this.package(command, commandArguments);
    }
    assert.deepEqual([program, command], ["command_line_shell", "-c"]);
    const [name, path] = value.split(" ");
    if (name === "reboot") {
      return undefined;
    }
    if (name === "mkdir") {
      assert.ok(!this.directories.has(path));
      this.directories.add(path);
    } else if (name === "rm") {
      assert.ok(this.files.delete(path));
    } else {
      assert.equal(name, "date");
    }
    return this.exit(0, "");
  }

  package(command, commandArguments) {
    if (this.isLost) {
      return undefined;
    }
    if (this.status !== 0) {
      return this.exit(this.status, this.output);
    }
    if (command === "remove") {
      this.files.delete(`${RECORDS}/${commandArguments[1]}.json`);
    } else if (command !== "recover") {
      assert.deepEqual(this.files.get(`${DIRECTORY}/archive.xpk`), archive);
      assert.deepEqual(this.files.get(`${DIRECTORY}/${entryPath}`), entry());
      if (this.hasServices && !commandArguments.includes("--allow-services")) {
        return this.exit(7, "clock-service");
      }
      this.files.set(`${RECORDS}/${NAME}.json`, record());
    }
    return this.exit(0, this.output);
  }

  exit(status, output) {
    const size = Buffer.byteLength(output);
    const bytes = size ? [[0x86, ...field(output)]] : [];
    return [DONE, ...bytes, [0x88, ...little(status, 4), ...little(size, 4)]];
  }
}

/** Answer the requests until the session sends nothing, or until the connection is lost. */
function serve(board, device, isLost = () => false) {
  for (let output; (output = board.session.takeOutput()); ) {
    if (output[0] === CONTROL_C) {
      continue;
    }
    const { number, kind, body } = decode(output);
    board.number = number;
    const answers = isLost(kind) ? undefined : device.answer(kind, body);
    if (!answers) {
      return;
    }
    board.answer(...answers);
  }
}

/** The events of one complete operation. */
function manage(device, operation, board = Board.open("privileged")) {
  board.session.manage(operation);
  serve(board, device);
  return board.events();
}

function assertFailed(events, code, report) {
  const { type, error } = events.at(-1);
  assert.equal(type, "failed");
  assertError(error, code);
  assert.deepEqual(error.report, report);
}

function assertClosed(event, code) {
  assert.equal(event.type, "closed");
  assert.equal(event.error?.code, code);
}

test("a complete installation shows its steps", () => {
  const device = new Device();
  device.output = "Installed.";
  const events = manage(device, { ...installation, repository: "xila" });
  const report = { text: "Installed.", isComplete: true };
  assert.deepEqual(events.pop(), completed("install", { installed: { application, report } }));
  assert.ok(events.every(({ type }) => type === "step"));

  const sent = events.filter(({ step }) => step === "send");
  assert.ok(sent.length > registryFiles.length);
  assert.ok(sent.every((step, index) => index === 0 || step.sent > sent[index - 1].sent));
  assert.deepEqual(sent.at(0), { type: "step", step: "send", sent: 0, total });
  assert.deepEqual(sent.at(-1), { type: "step", step: "send", sent: total, total });
  const steps = events.map(({ step }) => step);
  assert.deepEqual(
    steps.filter((step, index) => step !== steps[index - 1]),
    ["prepare", "send", "install", "finish"],
  );

  assert.equal(device.log[0], "command_line_shell -c date --set 2026-12-29T08:05:03Z");
  assert.equal(
    device.log.at(-1),
    `package install ${DIRECTORY}/archive.xpk --registry-files ${DIRECTORY} --repository xila`,
  );
  assert.deepEqual([...device.files.keys()], [`${RECORDS}/${NAME}.json`]);

  // The next installation in the same session starts with the first step again, also after
  // one that ended there.
  device.files.set(`${RECORDS}/${NAME}.json`, Buffer.from("Damaged"));
  const board = Board.open("privileged");
  for (const _ of [1, 2]) {
    const refused = manage(device, installation, board);
    assertFailed(refused, "unknown-origin");
    assert.deepEqual(refused.slice(0, -1), [{ type: "step", step: "prepare" }]);
  }
});

test("an update and the list of the applications", () => {
  const device = new Device();
  const old = "0".repeat(64);
  device.files.set(`${RECORDS}/org.example.zebra.json`, Buffer.from("Damaged"));
  device.files.set(
    `${RECORDS}/${NAME}.json`,
    record({ version: "1.1.0", archive_sha256: old, repository: null }),
  );
  const local = { name: NAME, origin: { version: "1.1.0", archiveDigest: old } };
  assert.deepEqual(manage(device, operations.applications), [
    completed("applications", { applications: [local, { name: "org.example.zebra" }] }),
  ]);

  device.files.set(`${RECORDS}/${NAME}.json`, record({ archive_sha256: old }));
  assert.deepEqual(
    manage(device, installation).at(-1),
    completed("install", { installed: { application, report: NO_REPORT } }),
  );
  assert.match(device.log.at(-1), /^package upgrade /);
});

test("an installation continues after a lost connection", () => {
  const device = new Device();
  let board = Board.open("privileged");
  board.session.manage(installation);
  let count = 0;
  serve(board, device, (kind) => kind === 0x06 && ++count === 5);
  assert.ok([...device.files.keys()].some((path) => path.endsWith(".transfer")));
  for (let time; (time = board.session.nextDeadline()) !== undefined; ) {
    board.session.advance(time);
    board.session.takeOutput();
  }
  let events = board.events();
  assertClosed(events.pop(), "no-answer");
  assertFailed(events, "no-answer");
  assert.equal(events.at(-2).step, "finish");

  // The same object opens a session again, and the board installs the archive. The
  // removed cable hides the result.
  board.session.open();
  serve(board, device);
  assert.equal(board.events().length, 1);
  board.session.manage(installation);
  serve(board, device, (kind) => kind === 0x09 && device.files.has(`${DIRECTORY}/archive.xpk`));
  device.files.set(`${RECORDS}/${NAME}.json`, record());
  board.session.interrupt();
  events = board.events();
  assertClosed(events.pop());
  assertFailed(events, "no-result");

  board = Board.open("privileged");
  device.log = [];
  assert.deepEqual(
    manage(device, installation, board).at(-1),
    completed("install", { installed: { application, report: NO_REPORT } }),
  );
  assert.deepEqual(device.log, ["package recover"]);
  assert.deepEqual([...device.directories], ["/data/system", RECORDS]);
});

test("the settings", () => {
  const device = new Device();
  assert.deepEqual(manage(device, operations.settings), [completed("settings", { settings: {} })]);
  assert.deepEqual(device.log, []);

  const settings = {
    timeZone: timeZone("Europe/Paris"),
    timeServers: ["time.example", "192.0.2.1"],
    hostName: "kitchen",
  };
  assert.deepEqual(settings.timeZone, {
    name: "Europe/Paris",
    rule: "CET-1CEST,M3.5.0,M10.5.0/3",
  });
  assert.equal(timeZone("Europe/Nowhere"), undefined);
  assert.equal(operations.setTimeZone("Europe/Nowhere"), undefined);
  device.files.set(`${SETTINGS}/sntp.json`, Buffer.from('{"resync_interval_seconds":60}'));
  for (const isChanged of [true, false]) {
    assert.deepEqual(manage(device, { request: "change-settings", ...settings }), [
      completed("change-settings", { isChanged }),
    ]);
    assert.deepEqual(manage(device, operations.settings), [completed("settings", { settings })]);
  }
  assert.deepEqual(
    device.log,
    ["time_zone", "sntp", "multicast_dns"].map((name) => `write ${SETTINGS}/${name}.json 644`),
  );
  const servers = JSON.parse(device.files.get(`${SETTINGS}/sntp.json`));
  assert.equal(servers.resync_interval_seconds, 60);

  // The name of a time zone is not necessary.
  const zone = { rule: "UTC0" };
  manage(device, { request: "change-settings", timeZone: zone });
  assert.deepEqual(manage(device, operations.settings), [
    completed("settings", { settings: { ...settings, timeZone: zone } }),
  ]);
});

test("the module keeps no copy of the password of a network", () => {
  const device = new Device();
  const secret = `${randomBytes(36).toString("base64")}"\\`;
  // Each fragment of 6 bytes, and of 9 bytes in the Base64 text of a frame.
  const fragments = Array.from({ length: secret.length - 8 }, (_, start) => [
    secret.slice(start, start + 6),
    btoa(secret.slice(start, start + 9)),
  ]).flat();
  const copies = () => {
    const content = Buffer.from(memory.buffer);
    return fragments.filter((fragment) => content.includes(fragment)).length;
  };
  const network = { version: 1, ssid: "Café", authentication: "wpa2_personal", credential: secret };
  assert.deepEqual(manage(device, operations.setNetwork("Café", secret)), [completed("set-wifi")]);
  assert.deepEqual(device.log, [`write ${SETTINGS}/wifi.json 600`]);
  assert.deepEqual(JSON.parse(device.files.get(`${SETTINGS}/wifi.json`)), network);
  assert.equal(copies(), 0);

  manage(device, operations.setNetwork("Café", null));
  const open = { version: 1, ssid: "Café", authentication: "open", credential: "" };
  assert.deepEqual(JSON.parse(device.files.get(`${SETTINGS}/wifi.json`)), open);

  // A page that forgets the password does not make an open network.
  const board = Board.open("privileged");
  for (const password of [undefined, 12345678, "", `${secret}é`]) {
    assert.throws(
      () => board.session.manage(operations.setNetwork("Café", password)),
      (error) => {
        assert.equal(copies(), 0);
        assert.ok(!error.message.includes(secret));
        return assertError(error, "invalid-wifi-password");
      },
    );
  }

  // Each end of the operation before its last answer.
  for (const kind of [0x02, 0x05, 0x06, 0x07]) {
    for (const end of ["refuse", "interrupt", "free"]) {
      const board = Board.open("privileged");
      board.session.manage(operations.setNetwork("Café", secret));
      // The control: the password waits in the module.
      assert.notEqual(copies(), 0);
      serve(board, new Device(), (next) => next === kind);
      if (end === "refuse") {
        board.answer(failure(2, "Refused."));
        assertFailed(board.events(), "permission-denied");
      } else {
        board.session[end]();
      }
      assert.equal(copies(), 0);
    }
  }
});

test("a restart ends the session", () => {
  const device = new Device();
  const board = Board.open("privileged");
  assert.deepEqual(manage(device, operations.restart, board), []);
  assert.deepEqual(device.log, ["command_line_shell -c reboot"]);
  // The port disappears.
  board.session.interrupt();
  assert.deepEqual(board.events(), [completed("restart"), { type: "closed" }]);
  board.session.takeOutput();
  board.session.open();
  serve(board, device);
  assert.equal(board.events()[0].type, "completed");

  // A board that confirms the start of `reboot` can start again before the session finds
  // the lost connection.
  device.run = () => device.exit(0, "");
  assert.deepEqual(manage(device, operations.restart, board), [
    completed("restart"),
    { type: "closed" },
  ]);
});

test("an operation waits for the status after a pause", () => {
  const all = [
    operations.applications,
    installation,
    operations.remove(NAME),
    operations.recover,
    operations.settings,
    { request: "change-settings", hostName: "kitchen" },
    operations.setNetwork("Network", null),
    operations.restart,
  ];
  const status = { state: "sign-in-required", fileTransfer: true, debugging: false };
  for (const operation of all) {
    const board = Board.open("privileged");
    board.session.advance(board.now + 3000);
    board.session.manage(operation);
    board.expect(0x01);
    board.answer(welcome("sign-in-required"));
    assert.equal(board.session.takeOutput(), undefined);
    const events = board.events().filter(({ type }) => type !== "step");
    assert.deepEqual(events[0], { type: "status", status });
    assert.equal(events.length, 2);
    assertFailed(events, "not-permitted");
  }

  // A removed cable never has the code of a refusal.
  for (const operation of all.slice(0, -1)) {
    const board = Board.open("privileged");
    board.session.manage(operation);
    const { kind } = decode(board.session.takeOutput());
    board.session.interrupt();
    const events = board.events();
    assertClosed(events.pop());
    assertFailed(events, kind === 0x09 ? "no-result" : "no-answer");
  }
});

test("remove and recover give the text of the board", () => {
  const device = new Device();
  device.files.set(`${RECORDS}/${NAME}.json`, record());
  device.output = "Text of the board.";
  const report = { text: device.output, isComplete: true };
  for (const [operation, line] of [
    [operations.remove(NAME), `package remove ${NAME}`],
    [operations.recover, "package recover"],
  ]) {
    assert.deepEqual(manage(device, operation), [completed(operation.request, { report })]);
    assert.equal(device.log.at(-1), line);
  }
  assert.equal(device.files.size, 0);

  // The log of the board comes at the same time, and a part of the output is lost.
  const board = Board.open("privileged");
  board.session.manage(operations.recover);
  board.expect(0x09);
  board.answer(DONE);
  board.session.receive(Buffer.from("Log\r\n"), board.now);
  board.answer([0x86, ...field("Text")], [0x88, ...little(0, 4), ...little(9, 4)]);
  serve(board, device);
  assert.deepEqual(board.events(), [
    { type: "text", text: new Uint8Array(Buffer.from("Log\n")) },
    completed("recover", { report: { text: "Text", isComplete: false } }),
  ]);
});

test("each failure of a program has its code and its text", () => {
  const device = new Device();
  device.output = "Text of the board.";
  const report = { text: device.output, isComplete: true };
  for (const [status, code] of [
    [1, "failed"],
    [2, "storage-full"],
    [3, "package-busy"],
    [4, "expired"],
    [5, "not-trusted"],
    [6, "incompatible"],
    [7, "consent-needed"],
  ]) {
    device.status = status;
    assertFailed(manage(device, installation), code, report);
  }

  // The answers that a complete board does not give.
  const answers = (match, answer) => {
    const other = new Device();
    const { run } = other;
    other.run = (...values) => (match.test(values.flat().join(" ")) ? answer : run.apply(other, values));
    return other;
  };
  const refused = device.exit(1, device.output);
  assertFailed(manage(answers(/mkdir/, refused), installation), "not-prepared", report);
  assertFailed(manage(answers(/reboot/, refused), operations.restart), "not-restarted", report);
  assertFailed(manage(answers(/^package/, device.exit(0, "")), installation), "other-archive");
  assertFailed(manage(answers(/^package/, [failure(1, "")]), operations.recover), "unsupported");

  const full = new Device();
  const { answer } = full;
  full.answer = (kind, body) =>
    kind === 0x06 ? [failure(5, device.output)] : answer.call(full, kind, body);
  assertFailed(manage(full, installation), "not-stored", report);

  // The application is in place, and then one of its services does not start.
  const incomplete = new Device();
  incomplete.package = () => {
    incomplete.files.set(`${RECORDS}/${NAME}.json`, record());
    return refused;
  };
  assertFailed(manage(incomplete, installation), "incomplete", report);

  const unexpected = new Device();
  unexpected.directories.add(DIRECTORY);
  unexpected.files.set(`${DIRECTORY}/a b`, Buffer.of());
  assertFailed(manage(unexpected, installation), "unexpected-file");
});

test("an application that the board cannot update", () => {
  const device = new Device();
  const old = { archive_sha256: "0".repeat(64) };
  for (const [content, code] of [
    [Buffer.from("Damaged"), "unknown-origin"],
    [record({ ...old, repository: null }), "local-origin"],
    [record({ ...old, repository: "other" }), "other-repository"],
  ]) {
    device.files.set(`${RECORDS}/${NAME}.json`, content);
    assertFailed(manage(device, { ...installation, repository: "xila" }), code);
  }
  assert.deepEqual(device.log, []);
});

test("an operation that cannot start throws an error", () => {
  const board = Board.open("privileged");
  const { session } = board;
  const other = ["packages/org/example/other/1.2.0.json", entry("org.example.other")];
  for (const [operation, code] of [
    [undefined, "invalid-argument"],
    [{ request: "other" }, "invalid-argument"],
    [{ request: "remove-application" }, "invalid-argument"],
    [operations.remove("--help"), "invalid-argument"],
    [{ ...installation, repository: "A b" }, "invalid-argument"],
    [{ request: "install" }, "invalid-argument"],
    [{ ...installation, archive: "Archive" }, "invalid-argument"],
    [{ ...installation, registryFiles: null }, "invalid-argument"],
    [{ ...installation, registryFiles: [null] }, "invalid-argument"],
    [{ ...installation, registryFiles: [["root.json", "Root"]] }, "invalid-argument"],
    [{ ...installation, registryFiles: [[1, Buffer.of()]] }, "invalid-argument"],
    [{ ...installation, time: undefined }, "invalid-argument"],
    [{ ...installation, time: "1" }, "invalid-argument"],
    // The last time before 2026, seconds, and the first time after 9999.
    ...[Number.NaN, Infinity, 1_767_225_599_999, 1_798_531_503, 253_402_300_800_000].map(
      (value) => [{ ...installation, time: value }, "invalid-time"],
    ),
    [{ ...installation, registryFiles: [] }, "no-entry"],
    [{ request: "change-settings" }, "invalid-argument"],
    [{ request: "change-settings", timeZone: timeZone("Europe/Nowhere") }, "invalid-argument"],
    [{ ...installation, registryFiles: [...registryFiles, other] }, "several-entries"],
    [{ request: "change-settings", timeZone: null }, "invalid-time-zone"],
    [{ request: "change-settings", timeZone: { rule: "Paris" } }, "invalid-time-zone"],
    [{ request: "change-settings", timeServers: null }, "invalid-time-servers"],
    [{ request: "change-settings", timeServers: ["a b"] }, "invalid-time-servers"],
    [{ request: "change-settings", hostName: "-" }, "invalid-host-name"],
    [operations.setNetwork("", null), "invalid-wifi-name"],
  ]) {
    assert.throws(() => session.manage(operation), throwing(code));
  }
  assert.equal(session.takeOutput(), undefined);
  assert.deepEqual(board.events(), []);

  // The present operation continues.
  const device = new Device();
  session.manage(operations.applications);
  assert.throws(() => session.manage(operations.recover), throwing("busy"));
  assert.throws(() => session.manage({ request: "change-settings" }), throwing("busy"));
  assert.throws(() => session.list("/"), throwing("busy"));
  serve(board, device);
  assert.deepEqual(board.events(), [completed("applications", { applications: [] })]);

  // The state is the first reason, also for an operation that is not valid.
  session.interrupt();
  for (const { session: closed } of [board, Board.open("disabled")]) {
    for (const operation of [operations.recover, { request: "change-settings" }]) {
      assert.throws(() => closed.manage(operation), throwing("not-permitted"));
    }
  }
});

test("a page installs an application with a consent and restarts the board", async (context) => {
  let now = time;
  context.mock.method(Date, "now", () => now);
  const device = new Device();
  device.hasServices = true;
  const sent = [];
  let receive;
  const page = await connect(
    {
      open: async () => {},
      setSignals: async () => {},
      write: (bytes) => sent.push(bytes),
      onReceive: (callback) => {
        receive = callback;
        return () => {};
      },
    },
    (event) => {
      texts.push(describe(event));
      react?.(event);
    },
  );
  const texts = [];
  let react;
  const run = () => {
    while (sent.length) {
      const { number, kind, body } = decode(sent.shift());
      const answers = device.answer(kind, body);
      if (answers) {
        receive(Buffer.concat(answers.map((answer) => frame(number, answer))));
      }
    }
    return texts.splice(0).at(-1);
  };
  run();

  const services = [];
  for (const isAccepted of [false, true]) {
    react = install(page, { archive, registryFiles }, (text) => {
      services.push(text);
      now += 60_000;
      return isAccepted;
    });
    const last = run();
    assert.ok(isAccepted ? last === NAME : last.startsWith("consent-needed: "));
  }
  assert.deepEqual(services, ["clock-service", "clock-service"]);
  assert.match(device.log.at(-1), / --allow-services$/);
  // The person can answer after a long time.
  const clocks = device.log.filter((line) => line.includes("date --set"));
  assert.deepEqual(
    clocks.map((line) => line.slice(-9)),
    ["08:05:03Z", "08:06:03Z", "08:07:03Z"],
  );
  react = undefined;

  for (const [operation, text] of [
    [operations.applications, `${NAME} 1.2.0`],
    [operations.settings, "UTC0"],
    [operations.setTimeZone("Europe/Paris"), "restart"],
    [operations.setTimeZone("Europe/Paris"), "no change"],
    [operations.setNetwork("Network", null), "set-wifi"],
    [operations.remove(NAME), ""],
    [operations.recover, ""],
  ]) {
    page.request((session) => session.manage(operation));
    assert.equal(run(), text);
  }
  page.request((session) => session.manage(operations.restart));
  assert.equal(run(), undefined);
  page.request((session) => session.interrupt());
  assert.deepEqual(texts, ["restart", "closed"]);
  page.close();
});
