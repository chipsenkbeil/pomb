use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::net::TcpStream;
use std::process::{Child, ChildStdout, Command, ExitStatus, Stdio};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

const LISTENING_LINE: &str = "Pomb is listening on http://127.0.0.1:";

/// The interim reply hyper sends once a handler reads a request that expects it.
const CONTINUE: &[u8] = b"HTTP/1.1 100 Continue\r\n\r\n";

/// `SHUTDOWN_DRAIN` in src/main.rs.
const DRAIN: Duration = Duration::from_secs(10);

/// Serializes child spawns in this file.
// NOTE: macOS has no `pipe2`, so a child spawned in the gap before close-on-exec
//       is set holds another child's stdout pipe open and delays its EOF
static SPAWN: Mutex<()> = Mutex::new(());

/// Spawns `command` while no other test in this file is spawning.
fn spawn(command: &mut Command) -> Child {
    let _spawning = SPAWN.lock().unwrap_or_else(PoisonError::into_inner);
    command.spawn().expect("spawn child")
}

/// Spawns the server on `db_path` with `--port 0` and a piped stdout.
fn spawn_server(db_path: &str) -> Child {
    spawn(
        Command::new(env!("CARGO_BIN_EXE_pomb"))
            .args(["serve", "--host", "127.0.0.1", "--port", "0"])
            .args(["--database-path", db_path])
            .stdout(Stdio::piped())
            .stderr(Stdio::null()),
    )
}

/// Takes the child's piped stdout to read its startup lines.
fn startup_lines(child: &mut Child) -> BufReader<ChildStdout> {
    BufReader::new(child.stdout.take().expect("child stdout"))
}

/// A running server on an OS-assigned port.
struct Server {
    child: Child,
    port: u16,
    stdout: BufReader<ChildStdout>,
}

impl Server {
    /// Start on `db_path` with `--port 0` and read the bound port from the
    /// startup line.
    fn start(db_path: &str) -> Self {
        Self::start_with_lines(db_path).0
    }

    /// Like `start`, and also returns every line read up to the listening line.
    fn start_with_lines(db_path: &str) -> (Self, Vec<String>) {
        let mut child = spawn_server(db_path);
        let stdout = startup_lines(&mut child);
        let mut server = Server {
            child,
            port: 0,
            stdout,
        };
        let seen = server.wait_for_line(LISTENING_LINE);
        let line = seen.last().expect("listening line");
        let rest = line.strip_prefix(LISTENING_LINE).expect("listening line");
        server.port = rest
            .split_whitespace()
            .next()
            .expect("port")
            .parse()
            .expect("numeric port");
        (server, seen)
    }

    /// Reads stdout lines until one starts with `prefix`. Returns every line
    /// read, the matching one last.
    fn wait_for_line(&mut self, prefix: &str) -> Vec<String> {
        let mut seen = Vec::new();
        loop {
            let mut line = String::new();
            let read = self.stdout.read_line(&mut line).expect("read child stdout");
            assert!(read > 0, "pomb exited before printing {prefix:?}");
            let matched = line.starts_with(prefix);
            seen.push(line);
            if matched {
                return seen;
            }
        }
    }

    fn signal(&self, signal: &str) {
        let sent = spawn(Command::new("kill").args([signal, &self.child.id().to_string()]))
            .wait()
            .expect("run kill");
        assert!(sent.success(), "kill {signal} failed");
    }

    /// Send `signal` and wait for exit; returns the status and the rest of
    /// the server's stdout.
    fn signal_and_wait(&mut self, signal: &str, limit: Duration) -> (ExitStatus, String) {
        self.signal(signal);
        self.wait(limit)
    }

    fn wait(&mut self, limit: Duration) -> (ExitStatus, String) {
        let deadline = Instant::now() + limit;
        let status = loop {
            if let Some(status) = self.child.try_wait().expect("poll child") {
                break status;
            }
            if Instant::now() >= deadline {
                self.child.kill().ok();
                panic!("pomb did not exit within {limit:?}");
            }
            std::thread::sleep(Duration::from_millis(50));
        };
        let mut rest = String::new();
        self.stdout.read_to_string(&mut rest).expect("drain stdout");
        (status, rest)
    }
}

#[test]
fn sigterm_should_leave_a_cleanly_closed_database() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("pomb.redb");
    let path = path.to_str().expect("utf8 path");

    let mut server = Server::start(path);
    assert_ne!(server.port, 0);
    let (status, log) = server.signal_and_wait("-TERM", Duration::from_secs(30));
    assert!(status.success(), "SIGTERM exit status: {status}\n{log}");
    assert!(
        redb::ReadOnlyDatabase::open(path).is_ok(),
        "a SIGTERM stop must not leave the file needing repair"
    );
}

