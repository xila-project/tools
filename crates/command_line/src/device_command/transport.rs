use std::{
    io::{self, Read, Write},
    sync::{
        OnceLock,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use serialport::SerialPort;

const READ_INTERVAL: Duration = Duration::from_millis(100);
static INTERRUPTS: AtomicUsize = AtomicUsize::new(0);

#[derive(Clone, Copy)]
pub(super) struct Cancellation(usize);

impl Cancellation {
    pub(super) fn listen() -> io::Result<Self> {
        static HANDLER: OnceLock<Result<(), ctrlc::Error>> = OnceLock::new();
        let initial = INTERRUPTS.load(Ordering::Relaxed);
        HANDLER
            .get_or_init(|| {
                ctrlc::set_handler(|| {
                    INTERRUPTS.fetch_add(1, Ordering::Relaxed);
                })
            })
            .as_ref()
            .map_err(|error| io::Error::other(error.to_string()))?;
        Ok(Self(initial))
    }

    pub(super) fn check(self) -> io::Result<()> {
        if INTERRUPTS.load(Ordering::Relaxed) != self.0 {
            Err(io::Error::other("Transfer interrupted by Control+C."))
        } else {
            Ok(())
        }
    }
}

pub(super) struct Port {
    inner: Box<dyn SerialPort>,
    cancellation: Cancellation,
}

impl Port {
    pub(super) fn open(path: &str, baud_rate: u32, cancellation: Cancellation) -> io::Result<Self> {
        cancellation.check()?;
        // The USB consoles send output only while DTR is asserted, and an
        // ESP32 resets when RTS is asserted and DTR is not. So keep both
        // asserted. The kernel of Linux and macOS asserts both when it opens
        // the port. It releases both when it closes the port, if HUPCL is
        // set. HUPCL is set by default.
        #[cfg_attr(not(windows), allow(unused_mut))]
        let mut inner = serialport::new(path, baud_rate)
            .preserve_dtr_on_open()
            .flow_control(serialport::FlowControl::None)
            .timeout(READ_INTERVAL)
            .open()?;
        // Windows opens with both lines released. Assert DTR first: RTS
        // alone resets an ESP32.
        #[cfg(windows)]
        {
            inner.write_data_terminal_ready(true)?;
            inner.write_request_to_send(true)?;
        }
        // Input from an earlier command can still be in the buffer.
        inner.clear(serialport::ClearBuffer::Input)?;
        Ok(Self {
            inner,
            cancellation,
        })
    }
}

#[cfg(windows)]
impl Drop for Port {
    fn drop(&mut self) {
        // Release RTS first, so that RTS is never asserted alone.
        let _ = self.inner.write_request_to_send(false);
        let _ = self.inner.write_data_terminal_ready(false);
    }
}

/// `serialport` has no kind for some errors of a port that goes away.
fn lost_port(error: io::Error) -> io::Error {
    match error.kind() {
        io::ErrorKind::Other => io::Error::new(io::ErrorKind::BrokenPipe, error),
        _ => error,
    }
}

impl Read for Port {
    fn read(&mut self, data: &mut [u8]) -> io::Result<usize> {
        self.cancellation.check()?;
        self.inner.read(data).map_err(lost_port)
    }
}

impl Write for Port {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.inner.write(data).map_err(lost_port)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush().map_err(lost_port)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_error_without_a_kind_is_a_lost_port() {
        let kind = |kind| lost_port(io::Error::new(kind, "Text")).kind();
        assert_eq!(kind(io::ErrorKind::Other), io::ErrorKind::BrokenPipe);
        assert_eq!(kind(io::ErrorKind::TimedOut), io::ErrorKind::TimedOut);
    }

    #[test]
    fn reports_an_existing_interrupt_handler() {
        ctrlc::set_handler(|| {}).unwrap();
        assert!(Cancellation::listen().is_err());
    }
}
