// Checks the TypeScript types with the code of a page. Nothing runs this file.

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
  onReceive(receive: (bytes: Uint8Array) => void): void;
}

/** The only loop of the page: it connects a port, a timer and the events. */
export async function connect(port: Port, handle: (event: ConsoleEvent) => void) {
  await start();
  await port.open(serialSettings());
  await port.setSignals(serialSettings());
  const session = new ConsoleSession({ frames: "short", answerTimeout: 10_000 });
  let timer: ReturnType<typeof setTimeout> | undefined;
  const update = () => {
    for (let bytes = session.takeOutput(); bytes; bytes = session.takeOutput()) {
      port.write(bytes);
    }
    for (let event = session.nextEvent(); event; event = session.nextEvent()) {
      handle(event);
    }
    clearTimeout(timer);
    const deadline = session.nextDeadline();
    if (deadline !== undefined) {
      timer = setTimeout(() => {
        session.advance(performance.now());
        update();
      }, deadline - performance.now());
    }
  };
  port.onReceive((bytes) => {
    session.receive(bytes, performance.now());
    update();
  });
  session.open();
  update();
  return session;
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
