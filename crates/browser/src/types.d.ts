/** For `SerialPort.open` and `SerialPort.setSignals`. The same for each board. */
export interface SerialSettings {
  readonly baudRate: number;
  readonly dataTerminalReady: boolean;
  readonly requestToSend: boolean;
}

export type SessionState =
  /** No account exists: `createFirstAccount`. */
  | "account-required"
  /** `authenticate`. */
  | "sign-in-required"
  /** Signed in, but the board does not allow management: `enable`. */
  | "disabled"
  /** Can read, and cannot write, remove or run. */
  | "unprivileged"
  /** Can do everything. */
  | "privileged";

export interface Status {
  readonly state: SessionState;
  readonly fileTransfer: boolean;
  readonly debugging: boolean;
}

/** The board and its firmware. A value is missing when the board does not give it. */
export interface Identity {
  readonly board?: string;
  readonly version?: string;
  readonly commit?: string;
  /** `YYYY-MM-DD` in UTC. */
  readonly buildDate?: string;
  /** Rust target. */
  readonly target?: string;
  /** `sha256:` and 64 digits. */
  readonly flashLayout?: string;
  readonly locale?: string;
  /**
   * Number that identifies the storage formats of the firmware. It says nothing about
   * the content of the storage. Without it, do not call the storage compatible.
   */
  readonly storageFormat?: number;
  /** Bytes. Only after the sign-in. */
  readonly storageSize?: number;
  /** Bytes. Only after the sign-in. */
  readonly storageFree?: number;
  /**
   * User of the session. Only after the sign-in. A member of the group `sudo` who
   * signed in with `authenticate` has a session of `root`.
   */
  readonly userName?: string;
}

export type EntryKind =
  | "file"
  | "directory"
  | "character-device"
  | "block-device"
  | "pipe"
  | "socket"
  | "symbolic-link";

export interface Statistics {
  readonly kind: EntryKind;
  readonly size: number;
}

export interface Entry extends Statistics {
  /**
   * The board gives this text without a check. It can be empty or `..`, and it can have
   * `/` or control characters. Check it before you make a path or a file name from it.
   */
  readonly name: string;
}

export type Result =
  | {
      readonly request: "open" | "authenticate" | "create-first-account" | "enable";
      readonly status: Status;
    }
  | { readonly request: "describe"; readonly identity: Identity }
  | { readonly request: "statistics"; readonly statistics: Statistics }
  | { readonly request: "list"; readonly entries: readonly Entry[] }
  /** The digest of the content is correct. */
  | { readonly request: "read"; readonly content: Uint8Array<ArrayBuffer> }
  | { readonly request: "write" | "remove" }
  /** `isOutputComplete` is false when a part of the output is damaged or lost. */
  | {
      readonly request: "run";
      readonly exitStatus: number;
      readonly isOutputComplete: boolean;
    };

export type ErrorCode =
  | "authentication-failed"
  | "board-older"
  | "busy"
  | "credentials-too-long"
  | "failed"
  | "invalid-argument"
  | "module-older"
  | "no-answer"
  | "not-available"
  | "not-found"
  | "not-permitted"
  | "permission-denied"
  | "protocol"
  | "too-large"
  | "too-long"
  | "transfer-damaged"
  | "unsupported";

/**
 * `message` is for a log or for a detail. It can be text of the board, in the language of
 * its firmware, for each `code`. Show it with `textContent`.
 */
export interface ConsoleError extends Error {
  readonly code: ErrorCode;
}

/** Each text comes from the board: show it with `textContent`, never as markup. */
export type ConsoleEvent =
  /** The request ended well. One `completed`, `failed` or `closed` ends each request. */
  | { readonly type: "completed"; readonly result: Result }
  /** The request failed, and the session stays open. */
  | { readonly type: "failed"; readonly error: ConsoleError }
  /** Complete bytes of the present file. It can start at 0 again. */
  | { readonly type: "progress"; readonly bytes: number }
  /** The status changed without a request, for example after a restart of the board. */
  | { readonly type: "status"; readonly status: Status }
  /** The next bytes of the output and the error output of a program. */
  | { readonly type: "output"; readonly output: Uint8Array<ArrayBuffer> }
  /** Other console text, for example the log of the board. */
  | { readonly type: "text"; readonly text: Uint8Array<ArrayBuffer> }
  /** The session is over. Without `error`, `end` or `interrupt` closed it. */
  | { readonly type: "closed"; readonly error?: ConsoleError };

export interface Options {
  /** Longest frame. `short` is the default and correct for each board. */
  readonly frames?: "short" | "long" | undefined;
  /** Milliseconds without an answer before `no-answer`. 10,000 by default. */
  readonly answerTimeout?: number | undefined;
  /** Largest file or list that the session accepts, in bytes. 16 MiB by default. */
  readonly maximumSize?: number | undefined;
}
