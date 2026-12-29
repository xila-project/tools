use std::{
    fmt::{self, Write as _},
    io::{self, Read, Write},
    time::{Duration, Instant},
};

use console::{
    Answer, Error, Event, FailureCode, FileStatistics, FrameLimit, Options, Session, SessionState,
};

use management::{Problem, Procedure, Step};

use super::transport::Port;

/// Why a request has no result.
#[derive(Debug)]
pub(super) enum Failure {
    /// The device or the session refuses the request.
    Session(Error),
    /// The device refuses a change of its applications, or a request of it failed.
    Management(management::Error),
    /// The port or the user stops a change of the applications.
    Change(io::Error),
    /// The port, a local file or the user stops the request.
    Local(io::Error),
}

impl From<Error> for Failure {
    fn from(error: Error) -> Self {
        Self::Session(error)
    }
}

impl From<io::Error> for Failure {
    fn from(error: io::Error) -> Self {
        Self::Local(error)
    }
}

impl fmt::Display for Failure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        const LOOK: &str = "Use `applications` to see the result, and `recover-applications` to end an interrupted operation.";
        match self {
            Self::Session(error) => Printable(error).fmt(formatter),
            Self::Management(error) => {
                Printable(error).fmt(formatter)?;
                match error {
                    management::Error::NoResult(_) => write!(formatter, " {LOOK}"),
                    management::Error::Incomplete(_) => {
                        write!(formatter, "\nUse `recover-applications`.")
                    }
                    management::Error::Package {
                        problem: Problem::Busy,
                        ..
                    } => write!(
                        formatter,
                        "\nIf this occurs again, use `recover-applications`."
                    ),
                    _ => Ok(()),
                }
            }
            Self::Change(error) => write!(
                formatter,
                "{error} The operation can be complete, partial or not started. {LOOK}"
            ),
            Self::Local(error) => error.fmt(formatter),
        }
    }
}

impl std::error::Error for Failure {}

/// A text of the device for the terminal. A control character could change what the
/// terminal shows, so only a line feed stays as it is.
pub(super) struct Printable<T>(pub(super) T);

impl<T: fmt::Display> fmt::Display for Printable<T> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        for character in self.0.to_string().chars() {
            if character.is_control() && character != '\n' {
                write!(formatter, "{}", character.escape_default())?;
            } else {
                formatter.write_char(character)?;
            }
        }
        Ok(())
    }
}

/// A session on a port. Each method waits for the end of its request.
pub(super) struct Connection {
    pub(super) session: Session,
    port: Port,
    start: Instant,
    /// Longest time without output of a program.
    silence: Duration,
}

impl Connection {
    pub(super) fn new(port: Port, frame_limit: FrameLimit, timeout: Duration) -> Self {
        Self {
            session: Session::new(Options {
                frame_limit,
                answer_timeout: timeout,
                // The user selects the file, and this computer has the memory.
                maximum_size: u64::MAX,
            }),
            port,
            start: Instant::now(),
            silence: timeout,
        }
    }

    pub(super) fn state(&self) -> Option<SessionState> {
        self.session.status().map(|status| status.state)
    }

    /// Wait for the answer to the present request.
    pub(super) fn answer(&mut self) -> Result<Answer, Failure> {
        self.wait(|_| ())
    }

    /// Wait for the answer to the present request.
    pub(super) fn wait(&mut self, mut progress: impl FnMut(u64)) -> Result<Answer, Failure> {
        self.receive(|event| {
            if let Event::Progress(bytes) = event {
                progress(bytes);
            }
            Ok(())
        })
    }

