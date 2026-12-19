use std::{
    io::{self, Read, Write},
    sync::{
        OnceLock,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use serialport::{SerialPort, SerialPortBuilder};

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
    pub(super) fn open(
        path: &str,
        baud_rate: u32,
        pseudo_terminal: bool,
        cancellation: Cancellation,
    ) -> io::Result<Self> {
        cancellation.check()?;
        let builder = serialport::new(path, baud_rate)
            .preserve_dtr_on_open()
            .flow_control(serialport::FlowControl::None)
            .timeout(READ_INTERVAL);
        let inner = open_port(builder, pseudo_terminal)?;
        // Input from an earlier command can still be in the buffer.
        inner.clear(serialport::ClearBuffer::Input)?;
        Ok(Self {
            inner,
            cancellation,
        })
    }
}

impl Read for Port {
    fn read(&mut self, data: &mut [u8]) -> io::Result<usize> {
        self.cancellation.check()?;
        self.inner.read(data)
    }
}

impl Write for Port {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.inner.write(data)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

#[cfg(unix)]
fn open_port(builder: SerialPortBuilder, pseudo_terminal: bool) -> io::Result<Box<dyn SerialPort>> {
    use std::{mem::MaybeUninit, os::fd::AsRawFd};

    let port = builder.open_native()?;
    let descriptor = port.as_raw_fd();
    let mut attributes = MaybeUninit::uninit();
    // Clear both lines in one call. An intermediate line state can reset
    // a board. Disable hangup so closing the port leaves them inactive.
    // SAFETY: the port owns the descriptor and both pointers are valid.
    unsafe {
        if !pseudo_terminal {
            let lines = libc::TIOCM_DTR | libc::TIOCM_RTS;
            terminal_result(libc::ioctl(descriptor, libc::TIOCMBIC, &lines))?;
        }
        terminal_result(libc::tcgetattr(descriptor, attributes.as_mut_ptr()))?;
        let mut attributes = attributes.assume_init();
        attributes.c_cflag &= !libc::HUPCL;
        terminal_result(libc::tcsetattr(descriptor, libc::TCSANOW, &attributes))?;
    }
    Ok(Box::new(port))
}

#[cfg(unix)]
fn terminal_result(result: libc::c_int) -> io::Result<()> {
    if result < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

#[cfg(windows)]
fn open_port(builder: SerialPortBuilder, pseudo_terminal: bool) -> io::Result<Box<dyn SerialPort>> {
    let mut port = builder.open()?;
    if !pseudo_terminal {
        port.write_data_terminal_ready(false)?;
        port.write_request_to_send(false)?;
    }
    Ok(port)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_an_existing_interrupt_handler() {
        ctrlc::set_handler(|| {}).unwrap();
        assert!(Cancellation::listen().is_err());
    }
}
