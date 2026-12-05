use std::error::Error;
use std::fmt;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::task::{Context, Poll};
use std::time::Duration;

use axum::body::{Body, Bytes, HttpBody};
use axum::http::StatusCode;
use axum::response::Response;
use http_body::{Frame, SizeHint};
use tokio::io::{AsyncRead, ReadBuf};
use tokio::sync::{OwnedSemaphorePermit, oneshot};
use tokio::time::Instant;

use crate::AppState;
use crate::api_error::{ErrorCode, coded_response};
use crate::db::AccountSlot;

/// Seconds a request waits for a slot before it is refused.
pub(crate) const QUEUE_WAIT_SECS: u64 = 10;

/// Seconds a slotted response or a streamed export may go without the connection taking a byte
/// before the server gives up on it, and seconds into the send from which it must also average
/// the admin's send floor.
pub(crate) const SEND_SECS: u64 = 120;

/// Bytes of a slotted response the server hands the connection at once, 64 KiB.
const CHUNK_BYTES: usize = 65_536;

/// The kinds of request that run a few at a time, each holding a whole board in memory or
/// streaming a file. Each names the account it counts against, and holds one of that account's
/// slots and one of the server's.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(crate) enum Slot<'a> {
    /// An attachment upload to a task of the named account, or a board import into it, which
    /// holds its slots until its file is stored.
    Upload(&'a str),
    /// An attachment download from a task of the named account, which holds its slots until its
    /// file is sent.
    Download(&'a str),
    /// A request that reads every task of a board the named account owns, such as the board page
    /// and the board archive, which holds its slots until its response is sent.
    Board(&'a str),
    /// A calendar feed of a board the named account owns, which shares the server's whole-board
    /// slots but has its own per-account share, so a slow feed reader never holds the owner's.
    Feed(&'a str),
}

impl Slot<'_> {
    /// Waits up to [`QUEUE_WAIT_SECS`] in all for every slot this kind needs, or returns the 503
    /// `busy` that refuses the request.
    pub(crate) async fn acquire(self, state: &AppState) -> Result<SlotGuard, Box<Response>> {
        let (kind, account, server, noun) = match self {
            Self::Upload(account) => (AccountSlot::Upload, account, &state.uploads, "uploads"),
            Self::Download(account) => (
                AccountSlot::Download,
                account,
                &state.downloads,
                "downloads",
            ),
            Self::Board(account) => (
                AccountSlot::Board,
                account,
                &state.boards,
                "whole-board reads",
            ),
            Self::Feed(account) => (
                AccountSlot::Feed,
                account,
                &state.boards,
                "whole-board reads",
            ),
        };
        let queues = [state.account_slot(kind, account), Arc::clone(server)];
        let deadline = Instant::now() + Duration::from_secs(QUEUE_WAIT_SECS);
        let mut permits = Vec::with_capacity(queues.len());
        for queue in queues {
            match tokio::time::timeout_at(deadline, queue.acquire_owned()).await {
                Ok(Ok(permit)) => permits.push(permit),
                _ => {
                    return Err(Box::new(coded_response(
                        StatusCode::SERVICE_UNAVAILABLE,
                        ErrorCode::Busy,
                        format!(
                            "the server is taking as many {noun} as it can, try again in a moment"
                        ),
                    )));
                }
            }
        }
        Ok(SlotGuard {
            _permits: permits,
            floor_kib: state.send_floor_kib(),
        })
    }
}

/// The slots a request holds, freed when it is dropped.
#[derive(Debug)]
pub(crate) struct SlotGuard {
    /// One permit per slot the request took.
    _permits: Vec<OwnedSemaphorePermit>,
    /// The send floor in force when the request took its slots, in KiB a second.
    floor_kib: u32,
}

impl SlotGuard {
    /// Returns the send floor in force when the request took its slots, in KiB a second.
    pub(crate) fn floor_kib(&self) -> u32 {
        self.floor_kib
    }
}

/// The waits for board events a request holds, freed when it is dropped, which includes the
/// client hanging up.
#[derive(Debug)]
pub(crate) struct WaitGuard {
    /// The permit of the token, if the request uses one, and the permit of the account.
    _permits: Vec<OwnedSemaphorePermit>,
}

impl WaitGuard {
    /// Takes a wait of the account `account` and, for a request that uses an API token, of the
    /// token `token`. Returns the slot that has none left, without queueing.
    pub(crate) fn hold(
        state: &AppState,
        account: &str,
        token: Option<&str>,
    ) -> Result<Self, AccountSlot> {
        let mut queues = Vec::with_capacity(2);
        if let Some(token) = token {
            queues.push((AccountSlot::TokenWait, token));
        }
        queues.push((AccountSlot::Wait, account));
        let mut permits = Vec::with_capacity(queues.len());
        for (kind, holder) in queues {
            let permit = state
                .account_slot(kind, holder)
                .try_acquire_owned()
                .map_err(|_| kind)?;
            permits.push(permit);
        }
        Ok(Self { _permits: permits })
    }
}

/// Why a slotted response stopped before its last byte.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(crate) enum SendFailed {
    /// When the connection took no bytes for [`SEND_SECS`], or averaged under the send floor,
    /// `floor_kib` KiB a second, once [`SEND_SECS`] had passed.
    TimedOut {
        /// The send floor the send had to meet, in KiB a second.
        floor_kib: u32,
    },
    /// When the file the response streams could not be read to its end.
    Unreadable,
}

impl fmt::Display for SendFailed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TimedOut { floor_kib } => write!(
                f,
                "the connection took no bytes for {SEND_SECS} seconds, or under {floor_kib} KiB \
                 a second on average, the send floor, which the admin can change in the settings"
            ),
            Self::Unreadable => write!(f, "the file could not be read to its end"),
        }
    }
}

