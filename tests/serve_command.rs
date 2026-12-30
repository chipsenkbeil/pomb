use std::io::{BufRead, BufReader};
use std::process::{Command, Output, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

/// The longest any child of these tests may run before the test fails.
const BOUND: Duration = Duration::from_secs(30);

/// Runs `command` to its end and returns its output, or kills it and fails once `BOUND` passes.
fn run_bounded(command: &mut Command) -> Output {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn pomb");
    let deadline = Instant::now() + BOUND;
    while child.try_wait().expect("poll pomb").is_none() {
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("pomb was still running after {BOUND:?}");
        }
        thread::sleep(Duration::from_millis(20));
    }
    child.wait_with_output().expect("collect the output")
}

#[test]
fn serve_should_print_the_listening_line_on_a_free_port() {
    // Start the server on port 0 with every setting from its flags
    let dir = tempfile::tempdir().expect("tempdir");
    let mut child = Command::new(env!("CARGO_BIN_EXE_pomb"))
        .args([
            "serve",
            "--host",
            "127.0.0.1",
            "--port",
            "0",
            "--database-path",
        ])
        .arg(dir.path().join("pomb.redb"))
        .env_remove("POMB_AUTH")
        .env_remove("POMB_MODE")
        .env_remove("POMB_PUBLIC_URL")
        .env_remove("HOST")
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn pomb");

    // Read stdout on a thread until the line that names the address, then stop the server
    let stdout = child.stdout.take().expect("stdout");
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        let line = BufReader::new(stdout)
            .lines()
            .map_while(Result::ok)
            .find(|line| line.contains("listening"));
        let _ = sender.send(line);
    });
    let line = receiver.recv_timeout(BOUND);
    let _ = child.kill();
    let _ = child.wait();

    // The line names a real address and not port 0
    let line = line
        .expect("the server printed no line in time")
        .expect("the server never printed a listening line");
    assert!(line.contains("127.0.0.1:"), "{line}");
    assert!(!line.contains("127.0.0.1:0"), "{line}");
}

#[test]
fn bare_pomb_should_print_help_and_exit_2() {
    // Run with no command and no database, so a start would leave a file
    let dir = tempfile::tempdir().expect("tempdir");
    let output = run_bounded(
        Command::new(env!("CARGO_BIN_EXE_pomb"))
            .env("DATABASE_PATH", dir.path().join("pomb.redb"))
            .env("PORT", "0"),
    );

    // Help goes to stderr, nothing starts and no database is made
    assert_eq!(output.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("serve"), "{stderr}");
    assert!(stderr.contains("Usage"), "{stderr}");
    assert_eq!(String::from_utf8_lossy(&output.stdout), "");
    assert!(!dir.path().join("pomb.redb").exists());
}

#[test]
fn bare_pomb_should_exit_2_for_a_server_flag_before_a_command() {
    // Put a server flag where the bare start took it
    let dir = tempfile::tempdir().expect("tempdir");
    let output = run_bounded(
        Command::new(env!("CARGO_BIN_EXE_pomb"))
            .args(["--port", "0", "--database-path"])
            .arg(dir.path().join("pomb.redb")),
    );

    // Clap refuses the flag and nothing starts
    assert_eq!(output.status.code(), Some(2));
    assert_eq!(String::from_utf8_lossy(&output.stdout), "");
    assert!(!dir.path().join("pomb.redb").exists());
}
