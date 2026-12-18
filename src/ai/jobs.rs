use std::collections::{HashMap, VecDeque};
use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use chrono::Utc;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

/// Shortest wait between the end of one review of a card and the start of the next.
pub const CARD_COOLDOWN: Duration = Duration::from_secs(30);

/// Span of time over which an account's reviews are counted.
const HOUR: Duration = Duration::from_secs(3600);

/// Most reviews one account starts in an hour.
pub const REVIEWS_PER_HOUR: usize = 30;

/// Where a live review stands.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Phase {
    /// Waiting for the GPU to be free of another model.
    WaitingForGpu,
    /// Waiting for the model to answer.
    Generating,
}

/// Why a review may not start now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Turned {
    /// When a review already runs on the instance, for the card and in the phase given.
    Running {
        /// The card the live review reads.
        card: String,
        /// Where the live review stands.
        phase: Phase,
    },
    /// When the card's last review ended less than [`CARD_COOLDOWN`] ago.
    Cooldown,
    /// When the account already started [`REVIEWS_PER_HOUR`] reviews in the last hour.
    Hourly,
}

impl fmt::Display for Turned {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Running { .. } => f.write_str("a review already runs"),
            Self::Cooldown => f.write_str("the card was reviewed a moment ago"),
            Self::Hourly => f.write_str("the account reached its hourly limit"),
        }
    }
}

impl std::error::Error for Turned {}

/// The review that runs now.
#[derive(Clone, Debug)]
struct Live {
    /// The id of the card it reads.
    card: String,
    /// Where it stands.
    phase: Phase,
    /// Whether it answers a chat message, which a review is not.
    chat: bool,
}

/// Why the newest review failed, and when.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failure {
    /// The reason, as the failure comment gives it.
    pub reason: String,
    /// Unix seconds at which the review failed.
    pub at: i64,
}

/// What the limits remember.
#[derive(Debug, Default)]
struct Book {
    /// The review that runs now, if any.
    live: Option<Live>,
    /// The newest failure since the server started, if any.
    failure: Option<Failure>,
    /// When the last review of each card ended.
    ended: HashMap<String, Instant>,
    /// When each account started its reviews of the last hour.
    started: HashMap<String, VecDeque<Instant>>,
}

/// The one-at-a-time rule and the limits of the AI review jobs, kept in memory.
///
/// The endpoint serves one big model at a time, so only one review runs on the instance. A restart
/// forgets every limit.
#[derive(Clone, Debug)]
pub struct AiJobs {
    /// The one permit a running review holds.
    gate: Arc<Semaphore>,
    /// The live review and the times the limits count.
    book: Arc<Mutex<Book>>,
}

impl Default for AiJobs {
    fn default() -> Self {
        Self::new()
    }
}

impl AiJobs {
    /// Returns the limits of an instance that has run no review.
    #[must_use]
    pub fn new() -> Self {
        Self {
            gate: Arc::new(Semaphore::new(1)),
            book: Arc::default(),
        }
    }

    /// Locks the book, whether or not a panic poisoned it.
    fn book(&self) -> MutexGuard<'_, Book> {
        self.book.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Returns where the live review of `card` stands, or none when no review of it runs.
    #[must_use]
    pub fn phase_of(&self, card: &str) -> Option<Phase> {
        self.book()
            .live
            .as_ref()
            .filter(|live| live.card == card)
            .map(|live| live.phase)
    }

    /// Returns whether the live job on `card` answers a chat message.
    #[must_use]
    pub fn chat_live(&self, card: &str) -> bool {
        self.book()
            .live
            .as_ref()
            .is_some_and(|live| live.card == card && live.chat)
    }

    /// Returns the card the live review reads and where it stands, or none when no review runs.
    #[must_use]
    pub fn live(&self) -> Option<(String, Phase)> {
        self.book()
            .live
            .as_ref()
            .map(|live| (live.card.clone(), live.phase))
    }

    /// Returns how many reviews `account` started in the last hour.
    #[must_use]
    pub fn used_this_hour(&self, account: &str) -> usize {
        let now = Instant::now();
        self.book().started.get(account).map_or(0, |starts| {
            starts
                .iter()
                .filter(|start| now.duration_since(**start) < HOUR)
                .count()
        })
    }

