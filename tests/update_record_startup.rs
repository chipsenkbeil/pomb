use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;
use std::{fs, thread};

const LISTENING_LINE: &str = "Pomb is listening on http://127.0.0.1:";

const START_LIMIT: Duration = Duration::from_secs(60);

const IO_LIMIT: Duration = Duration::from_secs(30);

/// Kills and reaps the server when dropped, so a failed assertion leaves none running.
struct Server(Child);

impl Drop for Server {
    fn drop(&mut self) {
        self.0.kill().ok();
        self.0.wait().ok();
    }
}

/// Reads stdout lines until the listening line and returns its port.
fn read_port(stdout: impl Read + Send + 'static) -> Option<u16> {
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if let Some(rest) = line.strip_prefix(LISTENING_LINE) {
                let port = rest.split_whitespace().next().and_then(|p| p.parse().ok());
                sender.send(port).ok();
                return;
            }
        }
    });
    receiver.recv_timeout(START_LIMIT).ok().flatten()
}

#[test]
fn pomb_update_record_should_set_last_update_in_the_version_answer() {
    // Write a record that says ok for v1.2.3
    let dir = tempfile::tempdir().expect("tempdir");
    let record = dir.path().join("update-record");
    fs::write(&record, "2026-12-20T01:02:03Z ok: v1.2.3\n").expect("write record");

    // Start the server with only the variable naming the record
    let mut child = Command::new(env!("CARGO_BIN_EXE_pomb"))
        .args(["serve", "--host", "127.0.0.1", "--port", "0"])
        .arg("--database-path")
        .arg(dir.path().join("pomb.redb"))
        .env("POMB_UPDATE_RECORD", &record)
        .env_remove("POMB_AUTH")
        .env_remove("POMB_MODE")
        .env_remove("POMB_PUBLIC_URL")
        .env_remove("POMB_TRUST_PROXY")
        .env_remove("POMB_AI_URL")
        .env_remove("HOST")
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn pomb");
    let stdout = child.stdout.take().expect("child stdout");
    let _server = Server(child);

    // Wait for the listening line
    let port = read_port(stdout).expect("pomb printed its listening line in time");

    // Ask for the version answer
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect");
    stream
        .set_read_timeout(Some(IO_LIMIT))
        .expect("read timeout");
    stream
        .write_all(b"GET /api/v1/version HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n")
        .expect("write request");
    let mut response = String::new();
    stream.read_to_string(&mut response).expect("read response");

    // The answer reports the record
    assert!(response.starts_with("HTTP/1.1 200"), "{response}");
    let body = response.split_once("\r\n\r\n").expect("header end").1;
    let answer: serde_json::Value = serde_json::from_str(body).expect("json body");
    assert_eq!(
        answer["last_update"],
        serde_json::json!({"status": "ok", "id": "v1.2.3"}),
        "{answer}"
    );
}