#[test]
fn sigkill_should_leave_a_database_needing_repair() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("pomb.redb");
    let path = path.to_str().expect("utf8 path");

    let mut server = Server::start(path);
    server.signal_and_wait("-KILL", Duration::from_secs(30));
    assert!(matches!(
        redb::ReadOnlyDatabase::open(path),
        Err(redb::DatabaseError::RepairAborted)
    ));
}

/// The phase names the opened line lists, in the order they run.
const PHASES: [&str; 15] = [
    "open",
    "upgrade",
    "tables",
    "compact",
    "attachment_dir",
    "legend_default",
    "pomodori_labels",
    "board_colors",
    "main_swimlanes",
    "grouping_dates",
    "orphan_repeats",
    "applying_proposals",
    "seed",
    "legacy_attachments",
    "attachment_files",
];

/// Checks that `lines` hold exactly one opened line, between the opening line and the listening
/// line, and returns its position.
fn opened_position(lines: &[String]) -> usize {
    // Find the one opened line
    let opened: Vec<usize> = (0..lines.len())
        .filter(|&at| lines[at].starts_with("pomb: opened database "))
        .collect();
    assert_eq!(opened.len(), 1, "one opened line in {lines:?}");
    let at = opened[0];

    // Check it sits between the opening line and the listening line
    let opening = lines
        .iter()
        .position(|line| line.starts_with("Pomb is opening the database"))
        .expect("opening line");
    assert!(opening < at, "opened after opening in {lines:?}");
    assert!(at + 1 < lines.len(), "opened before listening in {lines:?}");

    // Check it names every phase in order and avoids the words dev verify matches
    let line = &lines[at];
    assert!(
        !line.contains("schema") && !line.contains("listening"),
        "{line}"
    );
    let (_, phases) = line.split_once("s: ").expect("phases after the total");
    let names: Vec<&str> = phases
        .split(", ")
        .map(|phase| phase.split_whitespace().next().expect("phase name"))
        .collect();
    assert_eq!(names, PHASES, "{line}");
    at
}

#[test]
fn start_should_print_the_seconds_of_each_database_phase() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("pomb.redb");
    let path = path.to_str().expect("utf8 path");

    // Start on a fresh file and kill it
    let (mut first, lines) = Server::start_with_lines(path);
    opened_position(&lines);
    first.signal_and_wait("-KILL", Duration::from_secs(30));

    // Start again on the repaired file
    let (mut second, lines) = Server::start_with_lines(path);
    let at = opened_position(&lines);
    let repaired = lines
        .iter()
        .position(|line| line.contains("was not closed cleanly"))
        .expect("repair line");
    assert!(repaired < at, "opened follows the repair line in {lines:?}");
    second.signal_and_wait("-TERM", Duration::from_secs(30));
}

/// Connect and send `bytes`, leaving the connection open.
fn send(port: u16, bytes: &[u8]) -> TcpStream {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect");
    stream.write_all(bytes).expect("write request");
    stream
}

#[test]
fn shutdown_drain_should_finish_live_requests_and_drop_stalled_ones() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("pomb.redb");
    let path = path.to_str().expect("utf8 path");
    let mut server = Server::start(path);

    let body = r#"{"ceremony":"nobody"}"#;
    let head = |len: usize| {
        format!(
            "POST /api/v1/auth/sign-in HTTP/1.1\r\nHost: 127.0.0.1\r\n\
             Content-Type: application/json\r\nContent-Length: {len}\r\n\r\n"
        )
    };
    let _stalled_body = send(
        server.port,
        format!("{}{}", head(100), &body[..10]).as_bytes(),
    );
    let _stalled_head = send(
        server.port,
        b"POST /api/v1/auth/sign-in HTTP/1.1\r\nHost: 127.0",
    );
    let mut live = send(
        server.port,
        format!("{}{}", head(body.len()), &body[..10]).as_bytes(),
    );

    std::thread::sleep(Duration::from_millis(300));
    live.set_read_timeout(Some(Duration::from_millis(300)))
        .expect("read timeout");
    let early = live.read(&mut [0u8; 1]).map_err(|err| err.kind());
    assert!(
        matches!(early, Err(ErrorKind::WouldBlock | ErrorKind::TimedOut)),
        "the live request must still be waiting for its body: {early:?}"
    );

    let signalled = Instant::now();
    server.signal("-TERM");
    std::thread::sleep(Duration::from_secs(1));
    live.write_all(&body.as_bytes()[10..]).expect("finish body");
    live.set_read_timeout(Some(Duration::from_secs(5)))
        .expect("read timeout");
    let mut status_line = [0u8; 12];
    live.read_exact(&mut status_line)
        .expect("live request gets a response during the drain");
    assert_eq!(&status_line, b"HTTP/1.1 404");

    let (status, log) = server.wait(DRAIN + Duration::from_secs(20));
    let elapsed = signalled.elapsed();
    assert!(status.success(), "exit status: {status}\n{log}");
    assert!(
        elapsed < DRAIN + Duration::from_secs(5),
        "took {elapsed:?} to exit\n{log}"
    );
    assert!(log.contains("Requests still open"), "{log}");
    assert!(
        redb::ReadOnlyDatabase::open(path).is_ok(),
        "the drain deadline must still close the file cleanly"
    );
}