impl Error for SendFailed {}

/// What a send has handed the connection and when, and what it holds until it ends.
struct Clock<T> {
    /// When the send began.
    start: Instant,
    /// When the connection last took bytes, or `start` before it took any.
    last: Instant,
    /// The bytes handed to the connection so far.
    bytes: u64,
    /// The send floor the send must average once [`SEND_SECS`] have passed, in KiB a second.
    floor_kib: u32,
    /// The slot, freed when the send ends or fails.
    slot: Option<SlotGuard>,
    /// What is left to send, dropped when the send fails so a client that stopped reading holds
    /// neither the bytes nor the open file.
    payload: Option<T>,
    /// Whether a limit passed, so the rest was dropped and the slot freed.
    failed: bool,
    /// Whether the last byte went out, after which no limit applies.
    finished: bool,
}

impl<T> Clock<T> {
    /// Returns how long the send may run at `bytes` before the average drops under the send
    /// floor.
    fn pace_allowance(&self) -> Duration {
        let floor_bytes = u128::from(self.floor_kib.max(1)) * 1024;
        let millis = u128::from(self.bytes) * 1000 / floor_bytes;
        Duration::from_millis(u64::try_from(millis).unwrap_or(u64::MAX))
    }

    /// Fails the send and frees its slot when a limit passed by `now`.
    fn expire(&mut self, now: Instant) {
        if self.finished {
            return;
        }
        let stalled = now.saturating_duration_since(self.last) >= Duration::from_secs(SEND_SECS);
        let elapsed = now.saturating_duration_since(self.start);
        let slow = elapsed >= Duration::from_secs(SEND_SECS) && elapsed > self.pace_allowance();
        if stalled || slow {
            self.failed = true;
            self.slot = None;
            self.payload = None;
        }
    }

    /// Returns the next moment either limit could fail the send, given the bytes taken so far.
    fn next_check(&self) -> Instant {
        let stall = self.last + Duration::from_secs(SEND_SECS);
        let slow = self.start
            + Duration::from_secs(SEND_SECS).max(self.pace_allowance() + Duration::from_millis(1));
        stall.min(slow)
    }
}

