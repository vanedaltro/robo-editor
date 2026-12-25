//! A Model Context Protocol server over standard input and output, so that
//! other programs' assistants can use the tools of [`crate::agent`].
//!
//! It speaks revision 2026-07-28, where every request names its version, and
//! the earlier ones that begin with `initialize`, which most clients still
//! use. The official Rust SDK would bring an async runtime and some thirty
//! crates for what is a line of JSON in each direction.

use crate::agent::{Access, Cancel, Context, GUIDE, Session, TOOLS, Tool, tool};
use anyhow::Result;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::{BufRead, Write};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Mutex, mpsc};
use std::time::{Duration, Instant};

/// The revision with a version on every request.
pub const MODERN: &str = "2026-07-28";
/// Revisions with a handshake, newest first. 2025-03-26 is left out: only it
/// has batches, and its clients are offered the newest of these instead.
const LEGACY: [&str; 3] = ["2025-11-25", "2025-06-18", "2024-11-05"];

const VERSION: &str = "io.modelcontextprotocol/protocolVersion";
const CLIENT: &str = "io.modelcontextprotocol/clientInfo";
const CAPABILITIES: &str = "io.modelcontextprotocol/clientCapabilities";
const SUBSCRIPTION: &str = "io.modelcontextprotocol/subscriptionId";

const PARSE: i64 = -32700;
const REQUEST: i64 = -32600;
const METHOD: i64 = -32601;
const PARAMS: i64 = -32602;
const UNSUPPORTED: i64 = -32022;

/// What the user allowed when starting the server. A client may ask them before
/// each call, but Solder cannot know that, so these need a word beforehand.
#[derive(Clone, Copy, Debug, Default)]
pub struct Allowed {
    /// The project's own build tool.
    pub builds: bool,
    /// Simulations where this system has no sandbox for them.
    pub unconfined: bool,
}

impl Allowed {
    /// Why a tool is not offered, for the user.
    fn refuses(self, access: Access, unconfined: bool) -> Option<&'static str> {
        match access {
            Access::Build if !self.builds => Some("Building runs the project's own scripts with the user's rights, so this server does not offer it. \
                The user can build in Solder, or start the server with --allow-builds if they trust the project."),
            Access::Run if unconfined && !self.unconfined => Some("On this system a simulated program runs with the user's rights, without a sandbox, so this server does not offer it. \
                The user can simulate in Solder, or start the server with --allow-unconfined-runs if they trust the project."),
            _ => None,
        }
    }

    fn refuses_tool(self, t: &Tool) -> Option<&'static str> {
        self.refuses(t.access(), t.is_unconfined())
    }
}