    /// Wait for the answer to the present request, and give each other event to
    /// `handle`.
    fn receive(
        &mut self,
        mut handle: impl FnMut(Event) -> io::Result<()>,
    ) -> Result<Answer, Failure> {
        let mut buffer = [0; 1024];
        loop {
            self.send()?;
            while let Some(event) = self.session.next_event() {
                match event {
                    Event::Completed(answer) => return Ok(answer),
                    Event::Failed(error) | Event::Closed(Some(error)) => return Err(error.into()),
                    Event::Closed(None) => return Err(Error::Closed.into()),
                    event => handle(event)?,
                }
            }
            // The port returns after a short time when nothing arrives.
            match self.port.read(&mut buffer) {
                Ok(count) => self.session.receive(&buffer[..count], self.start.elapsed()),
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::TimedOut | io::ErrorKind::Interrupted
                    ) => {}
                Err(error) => return Err(error.into()),
            }
            self.session.advance(self.start.elapsed());
        }
    }

    fn send(&mut self) -> io::Result<()> {
        let output = self.session.output();
        if output.is_empty() {
            return Ok(());
        }
        let result = self.port.write_all(output).and_then(|()| self.port.flush());
        self.session.written(usize::MAX);
        result
    }

    /// The type and the size of `path`, or [`None`] when nothing has this path.
    pub(super) fn find(&mut self, path: &str) -> Result<Option<FileStatistics>, Failure> {
        self.session.statistics(path)?;
        match self.answer() {
            Ok(Answer::Statistics(statistics)) => Ok(Some(statistics)),
            Err(Failure::Session(Error::Refused {
                code: FailureCode::NotFound,
                ..
            })) => Ok(None),
            answer => answer.and(Err(Error::Protocol.into())),
        }
    }

    /// Run a program, write its output to `output`, and return its exit status and
    /// whether the output is complete.
    /// The other console text, for example the log, goes to the error output.
    pub(super) fn run(
        &mut self,
        path: &str,
        arguments: &[&str],
        output: &mut dyn Write,
    ) -> Result<(i32, bool), Failure> {
        self.session.run(path, arguments, Some(self.silence))?;
        let answer = self.receive(|event| {
            if let Event::Output(bytes) = event {
                output.write_all(&bytes)?;
                output.flush()?;
            } else if let Event::Text(bytes) = event {
                io::stderr().write_all(&bytes)?;
            }
            Ok(())
        });
        match answer {
            Ok(Answer::Exited {
                status,
                is_output_complete,
            }) => Ok((status, is_output_complete)),
            answer => answer.and(Err(Error::Protocol.into())),
        }
    }

    /// Do each request of `procedure`, and return its result. The console text that is
    /// not output, for example the log, goes to the error output.
    pub(super) fn perform<T>(&mut self, procedure: Procedure<T>) -> Result<T, Failure> {
        self.perform_steps(procedure, |_, _| ())
    }

    /// Like [`Self::perform`], and give each step and the bytes of the present file to
    /// `show`.
    fn perform_steps<T>(
        &mut self,
        mut procedure: Procedure<T>,
        mut show: impl FnMut(Step, u64),
    ) -> Result<T, Failure> {
        let mut result = procedure.start(&mut self.session);
        loop {
            if let Some(result) = result {
                return result.map_err(Failure::Management);
            }
            let step = procedure.step();
            if let Some(step) = step {
                show(step, 0);
            }
            let answer = match self.receive(|event| {
                match event {
                    Event::Progress(bytes) => {
                        if let Some(step) = step {
                            show(step, bytes);
                        }
                    }
                    Event::Output(bytes) => procedure.output(&bytes),
                    Event::Text(bytes) => io::stderr().write_all(&bytes)?,
                    _ => {}
                }
                Ok(())
            }) {
                Ok(answer) => Ok(answer),
                Err(Failure::Session(error)) => Err(error),
                Err(error) => return Err(error),
            };
            result = procedure.answer(&mut self.session, answer);
        }
    }

    /// Change the applications. The change can continue after an error of the port.
    pub(super) fn change<T>(
        &mut self,
        procedure: Procedure<T>,
        show: impl FnMut(Step, u64),
    ) -> Result<T, Failure> {
        self.perform_steps(procedure, show)
            .map_err(|error| match error {
                Failure::Local(error) => Failure::Change(error),
                error => error,
            })
    }

    pub(super) fn end(&mut self) -> Result<(), Failure> {
        // `restart` ends the session.
        if self.session.status().is_none() {
            return Ok(());
        }
        self.session.end()?;
        match self.answer() {
            Err(Failure::Session(Error::Closed)) => Ok(()),
            answer => answer.map(|_| ()),
        }
    }

    /// Stop the session after an error. The first error is the important one.
    pub(super) fn interrupt(&mut self) {
        self.session.interrupt();
        let _ = self.send();
    }
}