/// The clock of one send and the task that fails it, which frees the slot without a poll when the
/// client stops reading.
///
/// A send fails when the connection takes no bytes for [`SEND_SECS`], or when, once [`SEND_SECS`]
/// have passed since its start, it has averaged under the send floor.
pub(crate) struct Pace<T> {
    /// The state shared with the watcher task.
    clock: Arc<Mutex<Clock<T>>>,
    /// Dropped when the send ends, which ends the watcher task.
    _ended: oneshot::Sender<()>,
}

impl<T> Pace<T>
where
    T: Send + 'static,
{
    /// Starts the clock of a send of `payload` that holds `slot`, if any, and the task that
    /// watches it. The send must average `floor_kib` KiB a second once [`SEND_SECS`] have passed.
    pub(crate) fn start(slot: Option<SlotGuard>, payload: T, floor_kib: u32) -> Self {
        let now = Instant::now();
        let clock = Arc::new(Mutex::new(Clock {
            start: now,
            last: now,
            bytes: 0,
            floor_kib,
            slot,
            payload: Some(payload),
            failed: false,
            finished: false,
        }));
        let (ended, over) = oneshot::channel();
        tokio::spawn(Self::watch(Arc::downgrade(&clock), over));
        Self {
            clock,
            _ended: ended,
        }
    }

    /// Wakes at each moment a limit could fail the send, and fails it when one has, until the send
    /// ends or fails.
    async fn watch(clock: Weak<Mutex<Clock<T>>>, mut over: oneshot::Receiver<()>) {
        loop {
            let Some(shared) = clock.upgrade() else {
                return;
            };
            let wake = {
                let clock = lock(&shared);
                if clock.failed || clock.finished {
                    return;
                }
                clock.next_check()
            };
            drop(shared);
            tokio::select! {
                _ = &mut over => return,
                () = tokio::time::sleep_until(wake) => {}
            }
            let Some(shared) = clock.upgrade() else {
                return;
            };
            lock(&shared).expire(Instant::now());
        }
    }

    /// Runs `step` on the payload, outside the lock the watcher takes, and returns what it
    /// returns. Returns the error once a limit passed, which has freed the slot and dropped the
    /// payload.
    pub(crate) fn run<R>(&self, step: impl FnOnce(&mut T) -> R) -> Result<R, SendFailed> {
        let mut payload = {
            let mut clock = lock(&self.clock);
            clock.expire(Instant::now());
            let floor_kib = clock.floor_kib;
            clock
                .payload
                .take()
                .ok_or(SendFailed::TimedOut { floor_kib })?
        };
        let out = step(&mut payload);
        let mut clock = lock(&self.clock);
        if !clock.failed {
            clock.payload = Some(payload);
        }
        Ok(out)
    }

    /// Returns what `read` makes of the payload, or [`None`] once a limit dropped it.
    pub(crate) fn peek<R>(&self, read: impl FnOnce(&T) -> R) -> Option<R> {
        lock(&self.clock).payload.as_ref().map(read)
    }

    /// Records that the connection took `bytes` now.
    pub(crate) fn took(&self, bytes: usize) {
        let mut clock = lock(&self.clock);
        clock.bytes += bytes as u64;
        clock.last = Instant::now();
    }

    /// Frees the slot and ends the limits, once the last byte went out.
    pub(crate) fn finish(&self) {
        let mut clock = lock(&self.clock);
        clock.slot = None;
        clock.finished = true;
    }
}

/// Where a slotted response's body stands.
enum Sending {
    /// The bytes not yet handed to the connection.
    Data(Bytes),
    /// A file still to send.
    File {
        /// The file, read from where the last chunk ended.
        file: tokio::fs::File,
        /// The bytes of the file not yet handed to the connection.
        left: u64,
    },
    /// Every byte went out, or the send failed.
    Done,
}

/// A response body that holds its slot until the last byte goes out or the send stalls or
/// crawls, as [`SEND_SECS`] and the admin's send floor describe.
///
/// It hands the connection copies of at most [`CHUNK_BYTES`], so once the send fails and the
/// body is dropped, a client that stopped reading holds no more than the connection's buffer.
pub(crate) struct SlotBody {
    /// The bytes left to send, the clock and the slot, shared with the task that ends a slow send.
    pace: Pace<Sending>,
    /// Whether the failure of the send went out.
    failed: bool,
}

