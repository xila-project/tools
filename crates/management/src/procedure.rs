use alloc::{borrow::ToOwned, boxed::Box, rc::Rc, string::String, vec::Vec};
use core::{
    cell::{Cell, RefCell},
    future::{Future, poll_fn},
    pin::Pin,
    task::{Context, Poll, Waker},
    time::Duration,
};

use console::{Answer, Entry, FailureCode, Session};

use crate::{Error, Report, Step};

/// Largest output of one program that a procedure keeps, in bytes. The end of the
/// output has the reason of an error.
const MAXIMUM_OUTPUT: usize = 4096;

type Start = Box<dyn FnOnce(&mut Session) -> Result<(), console::Error>>;
type Response = Result<Answer, console::Error>;
type Sequence<T> = Pin<Box<dyn Future<Output = Result<T, Error>>>>;

/// A sequence of requests on one session.
///
/// Call [`Self::start`], then [`Self::answer`] with the end of each request, until one
/// of them gives the result. Between the two calls, the caller operates the session as
/// for one request. After the result, the two methods do nothing and give [`None`].
///
/// A procedure that is dropped starts no more requests. The present one continues:
/// stop it with [`Session::interrupt`].
pub struct Procedure<T> {
    /// [`None`] after its end.
    sequence: Option<Sequence<T>>,
    requests: Requests,
}

impl<T> Procedure<T> {
    pub(crate) fn new<F>(sequence: impl FnOnce(Requests) -> F) -> Self
    where
        F: Future<Output = Result<T, Error>> + 'static,
    {
        let requests = Requests::default();
        Self {
            sequence: Some(Box::pin(sequence(requests.clone()))),
            requests,
        }
    }

    /// Convert the result. The requests stay the same.
    pub fn map<U>(self, convert: impl FnOnce(T) -> U + 'static) -> Procedure<U>
    where
        T: 'static,
    {
        Procedure {
            sequence: self.sequence.map(|sequence| -> Sequence<U> {
                Box::pin(async move { sequence.await.map(convert) })
            }),
            requests: self.requests,
        }
    }

    /// Start the first request. [`Some`] is the end of the procedure.
    pub fn start(&mut self, session: &mut Session) -> Option<Result<T, Error>> {
        let mut context = Context::from_waker(Waker::noop());
        loop {
            let sequence = self.sequence.as_mut()?;
            if let Poll::Ready(result) = sequence.as_mut().poll(&mut context) {
                self.sequence = None;
                return Some(result);
            }
            let start = self.requests.0.start.take()?;
            let started = start(session);
            self.requests.0.is_sent.set(started.is_ok());
            match started {
                Ok(()) => return None,
                // The session did not send this request, so the sequence gets the error
                // as the answer.
                Err(error) => self.requests.0.response.set(Some(Err(error))),
            }
        }
    }

    /// Give the end of the present request, and start the next one. [`Some`] is the end
    /// of the procedure.
    ///
    /// An event `Closed` without an error is [`console::Error::Closed`].
    pub fn answer(
        &mut self,
        session: &mut Session,
        answer: Result<Answer, console::Error>,
    ) -> Option<Result<T, Error>> {
        self.requests.0.response.set(Some(answer));
        self.start(session)
    }

    /// The present part of [`install`](crate::install), to show it to a person. [`None`]
    /// for the other procedures.
    pub fn step(&self) -> Option<Step> {
        self.requests.0.step.get()
    }

    /// Give the bytes of the event `Output`.
    pub fn output(&mut self, bytes: &[u8]) {
        let mut output = self.requests.0.output.borrow_mut();
        output.extend_from_slice(bytes);
        let excess = output.len().saturating_sub(MAXIMUM_OUTPUT);
        if excess != 0 {
            output.drain(..excess);
            self.requests.0.is_cut.set(true);
        }
    }
}

#[derive(Default)]
struct Exchange {
    /// The next request.
    start: Cell<Option<Start>>,
    step: Cell<Option<Step>>,
    /// The session accepted the last request.
    is_sent: Cell<bool>,
    /// The end of the present request.
    response: Cell<Option<Response>>,
    /// Output of the present program.
    output: RefCell<Vec<u8>>,
    /// The start of the output is not in `output`.
    is_cut: Cell<bool>,
}

/// The side of the sequence.
#[derive(Clone, Default)]
pub(crate) struct Requests(Rc<Exchange>);

impl Requests {
    /// Start one request on the session, and wait for its end.
    pub(crate) async fn request(
        &self,
        start: impl FnOnce(&mut Session) -> Result<(), console::Error> + 'static,
    ) -> Response {
        self.0.start.set(Some(Box::new(start)));
        poll_fn(|_| self.0.response.take().map_or(Poll::Pending, Poll::Ready)).await
    }

