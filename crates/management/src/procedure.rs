use alloc::{boxed::Box, rc::Rc, vec::Vec};
use core::{
    cell::{Cell, RefCell},
    future::{Future, poll_fn},
    pin::Pin,
    task::{Context, Poll, Waker},
};

use console::{Answer, Session};

use crate::Error;

/// Largest output of one program that a procedure keeps, in bytes. The end of the
/// output has the reason of an error.
const MAXIMUM_OUTPUT: usize = 4096;

type Start = Box<dyn FnOnce(&mut Session) -> Result<(), console::Error>>;
type Response = Result<Answer, console::Error>;

/// A sequence of requests on one session.
///
/// Call [`Self::start`], then [`Self::answer`] with the end of each request, until one
/// of them gives the result. Between the two calls, the caller operates the session as
/// for one request.
///
/// A procedure that is dropped starts no more requests. The present one continues:
/// stop it with [`Session::interrupt`].
pub struct Procedure<T> {
    future: Pin<Box<dyn Future<Output = Result<T, Error>>>>,
    requests: Requests,
}

impl<T> Procedure<T> {
    pub(crate) fn new<F>(sequence: impl FnOnce(Requests) -> F) -> Self
    where
        F: Future<Output = Result<T, Error>> + 'static,
    {
        let requests = Requests::default();
        Self {
            future: Box::pin(sequence(requests.clone())),
            requests,
        }
    }

    /// Start the first request. [`Some`] is the end of the procedure.
    pub fn start(&mut self, session: &mut Session) -> Option<Result<T, Error>> {
        let mut context = Context::from_waker(Waker::noop());
        loop {
            if let Poll::Ready(result) = self.future.as_mut().poll(&mut context) {
                return Some(result);
            }
            let start = self.requests.0.start.take()?;
            match start(session) {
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

    /// Give the bytes of the event `Output`.
    pub fn output(&mut self, bytes: &[u8]) {
        let mut output = self.requests.0.output.borrow_mut();
        output.extend_from_slice(bytes);
        let excess = output.len().saturating_sub(MAXIMUM_OUTPUT);
        output.drain(..excess);
    }
}

#[derive(Default)]
struct Exchange {
    /// The next request.
    start: Cell<Option<Start>>,
    /// The end of the present request.
    response: Cell<Option<Response>>,
    /// Output of the present program.
    output: RefCell<Vec<u8>>,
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
        self.0.output.borrow_mut().clear();
        self.0.start.set(Some(Box::new(start)));
        poll_fn(|_| self.0.response.take().map_or(Poll::Pending, Poll::Ready)).await
    }

    /// The output of the last program.
    pub(crate) fn take_output(&self) -> Vec<u8> {
        self.0.output.take()
    }
}
