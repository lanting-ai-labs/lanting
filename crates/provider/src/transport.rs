//! Shared HTTP + SSE transport for the streaming adapters.
//!
//! Every adapter issues one `POST` with a JSON body, checks the status and then
//! decodes the response body as Server-Sent Events. Only the request body and
//! the frame-to-event mapping differ per vendor, so the two halves are
//! separated: [`send_stream`] owns the HTTP + SSE plumbing and [`FrameDecoder`]
//! owns the vendor specific decoding of one [`SseFrame`].

use std::collections::VecDeque;
use std::pin::Pin;

use bytes::Bytes;
use futures_util::StreamExt;
use futures_util::stream::unfold;

use crate::sse::{SseFrame, SseParser};
use crate::{EventStream, ProviderError, StreamEvent};

/// Longest upstream error body kept in [`ProviderError::Http`].
pub(crate) const MAX_ERROR_BODY: usize = 512;

/// Turns SSE frames into normalized events, one frame at a time.
///
/// Implementations may be stateful (accumulating tool call fragments, carrying
/// token counts across frames); [`send_stream`] calls them in the order the
/// upstream produced the frames.
pub(crate) trait FrameDecoder: Send {
    /// Decodes one frame into the events it produced.
    fn decode(&mut self, frame: &SseFrame) -> Result<Vec<StreamEvent>, ProviderError>;

    /// Whether the stream reached its terminal frame and no further bytes need
    /// to be pulled from the upstream.
    fn is_done(&self) -> bool;
}

/// Truncates an upstream error body on a char boundary.
pub(crate) fn truncate_body(body: &str) -> String {
    if body.len() <= MAX_ERROR_BODY {
        return body.to_owned();
    }
    let mut end = MAX_ERROR_BODY;
    while !body.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}...", &body[..end])
}

/// Sends a prepared streaming request and turns the SSE response into an
/// [`EventStream`].
///
/// Cancellation: the returned stream owns the response body, so dropping it
/// (directly, or by losing a `tokio::select!` branch) drops the underlying HTTP
/// connection and aborts the upstream request. The initial `send()` future is
/// cancel safe as well — dropping it before completion cancels the request.
pub(crate) async fn send_stream<D>(
    request: reqwest::RequestBuilder,
    decoder: D,
) -> Result<EventStream, ProviderError>
where
    D: FrameDecoder + 'static,
{
    let response = request
        .header(reqwest::header::ACCEPT, "text/event-stream")
        .send()
        .await
        .map_err(|err| ProviderError::Transport(err.to_string()))?;

    let status = response.status();
    if !status.is_success() {
        let body = response.text().await.unwrap_or_default();
        return Err(ProviderError::Http {
            status: status.as_u16(),
            body: truncate_body(&body),
        });
    }

    let state = StreamState {
        body: Box::pin(response.bytes_stream()),
        parser: SseParser::new(),
        decoder: Box::new(decoder),
        queue: VecDeque::new(),
        done: false,
    };

    let stream = unfold(state, |mut state| async move {
        loop {
            if let Some(event) = state.queue.pop_front() {
                return Some((Ok(event), state));
            }
            if state.done {
                return None;
            }
            match state.body.next().await {
                Some(Ok(chunk)) => {
                    let frames = state.parser.push(&chunk);
                    if let Err(err) = state.ingest(frames) {
                        state.done = true;
                        return Some((Err(err), state));
                    }
                }
                Some(Err(err)) => {
                    state.done = true;
                    return Some((Err(ProviderError::Transport(err.to_string())), state));
                }
                None => {
                    let frames = state.parser.finish();
                    let result = state.ingest(frames);
                    state.done = true;
                    if let Err(err) = result {
                        return Some((Err(err), state));
                    }
                }
            }
        }
    });

    Ok(Box::pin(stream))
}

/// Everything the stream task needs between polls.
struct StreamState {
    body: Pin<Box<dyn futures_util::Stream<Item = Result<Bytes, reqwest::Error>> + Send>>,
    parser: SseParser,
    decoder: Box<dyn FrameDecoder>,
    queue: VecDeque<StreamEvent>,
    done: bool,
}

impl StreamState {
    fn ingest(&mut self, frames: Vec<SseFrame>) -> Result<(), ProviderError> {
        for frame in frames {
            let events = self.decoder.decode(&frame)?;
            self.queue.extend(events);
            if self.decoder.is_done() {
                // Stop pulling bytes once the decoder saw its terminal frame;
                // queued events are still drained first.
                self.done = true;
                break;
            }
        }
        Ok(())
    }
}