/// Whoever carries out the calls. A [`Session`] does it at once, since the
/// client is expected to ask its user. The desktop app asks by itself.
pub trait Host: Send {
    /// The name the client gives itself, which nobody checked.
    fn client(&mut self, _name: &str) {}
    fn call(&mut self, tool: &'static Tool, args: &Value, context: &Context) -> Result<String>;
}

impl Host for Session {
    fn call(&mut self, tool: &'static Tool, args: &Value, context: &Context) -> Result<String> {
        Session::call(self, tool, args, context)
    }
}

enum Work {
    Name(String),
    Call(Job),
}

struct Job {
    id: Value,
    modern: bool,
    tool: &'static Tool,
    args: Value,
    token: Option<Value>,
    cancel: Cancel,
}

fn server() -> Value {
    json!({"name": "solder", "title": "Solder", "version": env!("CARGO_PKG_VERSION")})
}

fn failure(id: Option<&Value>, code: i64, message: &str, data: Option<Value>) -> Value {
    let mut out = json!({"jsonrpc": "2.0", "error": {"code": code, "message": message}});
    if let Some(id) = id {
        out["id"] = id.clone();
    }
    if let Some(d) = data {
        out["error"]["data"] = d;
    }
    out
}

fn success(id: &Value, modern: bool, mut result: Value) -> Value {
    if modern {
        result["resultType"] = "complete".into();
        result["_meta"]["io.modelcontextprotocol/serverInfo"] = server();
    }
    json!({"jsonrpc": "2.0", "id": id, "result": result})
}

fn definition(t: &Tool) -> Value {
    let access = t.access();
    json!({
        "name": t.name, "title": t.title, "description": t.description, "inputSchema": t.schema(),
        "annotations": {
            "title": t.title,
            "readOnlyHint": access == Access::Read,
            // Edits replace text, though undo_change brings it back.
            "destructiveHint": access == Access::Write || t.is_unconfined(),
            "idempotentHint": access == Access::Read,
            // Both may download libraries.
            "openWorldHint": matches!(access, Access::Run | Access::Build),
        },
    })
}

/// Serves until the input ends. Nothing else may write to `output`.
pub fn serve(mut host: impl Host, allowed: Allowed, input: impl BufRead, output: impl Write + Send) -> std::io::Result<()> {
    let output = Mutex::new(output);
    let send = |message: Value| {
        let mut out = output.lock().unwrap_or_else(|e| e.into_inner());
        // A client that is gone also closes the input, which ends the server.
        let _ = writeln!(out, "{message}").and_then(|_| out.flush());
    };
    let running: Mutex<HashMap<String, Cancel>> = Mutex::default();
    let (tx, rx) = mpsc::channel::<Work>();
    std::thread::scope(|scope| {
        // Tools share one project, so they take turns. Everything else is answered at once.
        scope.spawn(|| {
            for next in rx {
                match next {
                    Work::Name(name) => host.client(&name),
                    Work::Call(job) => {
                        work(&mut host, &job, &send);
                        running.lock().unwrap().remove(&job.id.to_string());
                    }
                }
            }
        });
        let mut reader = Reader { allowed, shaken: false, name: String::new(), listening: HashMap::new(), running: &running, jobs: tx, send: &send };
        for line in input.split(b'\n') {
            let line = match line {
                Ok(l) => l,
                Err(e) => {
                    reader.close();
                    return Err(e);
                }
            };
            if !line.iter().all(u8::is_ascii_whitespace) {
                reader.take(&line);
            }
        }
        reader.close();
        Ok(())
    })
}

fn work(host: &mut impl Host, job: &Job, send: &impl Fn(Value)) {
    if job.cancel.is_set() {
        return;
    }
    // One message a second is plenty, and `progress` has to grow.
    let told = std::cell::Cell::new((0u32, Instant::now() - Duration::from_secs(1)));
    let progress = |line: &str| {
        let (n, at) = told.get();
        if let Some(token) = job.token.as_ref().filter(|_| at.elapsed() >= Duration::from_secs(1) && !job.cancel.is_set()) {
            told.set((n + 1, Instant::now()));
            let message: String = line.chars().take(200).collect();
            send(json!({"jsonrpc": "2.0", "method": "notifications/progress", "params": {"progressToken": token, "progress": n + 1, "message": message}}));
        }
    };
    let context = Context { cancel: &job.cancel, progress: &progress };
    // A mistake in one tool must not end the server for the others.
    let result = catch_unwind(AssertUnwindSafe(|| host.call(job.tool, &job.args, &context)))
        .unwrap_or_else(|_| Err(anyhow::anyhow!("{} failed because of a mistake in Solder. Try other arguments, and tell the user.", job.tool.name)));
    // Nobody waits for the answer to a cancelled request, and it must not come.
    if job.cancel.is_set() {
        return;
    }
    let (text, wrong) = match result {
        Ok(text) => (text, false),
        Err(e) => (format!("{e:#}"), true),
    };
    send(success(&job.id, job.modern, json!({"content": [{"type": "text", "text": text}], "isError": wrong})));
}

struct Reader<'a, S: Fn(Value)> {
    allowed: Allowed,
    /// Whether `initialize` chose an earlier revision for this process.
    shaken: bool,
    /// What the client called itself last.
    name: String,
    /// Open subscriptions. The tools never change, so nothing is ever sent on them.
    listening: HashMap<String, Value>,
    running: &'a Mutex<HashMap<String, Cancel>>,
    jobs: mpsc::Sender<Work>,
    send: &'a S,
}

