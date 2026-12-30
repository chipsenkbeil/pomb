use std::io::Read;
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

const EXIT_LIMIT: Duration = Duration::from_secs(60);

/// Kills and reaps the child when dropped, so a start that serves on leaves none running.
struct Guard(Child);

impl Drop for Guard {
    fn drop(&mut self) {
        self.0.kill().ok();
        self.0.wait().ok();
    }
}

/// What a refused start left behind.
struct Refusal {
    status: ExitStatus,
    stdout: String,
    stderr: String,
}

/// Reads a pipe to its end on a thread and hands back the receiving side of its text.
fn drain(mut pipe: impl Read + Send + 'static) -> mpsc::Receiver<String> {
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        let mut text = String::new();
        pipe.read_to_string(&mut text).ok();
        sender.send(text).ok();
    });
    receiver
}

/// Starts the binary with the AI URL given by flag or environment and waits for it to exit.
fn start_with(flag: Option<&str>, env: Option<&str>, database: &Path) -> Refusal {
    // Build the command with every variable that could change the refusal removed
    let mut command = Command::new(env!("CARGO_BIN_EXE_pomb"));
    command
        .args(["serve", "--host", "127.0.0.1", "--port", "0"])
        .arg("--database-path")
        .arg(database)
        .env_remove("POMB_AUTH")
        .env_remove("POMB_MODE")
        .env_remove("POMB_PUBLIC_URL")
        .env_remove("POMB_TRUST_PROXY")
        .env_remove("POMB_AI_URL")
        .env_remove("HOST")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    // Give the bad URL by flag or by environment
    if let Some(url) = flag {
        command.args(["--ai-url", url]);
    }
    if let Some(url) = env {
        command.env("POMB_AI_URL", url);
    }

    // Start the child and read both of its pipes on threads
    let mut child = command.spawn().expect("spawn pomb");
    let stdout = drain(child.stdout.take().expect("child stdout"));
    let stderr = drain(child.stderr.take().expect("child stderr"));
    let mut guard = Guard(child);

    // Both pipes close only when the process exits, so a start that serves on times out here
    let stderr = stderr
        .recv_timeout(EXIT_LIMIT)
        .expect("pomb exited in time");
    let stdout = stdout
        .recv_timeout(EXIT_LIMIT)
        .expect("pomb closed stdout in time");
    let status = guard.0.wait().expect("wait for pomb");
    Refusal {
        status,
        stdout,
        stderr,
    }
}

/// Asserts the refusal of one bad URL: exit 1, the sentence, no listening line and no database.
fn assert_refused(refusal: &Refusal, sentence: &str, database: &Path) {
    assert_eq!(refusal.status.code(), Some(1), "{}", refusal.stderr);
    assert!(
        refusal.stderr.contains(sentence),
        "wanted {sentence:?} in {:?}",
        refusal.stderr
    );
    assert!(
        !refusal.stdout.contains("listening"),
        "{:?}",
        refusal.stdout
    );
    assert!(!database.exists(), "the refused start created the database");
}

const CASES: [(&str, &str); 5] = [
    (
        "ftp://gpu.example/v1",
        "The AI URL in --ai-url or POMB_AI_URL must start with http:// or https://.",
    ),
    (
        "http://",
        "The AI URL in --ai-url or POMB_AI_URL has no host.",
    ),
    (
        "http://user:secret@gpu.example/v1",
        "The AI URL in --ai-url or POMB_AI_URL must not contain user information.",
    ),
    (
        "http://gpu.example/v1?key=1",
        "The AI URL in --ai-url or POMB_AI_URL must not have a query.",
    ),
    (
        "http://gpu.example:99999/v1",
        "The AI URL in --ai-url or POMB_AI_URL is not a valid URL.",
    ),
];

#[test]
fn bad_ai_url_flag_should_exit_1_with_the_sentence_of_its_problem() {
    for (url, sentence) in CASES {
        // Start with the bad URL as the flag and nothing in the environment
        let dir = tempfile::tempdir().expect("tempdir");
        let database = dir.path().join("pomb.redb");
        let refusal = start_with(Some(url), None, &database);

        // The start is refused with the sentence of its problem
        assert_refused(&refusal, sentence, &database);
    }
}

#[test]
fn bad_ai_url_in_the_environment_should_exit_1_with_the_same_sentence() {
    // Start with the bad URL only in the environment
    let dir = tempfile::tempdir().expect("tempdir");
    let database = dir.path().join("pomb.redb");
    let (url, sentence) = CASES[0];
    let refusal = start_with(None, Some(url), &database);

    // The start is refused with the same sentence
    assert_refused(&refusal, sentence, &database);
}
