// The loop of a page and its operations. The TypeScript compiler checks the types with it.
// `session.test.mjs` and `management.test.mjs` run it.

import start, {
  type ConsoleEvent,
  ConsoleSession,
  type Identity,
  type Operation,
  serialSettings,
  timeZone,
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
      const delay = Math.min(Math.max(deadline - performance.now(), 0), MAXIMUM_DELAY);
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

type Installation = Extract<Operation, { request: "install" }>;

/**
 * Starts an installation or an update, and returns the function for its events.
 * `isAccepted` shows the services of the package to the person.
 */
export function install(
  page: Connection,
  files: Pick<Installation, "archive" | "registryFiles" | "repository">,
  isAccepted: (services: string) => boolean,
): (event: ConsoleEvent) => void {
  const start = (allowServices: boolean) => {
    const operation: Installation = {
      request: "install",
      ...files,
      time: Date.now(),
      allowServices,
    };
    page.request((session) => session.manage(operation));
  };
  start(false);
  return (event) => {
    if (event.type !== "failed" || event.error.code !== "consent-needed") {
      return;
    }
    // The person cannot accept a service that the report does not show.
    if (event.error.report?.isComplete && isAccepted(event.error.report.text)) {
      start(true);
    }
  };
}

/** The other operations. Wait for the end of one before the next one. */
export const operations = {
  applications: { request: "applications" },
  remove: (name: string) => ({ request: "remove-application", name }),
  recover: { request: "recover" },
  settings: { request: "settings" },
  /**
   * For example the zone `Intl.DateTimeFormat().resolvedOptions().timeZone`. The browser can
   * have a name that the module does not have: there is no operation then.
   */
  setTimeZone: (name: string) => {
    const zone = timeZone(name);
    return zone && { request: "change-settings", timeZone: zone };
  },
  setNetwork: (name: string, password: string | null) => ({
    request: "set-wifi",
    name,
    password,
  }),
  /** Open the session again after the event `closed`. */
  restart: { request: "restart" },
} satisfies Record<string, Operation | ((...values: never[]) => Operation | undefined)>;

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
        case "applications":
          return event.result.applications
            .map(({ name, origin }) => `${name} ${origin?.version ?? "unknown"}`)
            .join();
        case "install":
          return event.result.installed.application.name;
        case "remove-application":
        case "recover":
          return event.result.report.text;
        case "settings":
          return event.result.settings.timeZone?.rule ?? "UTC0";
        case "change-settings":
          return event.result.isChanged ? "restart" : "no change";
        case "write":
        case "remove":
        case "set-wifi":
        case "restart":
          return event.result.request;
        default:
          return event.result.status.state;
      }
    case "failed":
      return `${event.error.code}: ${event.error.message}`;
    case "progress":
      return `${event.bytes}`;
    case "step":
      return event.step === "send" ? `${event.sent} of ${event.total}` : event.step;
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
