//! `computerd`: the daemon that runs inside a remote computer.
//!
//! It exposes a PTY session (shell, stdin, stdout, resize) over a WebSocket
//! using a tiny JSON text frame protocol, plus `GET /healthz` for liveness.
//!
//! # Frame protocol
//!
//! Every WebSocket text message is one JSON object tagged with `type`:
//!
//! ```json
//! {"type": "stdin",  "data": "<base64 bytes>"}
//! {"type": "stdout", "data": "<base64 bytes>"}
//! {"type": "resize", "cols": 80, "rows": 24}
//! {"type": "exit",   "code": 0}
//! ```
//!
//! * `stdin` flows client -> daemon, `stdout` flows daemon -> client; both
//!   carry raw terminal bytes base64 encoded so a JSON text frame can hold
//!   arbitrary bytes (control sequences, UTF-8 split across reads).
//! * `resize` carries the new terminal dimensions; `cols` and `rows` must be
//!   between [`frame::MIN_DIMENSION`] and [`frame::MAX_DIMENSION`].
//! * `exit` is sent by the daemon when the shell exits; `code` is the exit
//!   status when the PTY reported one.
//!
//! The protocol is deliberately JSON text so it can be proxied unchanged by
//! the gateway's `GET /computers/{id}/terminal` WebSocket route.

pub mod browser;
pub mod frame;
pub mod ops;
pub mod pty;
pub mod shell;
