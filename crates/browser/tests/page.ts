// The loop of a page. The TypeScript compiler checks the types with it, and
// `session.test.mjs` runs `connect`.

import start, {
  type ConsoleEvent,
  ConsoleSession,
  type Identity,
  serialSettings,
} from "../../../target/browser-module/xila_tools_browser.js";

interface Port {
  open(options: { baudRate: number }): Promise<void>;
  setSignals(signals: { dataTerminalReady: boolean; requestToSend: boolean }): Promise<void>;
  write(bytes: Uint8Array<ArrayBuffer>): void;
  /** Returns a function that stops the calls. */
  onReceive(receive: (bytes: Uint8Array) => void): () => void;
}

export interface Connection {
  /** Starts a request, for example `request((session) => session.list("/"))`. */
  request(start: (session: ConsoleSession) => void): void;
  /** Releases the session. Use `end` or `interrupt` first. */
  close(): void;
}

/** `setTimeout` starts at once when the delay is longer. */
const MAXIMUM_DELAY = 2 ** 31 - 1;

/** The only loop of the page: it connects a port, a timer and the events. */
export async function connect(
  port: Port,
  handle: (event: ConsoleEvent) => void,
): Promise<Connection> {
  await start();
  await port.open(serialSettings());
  await port.setSignals(serialSettings());
  const session = new ConsoleSession({ frames: "short", answerTimeout: 10_000 });
  let timer: ReturnType<typeof setTimeout> | undefined;
  let isClosed = false;
  const update = () => {
    for (let bytes = session.takeOutput(); bytes; bytes = session.takeOutput()) {
      port.write(bytes);
    }
    clearTimeout(timer);
    const deadline = session.nextDeadline();
    if (deadline !== undefined) {
      const delay = Math.min(deadline - performance.now(), MAXIMUM_DELAY);
      timer = setTimeout(() => {
        session.advance(performance.now());
        update();
      }, delay);
    }
    // `handle` can start the next request or close the connection.
    while (!isClosed) {
      const event = session.nextEvent();
      if (!event) {
        break;
      }
      handle(event);
    }
  };
  const stopReceiving = port.onReceive((bytes) => {
    session.receive(bytes, performance.now());
    update();
  });
  const request = (start: (session: ConsoleSession) => void) => {
    // The timer can be late, for example after the computer slept.
    session.advance(performance.now());
    try {
      start(session);
    } finally {
      update();
    }
  };
  const close = () => {
    if (isClosed) {
      return;
    }
    isClosed = true;
    stopReceiving();
    clearTimeout(timer);
    session.free();
  };
  request((session) => session.open());
  return { request, close };
}

/** Each member of the union has its own fields. */
export function describe(event: ConsoleEvent): string {
  switch (event.type) {
    case "completed":
      switch (event.result.request) {
        case "describe":
          return name(event.result.identity);
        case "list":
          return event.result.entries.map((entry) => `${entry.name} ${entry.kind}`).join();
        case "read":
          return new TextDecoder().decode(event.result.content);
        case "run":
          return `${event.result.exitStatus} ${event.result.isOutputComplete}`;
        case "statistics":
          return `${event.result.statistics.size}`;
        case "write":
        case "remove":
          return event.result.request;
        default:
          return event.result.status.state;
      }
    case "failed":
      return `${event.error.code}: ${event.error.message}`;
    case "progress":
      return `${event.bytes}`;
    case "status":
      return event.status.state;
    case "output":
      return new TextDecoder().decode(event.output);
    case "text":
      return new TextDecoder().decode(event.text);
    case "closed":
      return event.error?.code ?? "closed";
  }
}

const name = (identity: Identity): string => identity.board ?? "unknown";
