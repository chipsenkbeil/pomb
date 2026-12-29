use std::error::Error;
use std::fmt;
use std::pin::Pin;
use std::task::{Context, Poll};

use axum::body::{Body, Bytes, HttpBody};
use http_body::Frame;
use serde::Serialize;

use super::slot::{Pace, SlotGuard};
use crate::archive::Archive;
use crate::db::AccountDb;
use crate::taskjson::TaskArray;

/// Refusal of an export whose head could not be built, whose next piece could not be read, or
/// that the connection stopped taking, by the limits of [`Pace`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ExportFailed(String);

impl fmt::Display for ExportFailed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "the export stopped: {}", self.0)
    }
}

impl Error for ExportFailed {}

/// The content of an export, produced one piece at a time as the connection takes it.
trait Pieces: Send {
    /// Returns the next piece, or [`None`] once every piece is out.
    fn next_piece(&mut self) -> Result<Option<Bytes>, ExportFailed>;
}

/// A body that sends the pieces of an export, holds its slot until the last goes out, and fails
/// by the limits of [`Pace`].
struct Streamed {
    /// Produces each piece as its turn comes, with the clock of the send and the slot the export
    /// holds, shared with the task that frees them when the client stops reading.
    pace: Pace<Box<dyn Pieces>>,
    /// Whether the last piece went out or a piece failed.
    closed: bool,
}

impl Streamed {
    /// Returns the body that sends `pieces` while it holds `slot`, if any, and must average
    /// `floor_kib` KiB a second once its first seconds have passed.
    pub(crate) fn body(
        pieces: impl Pieces + 'static,
        slot: Option<SlotGuard>,
        floor_kib: u32,
    ) -> Body {
        Body::new(Self {
            pace: Pace::start(slot, Box::new(pieces), floor_kib),
            closed: false,
        })
    }

    /// Ends the body and frees its slot.
    fn close(&mut self) {
        self.closed = true;
        self.pace.finish();
    }
}

impl HttpBody for Streamed {
    type Data = Bytes;
    type Error = ExportFailed;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        _: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, ExportFailed>>> {
        if self.closed {
            return Poll::Ready(None);
        }
        let next = match self.pace.run(|pieces| pieces.next_piece()) {
            Ok(next) => next,
            Err(failed) => {
                self.closed = true;
                return Poll::Ready(Some(Err(ExportFailed(failed.to_string()))));
            }
        };
        let frame = match next {
            Ok(Some(piece)) => {
                self.pace.took(piece.len());
                Some(Ok(Frame::data(piece)))
            }
            Ok(None) => {
                self.close();
                None
            }
            Err(error) => {
                self.close();
                Some(Err(error))
            }
        };
        Poll::Ready(frame)
    }

    fn is_end_stream(&self) -> bool {
        self.closed
    }
}

/// A JSON body that ends in an array of tasks, written one task at a time as the connection takes
/// it, so the board is never held whole.
pub(crate) struct TaskStream {
    /// Reads each task as its turn comes.
    account: AccountDb,
    /// The JSON of the head, the tasks and the closing bytes.
    array: TaskArray,
}

impl TaskStream {
    /// Returns the body that sends `head`, serialized with an empty `tasks` array as its last
    /// field, then the tasks `ids` names, read through `account` and skipped once gone. The send
    /// fails by the limits of [`Pace`].
    ///
    /// # Errors
    ///
    /// Returns [`ExportFailed`] when `head` does not serialize to an object that ends in
    /// `"tasks":[]`.
    pub(crate) fn wrap(
        head: &impl Serialize,
        account: AccountDb,
        ids: Vec<String>,
        floor_kib: u32,
    ) -> Result<Body, ExportFailed> {
        let array = TaskArray::new(head, ids).map_err(|error| ExportFailed(error.to_string()))?;
        Ok(Streamed::body(Self { account, array }, None, floor_kib))
    }
}

impl Pieces for TaskStream {
    fn next_piece(&mut self) -> Result<Option<Bytes>, ExportFailed> {
        let Self { account, array } = self;
        array
            .next_piece(|id| {
                let Some(mut row) = account.board_task(id)? else {
                    return Ok(None);
                };
                if let Some(links) = account.list_task_links(id)? {
                    row.links = links;
                }
                Ok(Some(row))
            })
            .map(|piece| piece.map(Bytes::from))
            .map_err(|error| ExportFailed(error.to_string()))
    }
}

/// A board archive, sent as the gzipped chunks it produces.
pub(crate) struct ArchiveStream {
    /// Produces each chunk as its turn comes.
    archive: Archive,
    /// The name of the board, for the line logged when a chunk fails.
    board: String,
    /// The sink for the line logged when a chunk fails.
    log: Box<dyn Fn(&str) + Send>,
}

impl ArchiveStream {
    /// Returns the body that sends `archive` of the board `board` while it holds `slot`, and
    /// prints one line naming the board when a chunk fails. The send fails by the limits of
    /// [`Pace`], which frees the slot with no further poll.
    pub(crate) fn wrap(archive: Archive, board: String, slot: SlotGuard) -> Body {
        let log = Box::new(|line: &str| eprintln!("{line}"));
        let floor_kib = slot.floor_kib();
        Streamed::body(
            Self {
                archive,
                board,
                log,
            },
            Some(slot),
            floor_kib,
        )
    }
}

impl Pieces for ArchiveStream {
    fn next_piece(&mut self) -> Result<Option<Bytes>, ExportFailed> {
        self.archive
            .next_chunk()
            .map(|chunk| chunk.map(Bytes::from))
            .map_err(|error| {
                (self.log)(&format!(
                    "pomb: archive of board {} stopped: {error}",
                    self.board
                ));
                ExportFailed(error.to_string())
            })
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::sync::{Arc, Mutex};

    use super::*;
    use crate::db::Db;
    use crate::models::Actor;

    #[test]
    fn archive_stream_should_log_one_line_naming_the_board_and_the_file_removed_mid_stream() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("pomb.redb");
        let db = Db::connect(path.to_str().expect("utf8 path")).expect("connect");
        let account = db.create_user("chip").expect("user");
        let board = db.create_board(&account, "Work").expect("board");
        let column = db.create_column(&board, "Todo", None).expect("column");
        let task = db
            .create_task(&column, None, "Task", 1, None)
            .expect("task");
        let attachment = db
            .add_attachment(&task, "a.txt", "text/plain", b"bytes", Actor::SYSTEM)
            .expect("attach")
            .expect("task")
            .id;
        let snapshot = db
            .account(&account)
            .board_snapshot(&board)
            .expect("snapshot")
            .expect("owned board");
        let archive = Archive::new(snapshot, chrono::Utc::now()).expect("archive");
        fs::remove_file(db.attachments_dir().join(&attachment)).expect("remove");
        let lines = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&lines);
        let mut stream = ArchiveStream {
            archive,
            board: "Work".to_string(),
            log: Box::new(move |line| sink.lock().expect("lock").push(line.to_string())),
        };

        let error = loop {
            match stream.next_piece() {
                Ok(Some(_)) => {}
                Ok(None) => panic!("an archive that is short a file"),
                Err(error) => break error,
            }
        };

        let lines = lines.lock().expect("lock");
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(lines[0].contains("board Work"), "{}", lines[0]);
        assert!(lines[0].contains(&attachment), "{}", lines[0]);
        assert!(error.to_string().contains(&attachment), "{error}");
    }
}
