use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdout, Command, Output, Stdio};
use std::sync::{Mutex, PoisonError};

use pomb::auth::new_api_token_record;
use pomb::db::Db;
use pomb::models::AuthScope;
use serde_json::Value;

const LISTENING_LINE: &str = "Pomb is listening on http://127.0.0.1:";

/// Serializes child spawns in this file.
// NOTE: macOS has no `pipe2`, so a child spawned in the gap before close-on-exec
//       is set holds another child's stdout pipe open and delays its EOF
static SPAWN: Mutex<()> = Mutex::new(());

/// A running server with one account and one read token.
struct Server {
    child: Child,
    _stdout: BufReader<ChildStdout>,
    _dir: tempfile::TempDir,
    url: String,
    token: String,
}

impl Server {
    fn start() -> Self {
        // A database with an admin and a read token
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("pomb.redb");
        let path = path.to_str().expect("utf8 path");
        let db = Db::connect(path).expect("connect");
        let owner = db.create_user("admin").expect("user");
        let (record, token) = new_api_token_record(&owner, "reader", AuthScope::Read, None);
        db.create_api_token(&record).expect("token");
        drop(db);

        // The server on a free port, spawned one at a time
        let mut child = {
            let _spawning = SPAWN.lock().unwrap_or_else(PoisonError::into_inner);
            Command::new(env!("CARGO_BIN_EXE_pomb"))
                .args(["serve", "--host", "127.0.0.1", "--port", "0"])
                .args(["--database-path", path])
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
                .expect("spawn server")
        };

        // The address the server prints when it listens
        let mut stdout = BufReader::new(child.stdout.take().expect("child stdout"));
        let url = loop {
            let mut line = String::new();
            let read = stdout.read_line(&mut line).expect("read child stdout");
            assert!(read > 0, "pomb exited before it listened");
            if let Some(rest) = line.strip_prefix(LISTENING_LINE) {
                let port = rest.split_whitespace().next().expect("port");
                break format!("http://127.0.0.1:{port}");
            }
        };
        Self {
            child,
            _stdout: stdout,
            _dir: dir,
            url,
            token,
        }
    }

    fn board(&self, token: &str, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_pomb"))
            .arg("board")
            .args(args)
            .env("POMB_URL", &self.url)
            .env("POMB_API_TOKEN", token)
            .env_remove("POMB_BOARD")
            .output()
            .expect("run pomb board")
    }

    fn board_with_stdin(&self, env_token: &str, stdin: &[u8], args: &[&str]) -> Output {
        let mut child = Command::new(env!("CARGO_BIN_EXE_pomb"))
            .arg("board")
            .args(args)
            .env("POMB_URL", &self.url)
            .env("POMB_API_TOKEN", env_token)
            .env_remove("POMB_BOARD")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn pomb board");
        let mut pipe = child.stdin.take().expect("child stdin");
        pipe.write_all(stdin).expect("write stdin");
        drop(pipe);
        child.wait_with_output().expect("run pomb board")
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.child.kill().ok();
        self.child.wait().ok();
    }
}

fn document(output: &Output) -> Value {
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert_eq!(stdout.lines().count(), 1, "{stdout}");
    serde_json::from_str(&stdout).expect("one JSON document")
}

#[test]
fn pomb_board_json_should_print_a_result_as_one_document_and_exit_0() {
    let server = Server::start();
    let output = server.board(&server.token, &["--json", "ls"]);
    assert_eq!(output.stderr, b"", "{output:?}");
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert!(document(&output).is_array(), "{output:?}");
}

#[test]
fn pomb_board_token_stdin_should_sign_in_with_stdin_and_refuse_an_empty_stdin() {
    let server = Server::start();

    // The token on stdin signs in while the variable holds a wrong one
    let line = format!("{}\n", server.token);
    let output = server.board_with_stdin(
        "pomb_not-a-real-token",
        line.as_bytes(),
        &["--token-stdin", "ls", "--json"],
    );
    assert_eq!(output.stderr, b"", "{output:?}");
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert!(document(&output).is_array(), "{output:?}");

    // An empty stdin is refused without falling back to the valid variable
    let output = server.board_with_stdin(&server.token, b"", &["ls", "--token-stdin"]);
    assert_eq!(output.stdout, b"", "{output:?}");
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("stdin is empty"), "{stderr}");
    assert!(!stderr.contains(&server.token), "{stderr}");
}

#[test]
fn pomb_board_json_should_print_a_refusal_with_its_status_and_exit_1() {
    let server = Server::start();
    let output = server.board("pomb_not-a-real-token", &["ls", "--json"]);
    assert_eq!(output.stderr, b"", "{output:?}");
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let object = document(&output);
    assert_eq!(object["status"], 401, "{object}");
    assert_eq!(object["code"], "token_invalid", "{object}");
    assert!(object["message"].is_string(), "{object}");
}

#[test]
fn pomb_board_json_should_print_a_usage_refusal_and_exit_2() {
    let server = Server::start();
    let output = server.board(&server.token, &["--json", "ls", "--column", "Nowhere"]);
    assert_eq!(output.stderr, b"", "{output:?}");
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    let object = document(&output);
    assert_eq!(object["code"], "usage", "{object}");
    assert_eq!(object["status"], Value::Null, "{object}");
    assert!(
        object["message"]
            .as_str()
            .is_some_and(|message| message.contains("unknown column Nowhere")),
        "{object}"
    );
}

#[test]
fn pomb_board_json_should_leave_an_unknown_flag_to_clap() {
    let output = Command::new(env!("CARGO_BIN_EXE_pomb"))
        .args(["board", "--json", "ls", "--nope"])
        .output()
        .expect("run pomb board");
    assert_eq!(output.stdout, b"", "{output:?}");
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("unexpected argument '--nope'"), "{stderr}");
}
