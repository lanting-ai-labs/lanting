//! A PTY backed shell session.
//!
//! [`PtySession`] wraps `portable-pty`: `spawn` opens a pseudo terminal and
//! starts the shell in it, `write` sends bytes to the shell, `resize` updates
//! the window size and `kill` terminates the child. Output is read from the
//! master side as a raw byte stream (the caller forwards it as `stdout`
//! frames); it is never decoded as text here, so control sequences and UTF-8
//! split across reads stay intact.

use std::io::{Read, Write};
use std::sync::Mutex;

use portable_pty::{Child, CommandBuilder, MasterPty, PtyPair, PtySize, native_pty_system};
use thiserror::Error;

use crate::frame::{MAX_DIMENSION, MIN_DIMENSION};

/// Why a PTY operation failed.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum PtyError {
    /// The pseudo terminal could not be opened or the shell could not start.
    #[error("could not spawn the shell: {0}")]
    Spawn(String),
    /// The reader / writer handle could not be obtained.
    #[error("could not open the pty handle: {0}")]
    Handle(String),
    /// Writing to the shell failed.
    #[error("could not write to the pty: {0}")]
    Write(String),
    /// Resizing failed.
    #[error("could not resize the pty: {0}")]
    Resize(String),
    /// Killing the child failed.
    #[error("could not kill the shell: {0}")]
    Kill(String),
    /// The requested dimensions are outside the accepted range.
    #[error("invalid terminal size {cols}x{rows}")]
    Size {
        /// Requested columns.
        cols: u16,
        /// Requested rows.
        rows: u16,
    },
    /// The reader handle was already taken.
    #[error("the pty reader was already taken")]
    ReaderTaken,
}

/// A shell running inside a pseudo terminal.
pub struct PtySession {
    master: Mutex<Box<dyn MasterPty + Send>>,
    writer: Mutex<Box<dyn Write + Send>>,
    child: Mutex<Box<dyn Child + Send + Sync>>,
    reader: Mutex<Option<Box<dyn Read + Send>>>,
}

impl PtySession {
    /// Opens a PTY of `cols` x `rows` and spawns `shell` in it.
    ///
    /// The shell inherits the daemon's environment plus `TERM=xterm-256color`.
    /// The slave side is dropped right after the spawn so the reader sees EOF
    /// when the shell exits.
    pub fn spawn(shell: &str, cols: u16, rows: u16) -> Result<Self, PtyError> {
        validate_size(cols, rows)?;

        let pair = native_pty_system()
            .openpty(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|err| PtyError::Spawn(err.to_string()))?;
        let PtyPair { slave, master } = pair;

        let mut command = CommandBuilder::new(shell);
        command.env("TERM", "xterm-256color");
        let child = slave
            .spawn_command(command)
            .map_err(|err| PtyError::Spawn(err.to_string()))?;
        drop(slave);

        let reader = master
            .try_clone_reader()
            .map_err(|err| PtyError::Handle(err.to_string()))?;
        let writer = master
            .take_writer()
            .map_err(|err| PtyError::Handle(err.to_string()))?;

        Ok(Self {
            master: Mutex::new(master),
            writer: Mutex::new(writer),
            child: Mutex::new(child),
            reader: Mutex::new(Some(reader)),
        })
    }

    /// Takes the output reader. Output is a raw byte stream; only the first
    /// call succeeds.
    pub fn take_reader(&self) -> Result<Box<dyn Read + Send>, PtyError> {
        self.reader
            .lock()
            .expect("pty reader poisoned")
            .take()
            .ok_or(PtyError::ReaderTaken)
    }

    /// Writes bytes to the shell's stdin.
    pub fn write(&self, bytes: &[u8]) -> Result<(), PtyError> {
        let mut writer = self.writer.lock().expect("pty writer poisoned");
        writer
            .write_all(bytes)
            .and_then(|()| writer.flush())
            .map_err(|err| PtyError::Write(err.to_string()))
    }

    /// Updates the terminal size.
    pub fn resize(&self, cols: u16, rows: u16) -> Result<(), PtyError> {
        validate_size(cols, rows)?;
        let master = self.master.lock().expect("pty master poisoned");
        master
            .resize(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|err| PtyError::Resize(err.to_string()))
    }

    /// Terminates the shell.
    pub fn kill(&self) -> Result<(), PtyError> {
        let mut child = self.child.lock().expect("pty child poisoned");
        child.kill().map_err(|err| PtyError::Kill(err.to_string()))
    }

    /// Waits for the shell to exit and returns its exit code.
    pub fn wait(&self) -> Result<Option<i32>, PtyError> {
        let mut child = self.child.lock().expect("pty child poisoned");
        let status = child
            .wait()
            .map_err(|err| PtyError::Spawn(err.to_string()))?;
        Ok(Some(status.exit_code() as i32))
    }
}

fn validate_size(cols: u16, rows: u16) -> Result<(), PtyError> {
    if (MIN_DIMENSION..=MAX_DIMENSION).contains(&cols)
        && (MIN_DIMENSION..=MAX_DIMENSION).contains(&rows)
    {
        Ok(())
    } else {
        Err(PtyError::Size { cols, rows })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_terminal_sizes_are_refused_before_touching_the_pty() {
        assert_eq!(
            validate_size(0, 24),
            Err(PtyError::Size { cols: 0, rows: 24 })
        );
        assert_eq!(
            validate_size(80, MAX_DIMENSION + 1),
            Err(PtyError::Size {
                cols: 80,
                rows: MAX_DIMENSION + 1
            })
        );
        assert!(validate_size(80, 24).is_ok());
    }

    #[test]
    fn spawning_a_missing_shell_reports_an_error() {
        // No real PTY is required for this assertion: either opening the PTY
        // or spawning the nonexistent binary fails, and both surface as an
        // error instead of a panic.
        let result = PtySession::spawn("/nonexistent/lanting-shell", 80, 24);
        assert!(result.is_err());
    }
}
