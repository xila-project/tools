use console::{
    Answer, EntryKind, Error, Event, FailureCode, FileStatistics, Identity, SessionState, Status,
};
use js_sys::{Array, Object, Reflect, Uint8Array};
use wasm_bindgen::JsValue;

/// The request that an answer belongs to.
#[derive(Clone, Copy)]
pub enum Request {
    Open,
    Describe,
    Authenticate,
    CreateFirstAccount,
    Enable,
    Statistics,
    List,
    Read,
    Write,
    Remove,
    Run,
}

impl Request {
    fn name(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Describe => "describe",
            Self::Authenticate => "authenticate",
            Self::CreateFirstAccount => "create-first-account",
            Self::Enable => "enable",
            Self::Statistics => "statistics",
            Self::List => "list",
            Self::Read => "read",
            Self::Write => "write",
            Self::Remove => "remove",
            Self::Run => "run",
        }
    }
}

/// An object with each field that has a value.
pub fn object(fields: &[(&str, JsValue)]) -> JsValue {
    let object = Object::new();
    set_fields(&object, fields);
    object.into()
}

fn set_fields(object: &Object, fields: &[(&str, JsValue)]) {
    for (name, value) in fields {
        if !value.is_undefined() {
            // A new object accepts each field.
            let _ = Reflect::set(object, &(*name).into(), value);
        }
    }
}

pub fn completed(result: JsValue) -> JsValue {
    object(&[("type", "completed".into()), ("result", result)])
}

pub fn failed(error: JsValue) -> JsValue {
    object(&[("type", "failed".into()), ("error", error)])
}

pub fn convert(event: Event, request: Request) -> JsValue {
    let (kind, name, value) = match event {
        Event::Completed(answer) => return completed(convert_answer(answer, request)),
        Event::Failed(reason) => return failed(error(&reason)),
        Event::Progress(bytes) => ("progress", "bytes", number(bytes)),
        Event::Status(status) => ("status", "status", convert_status(status)),
        Event::Output(output) => ("output", "output", bytes(&output)),
        Event::Text(text) => ("text", "text", bytes(&text)),
        Event::Closed(reason) => (
            "closed",
            "error",
            reason.map_or(JsValue::UNDEFINED, |reason| error(&reason)),
        ),
    };
    object(&[("type", kind.into()), (name, value)])
}

/// An `Error` with the member `code`.
pub fn error(error: &Error) -> JsValue {
    let code = match error {
        Error::Busy => "busy",
        Error::Closed | Error::NotPermitted => "not-permitted",
        Error::InvalidArgument | Error::InvalidPassword => "invalid-argument",
        Error::TooLong => "too-long",
        Error::CredentialsTooLong => "credentials-too-long",
        Error::Refused { code, .. } => match code {
            FailureCode::InvalidRequest => "invalid-argument",
            FailureCode::NotFound => "not-found",
            FailureCode::PermissionDenied => "permission-denied",
            FailureCode::DigestMismatch | FailureCode::SizeMismatch => "transfer-damaged",
            FailureCode::Failed => "failed",
            FailureCode::AuthenticationFailed => "authentication-failed",
            FailureCode::NoSpace => "storage-full",
        },
        Error::Damaged => "transfer-damaged",
        Error::NoAnswer => "no-answer",
        Error::TooLarge => "too-large",
        Error::Unsupported => "unsupported",
        Error::DeviceOlder => "board-older",
        Error::HostOlder => "module-older",
        Error::NotAvailable(_) => "not-available",
        Error::Protocol => "protocol",
    };
    let message = match error {
        Error::Refused { text, .. } => text.clone(),
        error => error.to_string(),
    };
    new_error(code, &message, JsValue::UNDEFINED)
}

pub fn new_error(code: &str, message: &str, report: JsValue) -> JsValue {
    let error = js_sys::Error::new(message);
    set_fields(&error, &[("code", code.into()), ("report", report)]);
    error.into()
}

fn convert_answer(answer: Answer, request: Request) -> JsValue {
    let request = ("request", request.name().into());
    let field = match answer {
        Answer::Status(status) => ("status", convert_status(status)),
        Answer::Identity(identity) => ("identity", convert_identity(*identity)),
        Answer::Statistics(FileStatistics { kind, size }) => (
            "statistics",
            object(&[("kind", kind_name(kind).into()), ("size", number(size))]),
        ),
        Answer::Entries(entries) => {
            let list: Array = entries
                .into_iter()
                .map(|entry| {
                    object(&[
                        ("name", entry.name.into()),
                        ("kind", kind_name(entry.statistics.kind).into()),
                        ("size", number(entry.statistics.size)),
                    ])
                })
                .collect();
            ("entries", list.into())
        }
        Answer::Content(content) | Answer::Screenshot(_, content) => ("content", bytes(&content)),
        Answer::Exited {
            status,
            is_output_complete,
        } => {
            return object(&[
                request,
                ("exitStatus", status.into()),
                ("isOutputComplete", is_output_complete.into()),
            ]);
        }
        Answer::Done => return object(&[request]),
    };
    object(&[request, field])
}

fn convert_status(status: Status) -> JsValue {
    let state = match status.state {
        SessionState::AccountRequired => "account-required",
        SessionState::SignInRequired => "sign-in-required",
        SessionState::Disabled => "disabled",
        SessionState::Unprivileged => "unprivileged",
        SessionState::Privileged => "privileged",
    };
    object(&[
        ("state", state.into()),
        ("fileTransfer", status.services.file_transfer.into()),
        ("debugging", status.services.debugging.into()),
    ])
}

fn convert_identity(identity: Identity) -> JsValue {
    object(&[
        ("board", identity.board.into()),
        ("version", identity.version.into()),
        ("commit", identity.commit.into()),
        ("buildDate", identity.build_date.into()),
        ("target", identity.target.into()),
        ("flashLayout", identity.flash_layout.into()),
        ("locale", identity.locale.into()),
        ("storageFormat", identity.storage_format.into()),
        ("storageSize", identity.storage_size.map(number).into()),
        ("storageFree", identity.storage_free.map(number).into()),
        ("userName", identity.user_name.into()),
    ])
}

fn kind_name(kind: EntryKind) -> &'static str {
    match kind {
        EntryKind::File => "file",
        EntryKind::Directory => "directory",
        EntryKind::CharacterDevice => "character-device",
        EntryKind::BlockDevice => "block-device",
        EntryKind::Pipe => "pipe",
        EntryKind::Socket => "socket",
        EntryKind::SymbolicLink => "symbolic-link",
    }
}

/// A `number` and not a `bigint`: it is exact for each size below 8 PiB.
pub fn number(value: u64) -> JsValue {
    (value as f64).into()
}

fn bytes(bytes: &[u8]) -> JsValue {
    Uint8Array::from(bytes).into()
}
