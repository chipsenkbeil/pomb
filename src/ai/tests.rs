use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Mutex;

use super::*;

const REVIEW_REPLY: &str = r#"{"choices":[{"finish_reason":"stop","index":0,"message":{"role":"assistant","content":"```json\n{\n  \"brief\": \"The task requires replacing task IDs in template comments with principles.\",\n  \"actions\": [\n    {\n      \"move\": {\n        \"column_id\": \"col-ready\",\n        \"reason\": \"The task is clearly defined with a specific scope.\"\n      }\n    },\n    {\n      \"add_outcome\": {\n        \"text\": \"All task IDs in template comments have been replaced with principles.\",\n        \"reason\": \"Confirms the change the card describes.\"\n      }\n    }\n  ]\n}\n```","reasoning_content":"1. Analyze the request. 2. Draft the JSON."}}],"model":"review-model","usage":{"completion_tokens":1238,"prompt_tokens":634,"total_tokens":1872}}"#;

pub(crate) const FAST_REPLY: &str = r#"{"choices":[{"finish_reason":"stop","index":0,"message":{"role":"assistant","content":"{\"brief\": \"Propose to remove task id references from template comments.\", \"actions\": [{\"note\": {\"text\": \"Remove task id references from template comments.\", \"reason\": \"Task ids in comments rot when cards move.\"}}]}"}}],"model":"fast-model","usage":{"completion_tokens":84,"prompt_tokens":641,"total_tokens":725}}"#;

const REASONING_ONLY_REPLY: &str = r#"{"choices":[{"finish_reason":"length","index":0,"message":{"role":"assistant","content":"","reasoning_content":"The card asks for a move to ready, so the answer is"}}],"model":"review-model","usage":{"completion_tokens":12000,"prompt_tokens":634,"total_tokens":12634}}"#;

const MALFORMED_OBJECT: &str = r#"{"brief": "The card proposes a prompt builder.", "actions": [{"add_outcome": {"text": "A new module with build_prompt", "reason": "Pure prompt building"}, {"add_outcome": {"text": "Docs", "reason": "Documenting the module"}}]}"#;

const RUNNING_BUSY: &str = r#"{"running":[{"model":"qwen3-coder-30b","state":"ready"}]}"#;

const RUNNING_FREE: &str = r#"{"running":[{"model":"granite-4.0-h-tiny","state":"ready"}]}"#;

const BUSY_MODEL: &str = "qwen3-coder-30b";

const WAIT_BOUND: Duration = Duration::from_secs(30);

const WAIT_POLL: Duration = Duration::from_millis(20);

const BUSY_BOUND: Duration = Duration::from_secs(1);

const BUSY_POLL: Duration = Duration::from_millis(100);

const STALL_TOTAL: Duration = Duration::from_millis(300);

const STALL_BOUND: Duration = Duration::from_millis(500);

const STALL_SLACK: Duration = Duration::from_secs(2);

const ROOMY_TOTAL: Duration = Duration::from_secs(10);

const TINY_CAP_BYTES: u64 = 1024;

const BIG_REPLY_BYTES: usize = 10_240;

#[derive(Clone)]
pub(crate) enum Answer {
    Json(u16, &'static str),
    Redirect(String),
    Stall,
    Big(usize),
}

#[derive(Clone, Debug)]
pub(crate) struct Seen {
    line: String,
    body: String,
}

pub(crate) struct Endpoint {
    port: u16,
    seen: Arc<Mutex<Vec<Seen>>>,
}

impl Endpoint {
    pub(crate) fn start(script: Vec<Answer>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let shared = seen.clone();
        thread::spawn(move || {
            for (index, stream) in listener.incoming().flatten().enumerate() {
                let request = read_request(&stream);
                shared.lock().expect("lock").push(request);
                let answer = script
                    .get(index)
                    .or(script.last())
                    .cloned()
                    .unwrap_or(Answer::Json(200, "{}"));
                thread::spawn(move || answer.send(stream));
            }
        });
        Self { port, seen }
    }

    #[must_use]
    fn base(&self) -> String {
        format!("http://127.0.0.1:{}/v1", self.port)
    }

    #[must_use]
    pub(crate) fn requests(&self) -> Vec<Seen> {
        self.seen.lock().expect("lock").clone()
    }