    /// List a directory. [`None`] when the device does not have it.
    pub(crate) async fn list(&self, path: String) -> Result<Option<Vec<Entry>>, Error> {
        match self.request(move |session| session.list(&path)).await {
            Ok(Answer::Entries(entries)) => Ok(Some(entries)),
            Err(error) if is_not_found(&error) => Ok(None),
            answer => Err(unexpected(answer)),
        }
    }

    /// Write a file. `content` makes the bytes only when the session takes them.
    pub(crate) async fn write(
        &self,
        path: String,
        content: impl FnOnce() -> Vec<u8> + 'static,
        mode: Option<u16>,
    ) -> Result<(), Error> {
        match self
            .request(move |session| session.write(&path, content(), mode))
            .await
        {
            Ok(Answer::Done) => Ok(()),
            Err(console::Error::Refused {
                code: FailureCode::Failed | FailureCode::NoSpace,
                text,
            }) => Err(Error::NotStored(Report {
                text,
                is_complete: true,
            })),
            answer => Err(unexpected(answer)),
        }
    }

    pub(crate) fn set_step(&self, step: Step) {
        self.0.step.set(Some(step));
    }

    /// Run a program that changes the device, and return its exit status and its output.
    pub(crate) async fn run(
        &self,
        program: &'static str,
        arguments: Vec<String>,
        silence: Duration,
    ) -> Result<(i32, Report), Error> {
        let answer = self
            .request(move |session| {
                let arguments: Vec<_> = arguments.iter().map(String::as_str).collect();
                session.run(program, &arguments, Some(silence))
            })
            .await;
        match answer {
            Ok(Answer::Exited {
                status,
                is_output_complete,
            }) => Ok((status, self.report(is_output_complete))),
            Err(error) if is_not_found(&error) => Err(Error::NotSupported(program)),
            // The device did not start the program, or the session did not send the
            // request: it can wait for an answer that changes the status.
            Err(
                error @ (console::Error::Refused { .. }
                | console::Error::NotPermitted
                | console::Error::Unsupported),
            ) => Err(error.into()),
            Err(error) if !self.0.is_sent.get() => Err(error.into()),
            answer => Err(Error::NoResult(
                answer.err().unwrap_or(console::Error::Protocol),
            )),
        }
    }

    /// Take the output of the last program. `is_complete` is the value of the session.
    fn report(&self, is_complete: bool) -> Report {
        let is_cut = self.0.is_cut.take();
        Report {
            text: String::from_utf8_lossy(&self.0.output.take())
                .trim()
                .to_owned(),
            is_complete: is_complete && !is_cut,
        }
    }
}

/// Whether `name` is one part of a path, with only characters that have no special
/// meaning for the shell of the device.
pub(crate) fn is_file_name(name: &str) -> bool {
    !matches!(name, "" | "." | "..")
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._-+".contains(&byte))
}

pub(crate) fn is_not_found(error: &console::Error) -> bool {
    matches!(
        error,
        console::Error::Refused {
            code: FailureCode::NotFound,
            ..
        }
    )
}

pub(crate) fn unexpected(answer: Response) -> Error {
    answer.err().unwrap_or(console::Error::Protocol).into()
}