impl SlotBody {
    /// Returns the body that sends `data` while it holds `slot`, and starts the clock that ends
    /// a stalled or crawling send.
    pub(crate) fn wrap(data: Bytes, slot: SlotGuard) -> Body {
        let floor_kib = slot.floor_kib();
        Body::new(Self {
            pace: Pace::start(Some(slot), Sending::Data(data), floor_kib),
            failed: false,
        })
    }

    /// Returns the body that sends the `len` bytes of `file` from where it stands while it holds
    /// `slot`, and starts the clock that ends a stalled or crawling send. The file is read a
    /// chunk at a time as the connection takes them.
    pub(crate) fn stream(file: tokio::fs::File, len: u64, slot: SlotGuard) -> Body {
        let floor_kib = slot.floor_kib();
        Body::new(Self {
            pace: Pace::start(Some(slot), Sending::File { file, left: len }, floor_kib),
            failed: false,
        })
    }

    /// Hands the connection the next chunk of `sending`, and tells `pace` what went out.
    fn next_frame(
        sending: &mut Sending,
        pace: &Pace<Sending>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, SendFailed>>> {
        let frame = match sending {
            Sending::Data(rest) => {
                let chunk = Bytes::copy_from_slice(&rest.split_to(rest.len().min(CHUNK_BYTES)));
                pace.took(chunk.len());
                if rest.is_empty() {
                    *sending = Sending::Done;
                    pace.finish();
                }
                Some(Ok(Frame::data(chunk)))
            }
            Sending::File { left: 0, .. } => {
                *sending = Sending::Done;
                pace.finish();
                None
            }
            Sending::File { file, left } => {
                let mut chunk =
                    vec![0; CHUNK_BYTES.min(usize::try_from(*left).unwrap_or(CHUNK_BYTES))];
                let mut buf = ReadBuf::new(&mut chunk);
                match Pin::new(file).poll_read(cx, &mut buf) {
                    Poll::Pending => return Poll::Pending,
                    Poll::Ready(Ok(())) if !buf.filled().is_empty() => {
                        let read = buf.filled().len();
                        *left -= read as u64;
                        chunk.truncate(read);
                        pace.took(read);
                        if *left == 0 {
                            *sending = Sending::Done;
                            pace.finish();
                        }
                        Some(Ok(Frame::data(Bytes::from(chunk))))
                    }
                    Poll::Ready(_) => {
                        *sending = Sending::Done;
                        pace.finish();
                        Some(Err(SendFailed::Unreadable))
                    }
                }
            }
            Sending::Done => None,
        };
        Poll::Ready(frame)
    }
}

impl HttpBody for SlotBody {
    type Data = Bytes;
    type Error = SendFailed;

    fn poll_frame(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, SendFailed>>> {
        let this = self.get_mut();
        if this.failed {
            return Poll::Ready(None);
        }
        let pace = &this.pace;
        match pace.run(|sending| Self::next_frame(sending, pace, cx)) {
            Ok(frame) => frame,
            Err(failed) => {
                this.failed = true;
                Poll::Ready(Some(Err(failed)))
            }
        }
    }

    fn is_end_stream(&self) -> bool {
        self.failed
            || self
                .pace
                .peek(|sending| matches!(sending, Sending::Done))
                .unwrap_or(false)
    }

    fn size_hint(&self) -> SizeHint {
        let left = self.pace.peek(|sending| match sending {
            Sending::Data(rest) => rest.len() as u64,
            Sending::File { left, .. } => *left,
            Sending::Done => 0,
        });
        SizeHint::with_exact(left.unwrap_or(0))
    }
}

/// Locks `state`, taking it over from a holder that panicked.
fn lock<T>(state: &Mutex<T>) -> MutexGuard<'_, T> {
    state.lock().unwrap_or_else(PoisonError::into_inner)
}
