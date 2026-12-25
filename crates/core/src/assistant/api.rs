//! One request to the Responses API, streamed.

use super::{Key, Problem, Settings, Usage};
use crate::agent::{Cancel, plain};
use serde_json::Value;
use std::io::{BufRead, BufReader, Read};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

/// Reasoning can be quiet for a while, but not for this long.
const SILENCE: Duration = Duration::from_secs(300);
const RETRIES: u32 = 3;
const LONGEST_WAIT: Duration = Duration::from_secs(60);

/// What a finished response left.
pub struct Reply {
    /// Every output item, unread ones too: the next request must repeat them.
    pub items: Vec<Value>,
    pub usage: Usage,
}

pub enum Heard<'a> {
    Text(&'a str),
    Waiting(Duration, &'a Problem),
}

enum Part {
    Event(Value),
    Failed(Problem, Option<Duration>),
}

/// Sends `body` and waits for the end of the answer. Tries again only if the
/// server refused before it began, so nothing is paid for twice.
pub fn send(settings: &Settings, key: Option<&Key>, body: &Value, cancel: &Cancel, hear: &mut dyn FnMut(Heard)) -> Result<Reply, Problem> {
    let mut tries = 0;
    loop {
        let (problem, wait) = match once(settings, key, body, cancel, hear)? {
            Ok(reply) => return Ok(reply),
            Err(refused) => refused,
        };
        let wait = wait.unwrap_or(Duration::from_secs(1 << tries));
        if tries == RETRIES || wait > LONGEST_WAIT {
            return Err(problem);
        }
        tries += 1;
        hear(Heard::Waiting(wait, &problem));
        let end = Instant::now() + wait;
        while Instant::now() < end {
            if cancel.is_set() {
                return Err(Problem::Cancelled);
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

type Refused = (Problem, Option<Duration>);

/// The inner error is one that may pass if tried again.
fn once(settings: &Settings, key: Option<&Key>, body: &Value, cancel: &Cancel, hear: &mut dyn FnMut(Heard)) -> Result<Result<Reply, Refused>, Problem> {
    let url = format!("{}/responses", settings.address().map_err(|e| Problem::Settings(e.to_string()))?);
    let (tx, rx) = mpsc::channel();
    let (body, thread_key, model, local) = (body.to_string(), key.cloned(), settings.model.clone(), settings.is_local());
    // A read cannot be interrupted, so it happens elsewhere. After a cancel the
    // thread ends with the next byte or the timeout.
    std::thread::spawn(move || transfer(&url, thread_key.as_ref(), &model, local, body, &tx));
    let mut items = Vec::new();
    let mut quiet = Instant::now();
    loop {
        if cancel.is_set() {
            return Err(Problem::Cancelled);
        }
        let event = match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(Part::Event(e)) => e,
            Ok(Part::Failed(p, wait)) if p.passes() => return Ok(Err((p, wait))),
            Ok(Part::Failed(p, _)) => return Err(p),
            Err(RecvTimeoutError::Timeout) if quiet.elapsed() < SILENCE => continue,
            Err(RecvTimeoutError::Timeout) => return Err(Problem::Interrupted("the server went silent".into())),
            Err(RecvTimeoutError::Disconnected) => return Err(Problem::Interrupted("the connection ended early".into())),
        };
        quiet = Instant::now();
        let response = &event["response"];
        let told = |e: &Value| judge(0, e, key, &settings.model);
        match event["type"].as_str().unwrap_or("") {
            "response.output_text.delta" | "response.refusal.delta" => hear(Heard::Text(event["delta"].as_str().unwrap_or(""))),
            "response.output_item.done" => items.push(event["item"].clone()),
            "response.completed" => {
                if items.is_empty() {
                    items = response["output"].as_array().cloned().unwrap_or_default();
                }
                return Ok(Ok(Reply { items, usage: Usage::of(&response["usage"]) }));
            }
            "response.failed" => return Err(told(&response["error"])),
            "response.incomplete" => {
                let why = match response["incomplete_details"]["reason"].as_str() {
                    Some("max_output_tokens") => "it reached the longest allowed length",
                    Some("content_filter") => "the provider's content filter stopped it",
                    _ => "the server gave no reason",
                };
                return Err(Problem::Interrupted(why.into()));
            }
            "error" => return Err(told(if event["error"].is_object() { &event["error"] } else { &event })),
            _ => {}
        }
    }
}

fn transfer(url: &str, key: Option<&Key>, model: &str, local: bool, body: String, tx: &mpsc::Sender<Part>) {
    // Marked deprecated for lacking post-quantum key exchange. The other
    // provider needs a C library and CMake to build on every system.
    #[allow(deprecated)]
    let provider = std::sync::Arc::new(rustls::crypto::ring::default_provider());
    let tls = ureq::tls::TlsConfig::builder().unversioned_rustls_crypto_provider(provider).build();
    let mut config = ureq::Agent::config_builder()
        .tls_config(tls)
        // A redirect could carry the project to a place nobody agreed to.
        .max_redirects(0)
        .http_status_as_error(false)
        .user_agent(concat!("solder/", env!("CARGO_PKG_VERSION")))
        .timeout_connect(Some(Duration::from_secs(20)))
        .timeout_recv_response(Some(SILENCE))
        .timeout_recv_body(Some(Duration::from_secs(1800)));
    if local {
        config = config.proxy(None);
    }
    let agent: ureq::Agent = config.build().into();
    let mut request = agent.post(url).header("Content-Type", "application/json").header("Accept", "text/event-stream");
    if let Some(k) = key {
        request = request.header("Authorization", format!("Bearer {}", k.expose()));
    }
    let answer = match request.send(body) {
        Ok(a) => a,
        Err(e) => return drop(tx.send(Part::Failed(Problem::Offline(clean(&e.to_string(), key)), None))),
    };
    let status = answer.status().as_u16();
    let header = |name: &str| answer.headers().get(name).and_then(|v| v.to_str().ok()).map(str::to_string);
    let wait = header("retry-after").and_then(|s| s.parse::<f64>().ok()).filter(|s| (0. ..86_400.).contains(s)).map(Duration::from_secs_f64);
    let give_up = header("x-should-retry").as_deref() == Some("false");
    if status != 200 {
        let mut text = String::new();
        let _ = answer.into_body().into_reader().take(64 * 1024).read_to_string(&mut text);
        let said: Value = serde_json::from_str(&text).unwrap_or_default();
        let mut problem = judge(status, &said["error"], key, model);
        if give_up && problem.passes() {
            problem = Problem::Server(problem.to_string());
        }
        return drop(tx.send(Part::Failed(problem, wait)));
    }
    // Server-sent events: `data:` lines, and an empty line after each event.
    let mut data = String::new();
    for line in BufReader::new(answer.into_body().into_reader()).lines() {
        let Ok(line) = line else { return };
        if let Some(more) = line.strip_prefix("data:") {
            if !data.is_empty() {
                data.push('\n');
            }
            data += more.strip_prefix(' ').unwrap_or(more);
        } else if line.is_empty() && !data.is_empty() {
            if let Ok(event) = serde_json::from_str(&data) && tx.send(Part::Event(event)).is_err() {
                return;
            }
            data.clear();
        }
    }
}

/// Text from the server for a person: without the key, control characters or excess.
fn clean(text: &str, key: Option<&Key>) -> String {
    let text = key.map_or(text.to_string(), |k| text.replace(k.expose(), "[key]"));
    plain(&text).replace('\n', " ").chars().take(300).collect()
}

/// What an error means, from the status and the API's own code. Status 0 is an
/// error within the stream.
fn judge(status: u16, e: &Value, key: Option<&Key>, model: &str) -> Problem {
    let (code, kind) = (e["code"].as_str().unwrap_or(""), e["type"].as_str().unwrap_or(""));
    let said = clean(e["message"].as_str().unwrap_or("no reason given"), key);
    let spent = ["credit_balance_exhausted", "organization_spend_limit_exceeded", "project_spend_limit_exceeded",
        "api_key_spend_limit_exceeded", "organization_usage_limit_exceeded", "insufficient_quota"];
    if spent.contains(&code) || kind == "insufficient_quota" {
        return Problem::Quota(said);
    }
    match status {
        // The message repeats part of the key, so it is not shown.
        401 => Problem::WrongKey,
        403 => Problem::Forbidden(said),
        404 if code == "model_not_found" => Problem::NoModel(model.into()),
        429 => Problem::Limit(said),
        500..=599 => Problem::Busy(said),
        // Once a response has begun, trying again would cost again.
        0 => Problem::Interrupted(said),
        300..=399 => Problem::Server("it wants to send the request to another address, which is not followed".into()),
        _ => Problem::Server(format!("{said} (status {status})")),
    }
}