impl<S: Fn(Value)> Reader<'_, S> {
    /// Stops what still runs, so that the process ends promptly.
    fn close(self) {
        self.running.lock().unwrap().values().for_each(Cancel::set);
        for id in self.listening.values() {
            (self.send)(success(id, true, json!({"_meta": {SUBSCRIPTION: id}})));
        }
    }

    fn take(&mut self, line: &[u8]) {
        let Ok(message) = serde_json::from_slice::<Value>(line) else {
            return (self.send)(failure(None, PARSE, "This line is not JSON.", None));
        };
        let id = message.get("id").filter(|i| i.is_string() || i.is_i64() || i.is_u64());
        let Some(method) = message["method"].as_str().filter(|_| message["jsonrpc"] == "2.0") else {
            // Answers to requests we never sent need no reply.
            if message.get("result").is_none() && message.get("error").is_none() {
                (self.send)(failure(id, REQUEST, "This is not a JSON-RPC 2.0 request. Send one object on each line.", None));
            }
            return;
        };
        let params = &message["params"];
        match (message.get("id"), id) {
            (None, _) => self.notice(method, params),
            (_, None) => (self.send)(failure(None, REQUEST, "The id must be a string or an integer.", None)),
            (_, Some(id)) => {
                let reply = match self.request(id, method, params) {
                    Ok(None) => return,
                    Ok(Some((modern, result))) => success(id, modern, result),
                    Err((code, why, data)) => failure(Some(id), code, &why, data),
                };
                (self.send)(reply);
            }
        }
    }

    fn notice(&mut self, method: &str, params: &Value) {
        if method == "notifications/cancelled" {
            let id = params["requestId"].to_string();
            self.listening.remove(&id);
            if let Some(c) = self.running.lock().unwrap().get(&id) {
                c.set();
            }
        }
    }

    /// The result and whether it is for the modern revision, or nothing if it comes later.
    #[allow(clippy::type_complexity)]
    fn request(&mut self, id: &Value, method: &str, params: &Value) -> Result<Option<(bool, Value)>, (i64, String, Option<Value>)> {
        let wrong = |code, why: &str| Err((code, why.to_string(), None));
        let meta = &params["_meta"];
        let modern = !meta[VERSION].is_null();
        let info = if modern { &meta[CLIENT] } else { &params["clientInfo"] };
        if let Some(name) = info["name"].as_str().filter(|n| *n != self.name) {
            self.name = name.into();
            let _ = self.jobs.send(Work::Name(name.into()));
        }
        if modern {
            match meta[VERSION].as_str() {
                None => return wrong(PARAMS, &format!("_meta[\"{VERSION}\"] must be a string.")),
                Some(MODERN) => {}
                Some(other) => return Err((UNSUPPORTED, "Unsupported protocol version".into(), Some(json!({"supported": [MODERN], "requested": other})))),
            }
            if !meta[CAPABILITIES].is_object() {
                return wrong(PARAMS, &format!("_meta[\"{CAPABILITIES}\"] is missing."));
            }
        } else if method == "initialize" {
            let asked = params["protocolVersion"].as_str();
            let version = LEGACY.into_iter().find(|v| Some(*v) == asked).unwrap_or(LEGACY[0]);
            self.shaken = true;
            return Ok(Some((false, json!({
                "protocolVersion": version, "capabilities": {"tools": {}}, "serverInfo": server(), "instructions": GUIDE,
            }))));
        } else if method == "ping" {
            return Ok(Some((false, json!({}))));
        } else if !self.shaken {
            return wrong(PARAMS, &format!("Name the protocol version in _meta[\"{VERSION}\"] ({MODERN}) with _meta[\"{CAPABILITIES}\"], or begin with initialize ({}).", LEGACY.join(", ")));
        }
        // Nothing changes until another version of Solder is installed. The tools
        // depend on how this server was started, so that list is not for others.
        let lasting = |scope: &str, mut v: Value| {
            if modern {
                v["ttlMs"] = 3_600_000.into();
                v["cacheScope"] = scope.into();
            }
            Ok(Some((modern, v)))
        };
        match method {
            "server/discover" if modern => lasting("public", json!({"supportedVersions": [MODERN], "capabilities": {"tools": {}}, "instructions": GUIDE})),
            "tools/list" => lasting("private", json!({"tools": TOOLS.iter().filter(|t| self.allowed.refuses_tool(t).is_none()).map(definition).collect::<Vec<_>>()})),
            "subscriptions/listen" if modern => {
                self.listening.insert(id.to_string(), id.clone());
                (self.send)(json!({"jsonrpc": "2.0", "method": "notifications/subscriptions/acknowledged",
                    "params": {"_meta": {SUBSCRIPTION: id}, "notifications": {}}}));
                Ok(None)
            }
            "tools/call" => {
                let Some(name) = params["name"].as_str() else { return wrong(PARAMS, "params.name is missing.") };
                let Some(tool) = tool(name) else { return wrong(PARAMS, &format!("Unknown tool: {name}")) };
                // As a result, so that the model can tell the user.
                if let Some(why) = self.allowed.refuses_tool(tool) {
                    return Ok(Some((modern, json!({"content": [{"type": "text", "text": why}], "isError": true}))));
                }
                let args = params.get("arguments").filter(|a| !a.is_null()).cloned().unwrap_or_else(|| json!({}));
                let cancel = Cancel::default();
                let mut running = self.running.lock().unwrap();
                if running.contains_key(&id.to_string()) {
                    return wrong(REQUEST, "A request with this id is still running.");
                }
                running.insert(id.to_string(), cancel.clone());
                let token = meta.get("progressToken").filter(|t| t.is_string() || t.is_number()).cloned();
                let _ = self.jobs.send(Work::Call(Job { id: id.clone(), modern, tool, args, token, cancel }));
                Ok(None)
            }
            other => wrong(METHOD, &format!("Method not found: {other}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::by_id;
    use crate::project::{Template, create};
    use std::io::{BufReader, PipeReader, PipeWriter};

    /// The other end of the pipes, as a client program has it.
    struct Client {
        dir: tempfile::TempDir,
        to: Option<PipeWriter>,
        from: BufReader<PipeReader>,
        server: Option<std::thread::JoinHandle<std::io::Result<()>>>,
    }

    impl Client {
        fn new() -> Self {
            Self::with(Allowed { builds: true, unconfined: true })
        }
        fn with(allowed: Allowed) -> Self {
            let dir = tempfile::tempdir().unwrap();
            let p = create(dir.path(), "robot", Template::Blink, by_id("esp32-devkit-v1").unwrap()).unwrap();
            let (input, to) = std::io::pipe().unwrap();
            let (from, output) = std::io::pipe().unwrap();
            let session = Session::open(&p.root).unwrap();
            let server = std::thread::spawn(move || serve(session, allowed, BufReader::new(input), output));
            Self { dir, to: Some(to), from: BufReader::new(from), server: Some(server) }
        }
        fn raw(&mut self, line: &str) {
            writeln!(self.to.as_mut().unwrap(), "{line}").unwrap();
        }
        fn hear(&mut self) -> Value {
            let mut line = String::new();
            self.from.read_line(&mut line).unwrap();
            serde_json::from_str(&line).unwrap_or_else(|e| panic!("{e}: {line:?}"))
        }
        fn ask(&mut self, id: impl Into<Value>, method: &str, params: Value) -> Value {
            let id = id.into();
            self.raw(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}).to_string());
            let reply = self.hear();
            assert_eq!(reply["id"], id, "{reply}");
            reply
        }
        fn end(mut self) {
            drop(self.to.take());
            self.server.take().unwrap().join().unwrap().unwrap();
        }
    }

    fn modern(mut params: Value) -> Value {
        params["_meta"][VERSION] = MODERN.into();
        params["_meta"][CAPABILITIES] = json!({});
        params
    }

    #[test]
    fn an_older_client_shakes_hands_lists_and_calls() {
        let mut c = Client::new();
        for (asked, given) in [("2025-06-18", "2025-06-18"), ("1999-01-01", "2025-11-25"), ("2025-11-25", "2025-11-25")] {
            let r = c.ask(1, "initialize", json!({"protocolVersion": asked, "capabilities": {}, "clientInfo": {"name": "t", "version": "1"}}));
            assert_eq!(r["result"]["protocolVersion"], given);
            assert!(r["result"]["capabilities"]["tools"].is_object());
        }
        c.raw(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#);
        assert_eq!(c.ask("p", "ping", json!({}))["result"], json!({}));
        let tools = c.ask(2, "tools/list", json!({}));
        let tools = tools["result"]["tools"].as_array().unwrap();
        assert_eq!(tools.len(), TOOLS.len());
        let find = |n: &str| tools.iter().find(|t| t["name"] == n).unwrap();
        assert_eq!(find("read_file")["annotations"]["readOnlyHint"], true);
        assert_eq!(find("change_circuit")["annotations"]["readOnlyHint"], false);
        let r = c.ask(3, "tools/call", json!({"name": "project_overview", "arguments": {}}));
        assert_eq!(r["result"]["isError"], false);
        assert!(r["result"]["content"][0]["text"].as_str().unwrap().contains("Board: ESP32 DevKit V1"), "{r}");
        c.ask(4, "tools/call", json!({"name": "change_circuit", "arguments": {"steps": [{"do": "add", "kind": "led", "at": "a20"}]}}));
        assert!(std::fs::read_to_string(c.dir.path().join("robot/circuit.json")).unwrap().contains("\"led\""));
        c.end();
    }

    #[test]
    fn what_runs_with_the_users_rights_is_offered_only_if_they_allowed_it() {
        let mut c = Client::with(Allowed::default());
        let tools = c.ask(1, "tools/list", modern(json!({})))["result"]["tools"].to_string();
        assert!(!tools.contains("\"name\":\"build\"") && tools.contains("\"name\":\"change_circuit\""), "{tools}");
        assert_eq!(tools.contains("\"name\":\"simulate\""), cfg!(target_os = "macos"));
        let r = c.ask(2, "tools/call", modern(json!({"name": "build"})));
        assert_eq!(r["result"]["isError"], true);
        assert!(r["result"]["content"][0]["text"].as_str().unwrap().contains("--allow-builds"), "{r}");
        c.end();
        // As on a system without a sandbox.
        let runs = Allowed { builds: true, unconfined: false };
        assert!(runs.refuses(Access::Run, true).is_some_and(|w| w.contains("--allow-unconfined-runs")));
        assert!(runs.refuses(Access::Run, false).is_none() && runs.refuses(Access::Build, true).is_none());
        assert!(Allowed { builds: false, unconfined: true }.refuses(Access::Run, true).is_none());
    }

    #[test]
    fn a_current_client_names_its_version_on_each_request() {
        let mut c = Client::new();
        let r = c.ask("d", "server/discover", modern(json!({})));
        let r = &r["result"];
        assert_eq!((&r["resultType"], &r["supportedVersions"], &r["cacheScope"]), (&json!("complete"), &json!([MODERN]), &json!("public")));
        assert_eq!(r["_meta"]["io.modelcontextprotocol/serverInfo"]["name"], "solder");
        assert!(r["ttlMs"].is_u64());
        let r = c.ask(1, "tools/list", modern(json!({})));
        assert!(r["result"]["ttlMs"].is_u64() && r["result"]["tools"][0]["inputSchema"]["type"] == "object");
        let r = c.ask(2, "tools/call", modern(json!({"name": "check"})));
        assert_eq!((&r["result"]["resultType"], &r["result"]["isError"]), (&json!("complete"), &json!(false)));

        let mut old = modern(json!({}));
        old["_meta"][VERSION] = "1900-01-01".into();
        let r = c.ask(3, "tools/list", old);
        assert_eq!((&r["error"]["code"], &r["error"]["data"]), (&json!(-32022), &json!({"supported": [MODERN], "requested": "1900-01-01"})));
        let mut bare = modern(json!({}));
        bare["_meta"].as_object_mut().unwrap().remove(CAPABILITIES);
        assert_eq!(c.ask(4, "tools/list", bare)["error"]["code"], -32602);
        let r = c.ask(5, "tools/list", json!({}));
        assert_eq!(r["error"]["code"], -32602, "neither a version nor a handshake");
        assert_eq!(c.ask(6, "ping", modern(json!({})))["error"]["code"], -32601);

        c.raw(&json!({"jsonrpc": "2.0", "id": 7, "method": "subscriptions/listen", "params": modern(json!({"notifications": {"toolsListChanged": true}}))}).to_string());
        let ack = c.hear();
        assert_eq!((&ack["method"], &ack["params"]["_meta"][SUBSCRIPTION]), (&json!("notifications/subscriptions/acknowledged"), &json!(7)));
        drop(c.to.take());
        let last = c.hear();
        assert_eq!((&last["id"], &last["result"]["resultType"]), (&json!(7), &json!("complete")));
        c.end();
    }

    #[test]
    fn another_host_hears_the_clients_name_before_its_calls() {
        struct Asks(mpsc::Sender<String>);
        impl Host for Asks {
            fn client(&mut self, name: &str) {
                self.0.send(format!("client {name}")).unwrap();
            }
            fn call(&mut self, tool: &'static Tool, _: &Value, _: &Context) -> Result<String> {
                self.0.send(tool.name.into()).unwrap();
                Ok("declined".into())
            }
        }
        let (tx, heard) = mpsc::channel();
        let mut call = modern(json!({"name": "change_circuit"}));
        call["_meta"][CLIENT] = json!({"name": "New"});
        let input = [json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"clientInfo": {"name": "Old"}}}),
            json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": "check"}}), json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": call})];
        // Slowly, because the end of the input also ends waiting calls.
        let (reader, mut to) = std::io::pipe().unwrap();
        let server = std::thread::spawn(move || serve(Asks(tx), Allowed::default(), BufReader::new(reader), std::io::sink()));
        input.iter().for_each(|m| writeln!(to, "{m}").unwrap());
        let all: Vec<String> = (0..4).map(|_| heard.recv().unwrap()).collect();
        assert_eq!(all, ["client Old", "check", "client New", "change_circuit"]);
        drop(to);
        server.join().unwrap().unwrap();
    }

    #[test]
    fn bad_input_gets_an_answer_and_the_server_goes_on() {
        let mut c = Client::new();
        for (line, code) in [("{oops", -32700), ("[]", -32600), (r#"{"jsonrpc":"2.0","id":null,"method":"ping"}"#, -32600), (r#"{"id":1,"method":"ping"}"#, -32600),
            (r#"{"jsonrpc":"2.0","id":1.5,"method":"ping"}"#, -32600)] {
            c.raw(line);
            assert_eq!(c.hear()["error"]["code"], code, "{line}");
        }
        c.raw("");
        c.raw(r#"{"jsonrpc":"2.0","method":"notifications/unheard-of"}"#);
        c.raw(r#"{"jsonrpc":"2.0","id":9,"result":{}}"#);
        assert_eq!(c.ask(1, "tools/call", modern(json!({"name": "rm"})))["error"]["code"], -32602);
        assert_eq!(c.ask(2, "tools/call", modern(json!({})))["error"]["code"], -32602);
        assert_eq!(c.ask(3, "no/such", modern(json!({})))["error"]["code"], -32601);
        // The model can correct this one, so it hears about it as a result.
        let r = c.ask(4, "tools/call", modern(json!({"name": "read_file", "arguments": {"path": "../../etc/passwd"}})));
        assert_eq!(r["result"]["isError"], true, "{r}");
        c.end();
    }

    #[test]
    #[cfg(unix)]
    fn a_cancelled_call_stops_and_is_never_answered() {
        let _turn = crate::sim::tests::TURN.lock().unwrap_or_else(|e| e.into_inner());
        let mut c = Client::new();
        let mut params = modern(json!({"name": "simulate", "arguments": {"seconds": 30}}));
        params["_meta"]["progressToken"] = "t".into();
        let begun = Instant::now();
        c.raw(&json!({"jsonrpc": "2.0", "id": "long", "method": "tools/call", "params": params}).to_string());
        c.raw(&json!({"jsonrpc": "2.0", "id": "waits", "method": "tools/call", "params": modern(json!({"name": "check"}))}).to_string());
        loop {
            let m = c.hear();
            assert_eq!((&m["method"], &m["params"]["progressToken"]), (&json!("notifications/progress"), &json!("t")));
            if m["params"]["message"].as_str().unwrap().starts_with("Simulating") {
                break;
            }
        }
        assert_eq!(c.ask("quick", "tools/list", modern(json!({})))["result"]["resultType"], "complete", "answered while a tool runs");
        c.raw(r#"{"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":"long","reason":"enough"}}"#);
        assert_eq!(c.hear()["id"], "waits", "the next call gets its turn, and the cancelled one no answer");
        assert!(begun.elapsed().as_secs() < 25);
        // Closing the input ends a running tool as well.
        c.raw(&json!({"jsonrpc": "2.0", "id": 5, "method": "tools/call", "params": modern(json!({"name": "simulate", "arguments": {"seconds": 30}}))}).to_string());
        std::thread::sleep(Duration::from_millis(300));
        let begun = Instant::now();
        c.end();
        assert!(begun.elapsed().as_secs() < 10);
    }
}
