use std::io;

use console_protocol::{HashAlgorithm, MAXIMUM_DATA, Message};
use sha2::{Digest, Sha256};

use super::{FileStatistics, Session, invalid_data};

/// The Espressif console can queue 256 input bytes. A write frame with
/// 176 data bytes encodes to 248 bytes, including the line feed.
pub(crate) const SERIAL_FRAME_LIMIT: usize = 256;
const SERIAL_DATA_LIMIT: usize = 176;

/// Limits that apply to requests on the host transport.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransportKind {
    Serial,
    PseudoTerminal,
}

impl TransportKind {
    fn data_limit(self, advertised: u16) -> usize {
        usize::from(advertised).min(match self {
            Self::Serial => SERIAL_DATA_LIMIT,
            Self::PseudoTerminal => MAXIMUM_DATA,
        })
    }
}

impl<Transport: io::Read + io::Write> Session<Transport> {
    /// Read entries as they arrive. Each entry has a name, kind and size.
    pub fn list(
        &mut self,
        path: &str,
        mut entry: impl FnMut(&str, FileStatistics) -> io::Result<()>,
    ) -> io::Result<()> {
        self.require_file_transfer()?;
        self.send(Message::List { path })?;
        self.receive(None, |message| match message {
            Message::Entry { kind, size, name } => {
                entry(name, FileStatistics { kind, size })?;
                Ok(None)
            }
            Message::Done => Ok(Some(())),
            _ => Err(invalid_data(
                "Expected a directory entry or the end of the list.",
            )),
        })
    }

    /// Download a file and verify its SHA-256 digest. The caller must discard
    /// output if this method fails. Progress reports the number of bytes read.
    pub fn pull(
        &mut self,
        path: &str,
        output: &mut impl io::Write,
        mut progress: impl FnMut(u64),
    ) -> io::Result<u64> {
        self.require_file_transfer()?;
        self.send(Message::Read { path })?;
        let mut hasher = Sha256::new();
        let mut received = 0;
        self.receive(None, |message| match message {
            Message::Data { data } => {
                output.write_all(data)?;
                hasher.update(data);
                received += data.len() as u64;
                progress(received);
                Ok(None)
            }
            Message::DataEnd {
                algorithm: HashAlgorithm::Sha256,
                digest,
            } if hasher.clone().finalize().as_slice() == digest => Ok(Some(received)),
            Message::DataEnd { .. } => {
                Err(invalid_data("The download SHA-256 digest does not match."))
            }
            _ => Err(invalid_data(
                "Expected file data or the end of the download.",
            )),
        })
    }

    /// Upload exactly `size` bytes. The device verifies their SHA-256 digest
    /// before it replaces the destination. Progress reports acknowledged bytes.
    ///
    /// `mode` has the permission bits of the device file, at most `0o777`. The
    /// device selects them when `mode` is [`None`].
    pub fn push(
        &mut self,
        path: &str,
        size: u64,
        mode: Option<u16>,
        input: &mut impl io::Read,
        mut progress: impl FnMut(u64),
    ) -> io::Result<()> {
        self.require_file_transfer()?;
        self.send(Message::WriteBegin { path, size, mode })?;
        self.expect_done()?;
        let mut buffer = [0; MAXIMUM_DATA];
        let maximum_data = self.transport_kind.data_limit(self.maximum_data);
        let mut hasher = Sha256::new();
        let mut written = 0;
        while written < size {
            let count = (size - written).min(maximum_data as u64) as usize;
            let data = &mut buffer[..count];
            input.read_exact(data)?;
            self.send(Message::WriteData { data })?;
            self.expect_done()?;
            hasher.update(data);
            written += count as u64;
            progress(written);
        }
        let digest = hasher.finalize().into();
        self.send(Message::WriteEnd {
            algorithm: HashAlgorithm::Sha256,
            digest,
        })?;
        self.expect_done()
    }

    /// Remove a file or an empty directory.
    pub fn remove(&mut self, path: &str) -> io::Result<()> {
        self.require_file_transfer()?;
        self.send(Message::Remove { path })?;
        self.expect_done()
    }

    /// Run an executable, print its console output to `output` and return its status.
    /// The caller passes the arguments as individual strings.
    pub fn run(
        &mut self,
        path: &str,
        arguments: &[&str],
        output: &mut impl io::Write,
    ) -> io::Result<i32> {
        self.require_file_transfer()?;
        if arguments == [""] || arguments.iter().any(|argument| argument.contains('\0')) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Invalid executable arguments.",
            ));
        }
        self.send(Message::Run {
            path,
            arguments: &arguments.join("\0"),
        })?;
        let mut started = false;
        self.receive_with_text(None, Some(output), |message| match message {
            Message::Done if !started => {
                started = true;
                Ok(None)
            }
            Message::Exited { status } if started => Ok(Some(status)),
            _ => Err(invalid_data("Expected the executable to start or exit.")),
        })
    }

    /// Request that the responder discard any incomplete upload and return to
    /// the shell. Use only after the handshake has succeeded.
    pub fn interrupt(mut self) -> io::Result<()> {
        self.write_interrupt()
    }

    fn expect_done(&mut self) -> io::Result<()> {
        self.receive(None, |message| match message {
            Message::Done => Ok(Some(())),
            _ => Err(invalid_data("Expected an acknowledgement from the device.")),
        })
    }
}