    #[must_use]
    pub(crate) fn client(&self, busy: &[&str], limits: Limits) -> AiClient {
        let busy: Vec<String> = busy.iter().map(ToString::to_string).collect();
        AiClient::new(&self.base(), "review", &busy, limits).expect("client")
    }
}

impl Answer {
    fn send(self, mut stream: TcpStream) {
        let text = match self {
            Self::Json(status, body) => format!(
                "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            ),
            Self::Redirect(to) => format!(
                "HTTP/1.1 302 Found\r\nLocation: {to}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            ),
            Self::Stall => {
                let head =
                    "HTTP/1.1 200 OK\r\nContent-Length: 100000\r\nConnection: close\r\n\r\nx";
                if stream.write_all(head.as_bytes()).is_ok() {
                    let mut sink = [0u8; 16];
                    while stream.read(&mut sink).is_ok_and(|read| read > 0) {}
                }
                return;
            }
            Self::Big(total) => {
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {total}\r\nConnection: close\r\n\r\n"
                );
                if stream.write_all(head.as_bytes()).is_err() {
                    return;
                }
                let chunk = [b'x'; 1024];
                let mut sent = 0;
                while sent < total {
                    let size = chunk.len().min(total - sent);
                    if stream.write_all(&chunk[..size]).is_err() {
                        return;
                    }
                    sent += size;
                }
                return;
            }
        };
        let _ = stream.write_all(text.as_bytes());
    }
}

#[must_use]
fn read_request(mut stream: &TcpStream) -> Seen {
    // Read until the head ends
    let mut raw = Vec::new();
    let mut chunk = [0u8; 1024];
    let head_end = loop {
        if let Some(at) = raw.windows(4).position(|window| window == b"\r\n\r\n") {
            break at + 4;
        }
        match stream.read(&mut chunk) {
            Ok(read) if read > 0 => raw.extend_from_slice(&chunk[..read]),
            _ => {
                return Seen {
                    line: String::new(),
                    body: String::new(),
                };
            }
        }
    };

    // Take the body length the head announces
    let head = String::from_utf8_lossy(&raw[..head_end]).to_string();
    let length: usize = head
        .lines()
        .filter_map(|line| line.split_once(':'))
        .find(|(key, _)| key.eq_ignore_ascii_case("content-length"))
        .and_then(|(_, value)| value.trim().parse().ok())
        .unwrap_or(0);

    // Read the body that follows
    while raw.len() < head_end + length {
        match stream.read(&mut chunk) {
            Ok(read) if read > 0 => raw.extend_from_slice(&chunk[..read]),
            _ => break,
        }
    }
    let end = raw.len().min(head_end + length);
    Seen {
        line: head.lines().next().unwrap_or_default().to_string(),
        body: String::from_utf8_lossy(&raw[head_end..end]).to_string(),
    }
}

#[must_use]
fn question() -> Vec<Message> {
    vec![Message {
        role: Role::User,
        content: "Review this card.".to_string(),
    }]
}

#[test]
fn ai_client_should_return_content_and_never_reasoning_content() {
    let endpoint = Endpoint::start(vec![
        Answer::Json(200, REVIEW_REPLY),
        Answer::Json(200, FAST_REPLY),
        Answer::Json(200, REASONING_ONLY_REPLY),
    ]);
    let client = endpoint.client(&[], Limits::default());

    // A normal reply gives its content, model id and token counts and none of its reasoning
    let reply = client.complete(&question()).expect("reply");
    assert!(reply.content.starts_with("```json\n{"));
    assert!(!reply.content.contains("Analyze"));
    assert_eq!(reply.model, "review-model");
    assert_eq!(reply.prompt_tokens, 634);
    assert_eq!(reply.completion_tokens, 1238);
    let fast = client.complete(&question()).expect("fast reply");
    assert_eq!(fast.model, "fast-model");
    assert_eq!(fast.completion_tokens, 84);

    // The request names the model and the bounds and asks for no tools and no response format
    let requests = endpoint.requests();
    assert_eq!(requests[0].line, "POST /v1/chat/completions HTTP/1.1");
    let sent: Value = serde_json::from_str(&requests[0].body).expect("json");
    assert_eq!(sent["model"], "review");
    assert_eq!(sent["max_tokens"], MAX_TOKENS);
    assert_eq!(sent["temperature"], TEMPERATURE);
    assert_eq!(
        sent["messages"],
        json!([{"role": "user", "content": "Review this card."}])
    );
    assert!(sent.get("tools").is_none());
    assert!(sent.get("response_format").is_none());

    // Empty content beside reasoning fails with a reason and never returns the reasoning
    let failure = client
        .complete(&question())
        .expect_err("empty content fails");
    assert_eq!(failure, AiError::EmptyContent);
    assert_eq!(failure.to_string(), "the reply holds no content");
}

#[test]
fn ai_client_should_refuse_a_redirect() {
    let target = Endpoint::start(vec![Answer::Json(200, REVIEW_REPLY)]);
    let endpoint = Endpoint::start(vec![Answer::Redirect(format!(
        "http://127.0.0.1:{}/v1/chat/completions",
        target.port
    ))]);
    let client = endpoint.client(&[], Limits::default());

    // Refuse the redirect
    let failure = client.complete(&question()).expect_err("redirect refused");
    assert_eq!(failure, AiError::Redirected(302));

    // Follow nothing to the target
    assert_eq!(endpoint.requests().len(), 1);
    assert!(target.requests().is_empty());
}

#[test]
fn ai_client_should_cut_off_a_stalled_or_oversized_reply() {
    let stalled = Endpoint::start(vec![Answer::Stall]);
    let slow = Limits {
        total: STALL_TOTAL,
        ..Limits::default()
    };
    let failure = stalled
        .client(&[], slow)
        .complete(&question())
        .expect_err("stall cut off");
    assert_eq!(failure, AiError::Timeout);

    let oversized = Endpoint::start(vec![Answer::Big(BIG_REPLY_BYTES)]);
    let small = Limits {
        total: ROOMY_TOTAL,
        max_response_bytes: TINY_CAP_BYTES,
        ..Limits::default()
    };
    let failure = oversized
        .client(&[], small)
        .complete(&question())
        .expect_err("big reply cut off");
    assert_eq!(failure, AiError::TooLarge);
    assert_eq!(failure.to_string(), "the reply is larger than the size cap");
}

#[test]
fn ai_client_should_fail_on_a_swap_status_or_a_reply_without_choices() {
    let endpoint = Endpoint::start(vec![
        Answer::Json(503, "{}"),
        Answer::Json(200, r#"{"choices":[]}"#),
        Answer::Json(200, "not json"),
    ]);
    let client = endpoint.client(&[], Limits::default());

    assert_eq!(
        client.complete(&question()).expect_err("503"),
        AiError::Status(503)
    );
    assert_eq!(
        client.complete(&question()).expect_err("no choices"),
        AiError::BadReply
    );
    assert_eq!(
        client.complete(&question()).expect_err("not json"),
        AiError::BadReply
    );
}

#[test]
fn ai_client_should_word_every_failure_as_a_reason_for_a_page() {
    let cases = [
        (AiError::Timeout, "the model did not answer in time"),
        (AiError::TooLarge, "the reply is larger than the size cap"),
        (
            AiError::Redirected(302),
            "the endpoint answered with a redirect (302), which is never followed",
        ),
        (
            AiError::Status(503),
            "the endpoint answered with status 503",
        ),
        (
            AiError::Transport("refused".to_string()),
            "the call failed: refused",
        ),
        (AiError::BadReply, "the reply is not a chat completion"),
        (AiError::EmptyContent, "the reply holds no content"),
        (
            AiError::Busy("big".to_string()),
            "the GPU stayed busy with the model big",
        ),
        (AiError::NoObject, "the content holds no JSON object"),
        (
            AiError::ManyObjects,
            "the content holds more than one JSON object",
        ),
        (
            AiError::BadObject,
            "the content is not exactly one JSON object",
        ),
    ];
    for (error, sentence) in cases {
        assert_eq!(error.to_string(), sentence);
    }
}

#[test]
fn ai_client_should_fail_on_empty_content_or_a_closed_port() {
    let endpoint = Endpoint::start(vec![
        Answer::Json(200, r#"{"choices":[{"message":{"content":null}}]}"#),
        Answer::Json(200, r#"{"choices":[{"message":{"content":" \n "}}]}"#),
    ]);
    let client = endpoint.client(&[], Limits::default());
    assert_eq!(
        client.complete(&question()).expect_err("null content"),
        AiError::EmptyContent
    );
    assert_eq!(
        client.complete(&question()).expect_err("blank content"),
        AiError::EmptyContent
    );

    let closed = TcpListener::bind("127.0.0.1:0").expect("bind");
    let url = format!(
        "http://127.0.0.1:{}/v1",
        closed.local_addr().expect("addr").port()
    );
    drop(closed);
    let down = AiClient::new(&url, "review", &[], Limits::default()).expect("client");
    let failure = down.complete(&question()).expect_err("nothing listens");
    assert!(matches!(failure, AiError::Transport(_)), "{failure}");
}

#[test]
fn ai_client_should_fail_when_running_cannot_be_read() {
    let broken = Endpoint::start(vec![Answer::Json(500, "{}")]);
    let failure = broken
        .client(&[BUSY_MODEL], Limits::default())
        .wait_for_gpu(WAIT_BOUND, WAIT_POLL)
        .expect_err("500 is not free");
    assert_eq!(failure, AiError::Status(500));

    let garbled = Endpoint::start(vec![Answer::Json(200, "not json")]);
    let failure = garbled
        .client(&[BUSY_MODEL], Limits::default())
        .wait_for_gpu(WAIT_BOUND, WAIT_POLL)
        .expect_err("garbled listing");
    assert_eq!(failure, AiError::BadReply);
}

#[test]
fn ai_client_should_wait_while_a_busy_model_is_loaded() {
    let endpoint = Endpoint::start(vec![
        Answer::Json(200, RUNNING_BUSY),
        Answer::Json(200, RUNNING_BUSY),
        Answer::Json(200, RUNNING_FREE),
    ]);
    let client = endpoint.client(&[BUSY_MODEL], Limits::default());

    // Wait until the third poll finds the model gone
    client
        .wait_for_gpu(WAIT_BOUND, WAIT_POLL)
        .expect("free after two polls");

    // Each poll asks the running route
    let lines: Vec<String> = endpoint
        .requests()
        .into_iter()
        .map(|seen| seen.line)
        .collect();
    assert_eq!(lines, vec!["GET /running HTTP/1.1"; 3]);

    // A missing route counts as free, and no busy model named means no call at all
    let missing = Endpoint::start(vec![Answer::Json(404, "")]);
    missing
        .client(&[BUSY_MODEL], Limits::default())
        .wait_for_gpu(WAIT_BOUND, WAIT_POLL)
        .expect("404 is free");
    let unconcerned = Endpoint::start(vec![Answer::Json(200, RUNNING_BUSY)]);
    unconcerned
        .client(&[], Limits::default())
        .wait_for_gpu(WAIT_BOUND, WAIT_POLL)
        .expect("nothing to wait for");
    assert!(unconcerned.requests().is_empty());
}

#[test]
fn ai_client_should_fail_when_the_gpu_stays_busy_past_the_bound() {
    let endpoint = Endpoint::start(vec![Answer::Json(200, RUNNING_BUSY)]);
    let client = endpoint.client(&[BUSY_MODEL], Limits::default());

    // Fail naming the model once the bound passes
    let failure = client
        .wait_for_gpu(BUSY_BOUND, BUSY_POLL)
        .expect_err("busy past the bound");
    assert_eq!(failure, AiError::Busy(BUSY_MODEL.to_string()));
    assert!(failure.to_string().contains(BUSY_MODEL));

    // Poll more than once on the way
    assert!(endpoint.requests().len() > 1);
}

#[test]
fn wait_for_gpu_should_end_within_its_bound_when_a_call_stalls() {
    let endpoint = Endpoint::start(vec![Answer::Json(200, RUNNING_BUSY), Answer::Stall]);
    let roomy = Limits {
        total: ROOMY_TOTAL,
        ..Limits::default()
    };
    let client = endpoint.client(&[BUSY_MODEL], roomy);

    // Cut the stalled second call off at the bound and name the model the first call saw
    let started = Instant::now();
    let failure = client
        .wait_for_gpu(STALL_BOUND, BUSY_POLL)
        .expect_err("busy past the bound");
    assert_eq!(failure, AiError::Busy(BUSY_MODEL.to_string()));

    // Finish well before the stalled call's own timeout
    assert!(started.elapsed() < STALL_BOUND + STALL_SLACK);
    assert_eq!(endpoint.requests().len(), 2);
}

#[test]
fn ai_client_should_not_exist_without_a_url() {
    assert!(
        AiClient::from_config(None, "review", &[])
            .expect("none")
            .is_none()
    );
    assert!(
        AiClient::from_config(Some("  "), "review", &[])
            .expect("blank")
            .is_none()
    );
}

#[test]
fn ai_client_should_refuse_a_url_without_an_http_scheme_and_host() {
    let cases = [
        ("ftp://gpu.example/v1", AiUrlProblem::Scheme),
        ("gpu.example:11434/v1", AiUrlProblem::Scheme),
        ("http://", AiUrlProblem::NoHost),
        ("https:///v1", AiUrlProblem::NoHost),
        ("http://:11434/v1", AiUrlProblem::NoHost),
        ("http://user:secret@gpu.example/v1", AiUrlProblem::Userinfo),
        ("http://gpu.example/v1?key=1", AiUrlProblem::Query),
        ("http://gpu.example:99999/v1", AiUrlProblem::Invalid),
    ];
    for (url, problem) in cases {
        let refused = AiClient::from_config(Some(url), "review", &[]);
        assert_eq!(refused.expect_err(url), problem, "{url}");
    }
}

#[test]
fn ai_client_should_keep_the_base_path_and_report_its_host_and_model() {
    let client = AiClient::from_config(
        Some(" https://gpu.example:11434/v1/ "),
        " review ",
        &[" qwen3-coder-30b ".to_string(), " ".to_string()],
    )
    .expect("valid")
    .expect("client");

    assert_eq!(client.base, "https://gpu.example:11434/v1");
    assert_eq!(client.origin, "https://gpu.example:11434");
    assert_eq!(client.host(), "gpu.example");
    assert_eq!(client.model(), "review");
    assert_eq!(client.busy, vec![BUSY_MODEL.to_string()]);
}

#[test]
fn extract_object_should_take_a_bare_or_fenced_object_of_a_recorded_reply() {
    let fenced: Value = serde_json::from_str(REVIEW_REPLY).expect("fixture");
    let content = fenced["choices"][0]["message"]["content"]
        .as_str()
        .expect("content");
    let bare: Value = serde_json::from_str(FAST_REPLY).expect("fixture");
    let plain = bare["choices"][0]["message"]["content"]
        .as_str()
        .expect("content");

    // Read the object out of the fence and out of the bare text
    let from_fence = extract_object(content).expect("fenced object");
    let from_bare = extract_object(plain).expect("bare object");

    // Keep the actions of each
    assert_eq!(from_fence["actions"].as_array().map(Vec::len), Some(2));
    assert_eq!(from_bare["actions"].as_array().map(Vec::len), Some(1));
}

#[test]
fn extract_object_should_strip_think_blocks_before_reading() {
    // A closed think block is dropped
    let content = "<think>I could answer {\"draft\": 1} but no.</think>\n{\"brief\": \"ok\"}";
    let object = extract_object(content).expect("one object");
    assert_eq!(object["brief"], "ok");

    // An unclosed think block runs to the end
    let unclosed = "{\"brief\": \"ok\"}<think>still thinking {\"draft\": 1}";
    assert_eq!(extract_object(unclosed).expect("one object")["brief"], "ok");

    // Content that is only thought holds no object
    let only_thought = "<think>{\"brief\": \"ok\"}</think>";
    assert_eq!(extract_object(only_thought), Err(AiError::NoObject));
}

#[test]
fn strip_think_should_drop_text_before_a_lone_closing_tag() {
    // The text before a closing tag with no opener is dropped
    assert_eq!(strip_think("reasoning</think>answer"), "answer");

    // A lone closing tag before a later block composes with it
    assert_eq!(strip_think("a</think>b<think>c</think>d"), "bd");
    assert_eq!(strip_think("a</think>b<think>c"), "b");

    // A lone closing tag after a closed block drops what came before it too
    assert_eq!(strip_think("a<think>c</think>b</think>d"), "d");

    // The object that follows the tag is read
    let object =
        extract_object("I think {\"draft\": 1}</think>{\"brief\": \"ok\"}").expect("object");
    assert_eq!(object["brief"], "ok");

    // Text with no closing tag reads as before
    assert_eq!(strip_think("a<think>c</think>b"), "ab");
    assert_eq!(strip_think("plain"), "plain");
}

#[test]
fn extract_object_should_refuse_two_objects() {
    let two = "{\"brief\": \"a\"}\n{\"brief\": \"b\"}";
    assert_eq!(extract_object(two), Err(AiError::ManyObjects));

    let fenced_twice = "```json\n{\"brief\": \"a\"}\n```\n```json\n{\"brief\": \"b\"}\n```";
    assert_eq!(extract_object(fenced_twice), Err(AiError::BadObject));
}

#[test]
fn extract_object_should_refuse_none_or_a_malformed_object() {
    assert_eq!(
        extract_object("I cannot review this."),
        Err(AiError::NoObject)
    );
    assert_eq!(extract_object(""), Err(AiError::NoObject));
    assert_eq!(extract_object(MALFORMED_OBJECT), Err(AiError::BadObject));
    assert_eq!(
        extract_object("[{\"brief\": \"a\"}]"),
        Err(AiError::BadObject)
    );
    assert_eq!(
        extract_object("{\"brief\": \"a\"} and that is all"),
        Err(AiError::BadObject)
    );
}