    /// Returns the newest failure since the server started, or none when no review failed.
    #[must_use]
    pub fn last_failure(&self) -> Option<Failure> {
        self.book().failure.clone()
    }

    /// Starts a review of `card` for `account`, and returns the slot that holds it.
    ///
    /// # Errors
    ///
    /// Returns why the review may not start: another review runs, the card's last review ended
    /// less than [`CARD_COOLDOWN`] ago, or the account started [`REVIEWS_PER_HOUR`] in the last
    /// hour. A refusal counts against nothing.
    pub fn start(&self, account: &str, card: &str) -> Result<JobSlot, Turned> {
        self.start_at(account, card, Instant::now())
    }

    /// Starts a review as [`AiJobs::start`] does, with the limits counted at `now`.
    fn start_at(&self, account: &str, card: &str, now: Instant) -> Result<JobSlot, Turned> {
        let mut guard = self.book();
        let book = &mut *guard;

        // Refuse while a review runs, naming it
        let Ok(permit) = Arc::clone(&self.gate).try_acquire_owned() else {
            let (card, phase) = book.live.as_ref().map_or_else(
                || (card.to_string(), Phase::WaitingForGpu),
                |live| (live.card.clone(), live.phase),
            );
            return Err(Turned::Running { card, phase });
        };

        // Forget what no limit counts any more
        book.ended
            .retain(|_, ended| now.duration_since(*ended) < CARD_COOLDOWN);
        let starts = book.started.entry(account.to_string()).or_default();
        while starts
            .front()
            .is_some_and(|start| now.duration_since(*start) >= HOUR)
        {
            starts.pop_front();
        }

        // Refuse a card reviewed a moment ago and an account at its hourly cap
        if book.ended.contains_key(card) {
            return Err(Turned::Cooldown);
        }
        if starts.len() >= REVIEWS_PER_HOUR {
            return Err(Turned::Hourly);
        }

        // Record the review as live
        starts.push_back(now);
        book.live = Some(Live {
            card: card.to_string(),
            phase: Phase::WaitingForGpu,
            chat: false,
        });
        Ok(JobSlot {
            jobs: self.clone(),
            account: account.to_string(),
            card: card.to_string(),
            begun: false,
            permit: Some(permit),
        })
    }
}

/// A review that holds the one place for reviews, which it gives back when dropped.
#[derive(Debug)]
#[must_use]
pub struct JobSlot {
    /// The limits the review belongs to.
    jobs: AiJobs,
    /// The id of the account that asked.
    account: String,
    /// The id of the card the review reads.
    card: String,
    /// Whether the review began, which makes its end count against the limits.
    begun: bool,
    /// The permit that keeps any other review from starting, held until the slot drops.
    permit: Option<OwnedSemaphorePermit>,
}

impl JobSlot {
    /// Records that the review began, so its end starts the cooldown and keeps the hourly count.
    pub fn begin(&mut self) {
        self.begun = true;
    }

    /// Records that the review failed for `reason`, as the newest failure.
    pub fn fail(&self, reason: &str) {
        self.jobs.book().failure = Some(Failure {
            reason: reason.to_string(),
            at: Utc::now().timestamp(),
        });
    }

    /// Records that the job answers a chat message and is no review.
    pub fn mark_chat(&self) {
        if let Some(live) = self.jobs.book().live.as_mut() {
            live.chat = true;
        }
    }

    /// Records that the review reached `phase`.
    pub fn enter(&self, phase: Phase) {
        if let Some(live) = self.jobs.book().live.as_mut() {
            live.phase = phase;
        }
    }
}

impl JobSlot {
    /// Ends the review at `now` and gives its place back.
    fn close(&mut self, now: Instant) {
        let mut book = self.jobs.book();
        book.live = None;
        if self.begun {
            book.ended.insert(self.card.clone(), now);
        } else if let Some(starts) = book.started.get_mut(&self.account) {
            starts.pop_back();
        }
        self.permit.take();
    }
}

impl Drop for JobSlot {
    fn drop(&mut self) {
        if self.permit.is_some() {
            self.close(Instant::now());
        }
    }
}

#[cfg(test)]
mod tests;