/// A second stop signal drops the requests the drain is waiting on.
#[test]
fn second_signal_should_drop_open_requests_at_once() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("pomb.redb");
    let path = path.to_str().expect("utf8 path");
    let mut server = Server::start(path);

    // Stall a request the server has started reading
    let mut stalled = send(
        server.port,
        b"POST /api/v1/auth/sign-in HTTP/1.1\r\nHost: 127.0.0.1\r\n\
          Content-Type: application/json\r\nContent-Length: 100\r\n\
          Expect: 100-continue\r\n\r\n",
    );
    stalled
        .set_read_timeout(Some(Duration::from_secs(10)))
        .expect("read timeout");
    let mut interim = vec![0u8; CONTINUE.len()];
    stalled
        .read_exact(&mut interim)
        .expect("the server reads the stalled request's body");
    assert_eq!(interim, CONTINUE);

    // Wait until the drain begins
    server.signal("-TERM");
    server.wait_for_line("Pomb is shutting down.");

    // Send the second signal and time the exit
    let second = Instant::now();
    let (status, log) = server.signal_and_wait("-INT", DRAIN + Duration::from_secs(20));
    let elapsed = second.elapsed();
    assert!(status.success(), "exit status: {status}\n{log}");
    assert!(elapsed < Duration::from_secs(1), "took {elapsed:?}\n{log}");
    assert!(log.contains("Second stop signal"), "{log}");
    assert!(
        redb::ReadOnlyDatabase::open(path).is_ok(),
        "a forced stop must still close the file cleanly"
    );
}

/// A SIGTERM that arrives while the database opens still stops the server cleanly.
#[test]
fn sigterm_during_startup_should_leave_a_cleanly_closed_database() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("pomb.redb");
    let path = path.to_str().expect("utf8 path");
    let mut child = spawn_server(path);
    let stdout = startup_lines(&mut child);
    let mut server = Server {
        child,
        port: 0,
        stdout,
    };
    let seen = server.wait_for_line("Pomb is opening the database");
    assert!(
        !seen.iter().any(|line| line.starts_with(LISTENING_LINE)),
        "no startup marker before listening"
    );
    let (status, log) = server.signal_and_wait("-TERM", Duration::from_secs(30));
    assert!(status.success(), "exit status: {status}\n{log}");
    assert!(
        redb::ReadOnlyDatabase::open(path).is_ok(),
        "a stop during startup must not leave the file needing repair"
    );
}

/// A SIGTERM 50 ms after launch never leaves the database needing repair. The process exits 0 once
/// its handlers are installed, which is the first thing `main` does. A signal that lands earlier (a
/// cold or loaded macOS exec can take longer than 50 ms) ends the process before it has touched the
/// database.
#[test]
fn sigterm_50ms_after_launch_should_never_leave_the_database_needing_repair() {
    let mut graceful = 0;
    for round in 0..5 {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("pomb.redb");
        let path = path.to_str().expect("utf8 path");
        let mut child = spawn_server(path);
        let stdout = startup_lines(&mut child);
        let mut server = Server {
            child,
            port: 0,
            stdout,
        };
        std::thread::sleep(Duration::from_millis(50));
        let (status, log) = server.signal_and_wait("-TERM", Duration::from_secs(30));
        if status.success() {
            graceful += 1;
        } else {
            assert!(
                !log.contains("Pomb is opening the database")
                    && !std::path::Path::new(path).exists(),
                "round {round}: {status} after the database was touched\n{log}"
            );
        }
        if std::path::Path::new(path).exists() {
            assert!(
                redb::ReadOnlyDatabase::open(path).is_ok(),
                "round {round}: the file needs repair\n{log}"
            );
        }
    }
    eprintln!("{graceful} of 5 launches had their handlers in place at 50 ms");
}
