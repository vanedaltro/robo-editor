//! The Ask panel with a stand-in for the server on this computer.

use super::*;
use crate::actions;
use crate::assistant::PAUSE;
use serde_json::{Value, json};
use solder_core::assistant::{Key, Store};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;

/// The user's keychain must stay out of tests.
struct NoKeys;

impl Store for NoKeys {
    fn get(&self, _: &str) -> anyhow::Result<Option<Key>> {
        Ok(None)
    }
    fn set(&self, _: &str, _: &Key) -> anyhow::Result<()> {
        anyhow::bail!("not in a test")
    }
    fn remove(&self, _: &str) -> anyhow::Result<bool> {
        Ok(false)
    }
}

type Seen = Arc<Mutex<Vec<Value>>>;

fn answer(items: &[Value]) -> String {
    let mut out = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n".to_string();
    let done = json!({"type": "response.completed", "response": {"usage": {"input_tokens": 100, "output_tokens": 20}}});
    for e in items.iter().chain([&done]) {
        out += &format!("event: {}\ndata: {e}\n\n", e["type"].as_str().unwrap());
    }
    out
}

fn says(text: &str) -> String {
    answer(&[
        json!({"type": "response.output_text.delta", "delta": text}),
        json!({"type": "response.output_item.done", "item": {"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": text}]}}),
    ])
}

fn calls(name: &str, args: Value) -> String {
    answer(&[json!({"type": "response.output_item.done", "item": {"type": "function_call", "id": "fc_1", "call_id": "call_1", "name": name, "arguments": args.to_string()}})])
}

/// Gives one answer to each request.
fn server(answers: Vec<String>) -> (String, Seen) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    let seen = Seen::default();
    let log = seen.clone();
    std::thread::spawn(move || {
        for answer in answers {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut length = 0;
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                let Some((k, v)) = line.trim().split_once(':') else {
                    if line.trim().is_empty() { break } else { continue }
                };
                if k.eq_ignore_ascii_case("content-length") {
                    length = v.trim().parse().unwrap();
                }
            }
            let mut body = vec![0; length];
            reader.read_exact(&mut body).unwrap();
            log.lock().unwrap().push(serde_json::from_slice(&body).unwrap());
            // Time for the user to go on with something else.
            std::thread::sleep(Duration::from_millis(300));
            stream.write_all(answer.as_bytes()).unwrap();
        }
    });
    (url, seen)
}

impl Bench {
    fn with_assistant(columns: u16, rows: u16, answers: Vec<String>) -> (Self, Seen) {
        let mut b = Self::sized(Template::Blink, columns, rows);
        let (url, seen) = server(answers);
        let file = b._dir.path().join("assistant.json");
        std::fs::write(&file, json!({"model": "stand-in", "base_url": url}).to_string()).unwrap();
        b.app.assistant.file = Some(file);
        b.app.assistant.store = Arc::new(NoKeys);
        (b, seen)
    }

    fn alt(&mut self, c: char) {
        self.input(press_with(KeySymbol::Character(c), Modifiers::ALT));
    }

    fn wait_for(&mut self, what: &str, done: impl Fn(&App) -> bool) {
        let end = Instant::now() + Duration::from_secs(20);
        while !done(&self.app) {
            assert!(Instant::now() < end, "{what} never came:\n{}", self.screen());
            self.settle();
            std::thread::sleep(Duration::from_millis(10));
        }
        self.settle();
    }

    /// Answers a question after having read it.
    fn reply(&mut self, c: &str) {
        std::thread::sleep(PAUSE);
        self.keys(c);
    }

    fn ask(&mut self, text: &str) {
        self.alt('a');
        self.type_text(text);
        self.key(KeySymbol::Enter);
    }

    fn main_file(&self) -> String {
        std::fs::read_to_string(self.app.project.main_file().unwrap()).unwrap()
    }
}

fn edit() -> Value {
    json!({"path": "src/main.cpp", "old": "const int LED = 2;", "new": "const int LED = 4;"})
}

#[test]
fn nothing_is_sent_before_the_user_agrees_and_that_only_once() {
    let (mut b, seen) = Bench::with_assistant(80, 24, vec![says("It blinks."), says("Still.")]);
    b.ask("what does it do");
    let screen = b.screen();
    assert!(screen.contains("Send this from now on") && screen.contains("your questions") && screen.contains("y yes"), "{screen}");
    // Too soon: that key was meant for something else.
    b.keys("y");
    assert!(b.app.assistant.is_asking());
    b.key(KeySymbol::Escape);
    assert!(!b.app.assistant.is_asking() && seen.lock().unwrap().is_empty());
    assert!(b.screen().contains("what does it do"), "the question is still there");
    b.key(KeySymbol::Enter);
    b.reply("y");
    b.wait_for("the answer", |a| !a.assistant.is_working());
    let screen = b.screen();
    assert!(screen.contains("   It blinks.") && screen.contains("> what does it do"), "{screen}");
    b.ask("and now");
    b.wait_for("the second answer", |a| !a.assistant.is_working());
    let seen = seen.lock().unwrap();
    assert!(seen.len() == 2 && seen[1]["input"].to_string().contains("It blinks."), "one conversation");
}

#[test]
fn a_change_is_shown_and_made_only_after_a_yes() {
    let (mut b, seen) = Bench::with_assistant(120, 40, vec![calls("edit_file", edit()), says("Fine."), calls("edit_file", edit()), says("Done.")]);
    let before = b.main_file();
    assert!(before.contains("LED = 2;"), "{before}");
    b.ask("faster");
    b.reply("y");
    b.wait_for("the question", |a| a.assistant.is_asking());
    let screen = b.screen();
    assert!(screen.contains("wants to change src/main.cpp") && screen.contains("| -") && screen.contains("LED = 4;"), "{screen}");
    b.keys("n");
    b.wait_for("the end", |a| !a.assistant.is_working());
    assert_eq!(b.main_file(), before);
    assert!(seen.lock().unwrap()[1]["input"].to_string().contains("The user declined"));

    b.ask("do it");
    b.wait_for("the question", |a| a.assistant.is_asking());
    b.reply("y");
    b.wait_for("the end", |a| !a.assistant.is_working());
    assert!(b.main_file().contains("LED = 4;"));
    assert!(b.screen().contains("LED = 4;"), "the open editor has the new text");
    assert!(!b.app.buffers[0].dirty);

    // And back again, also after a look.
    b.app.act(actions::UNDO_ASK, &mut b.session).unwrap();
    b.settle();
    assert!(b.screen().contains("Take back"));
    b.reply("y");
    assert_eq!(b.main_file(), before);
}

#[test]
fn a_question_does_not_take_keys_that_are_typed_in_the_code() {
    let (mut b, _) = Bench::with_assistant(100, 30, vec![calls("edit_file", edit()), says("Done.")]);
    b.ask("faster");
    b.reply("y");
    b.app.focus_editor(&mut b.session).unwrap();
    b.wait_for("the question", |a| a.assistant.waits());
    std::thread::sleep(PAUSE);
    b.type_text("yay");
    assert!(b.app.assistant.waits() && b.app.buffers[0].dirty);
    assert!(b.screen().contains("Ask !"));
    b.alt('a');
    b.reply("y");
    b.wait_for("the end", |a| !a.assistant.is_working());
    // What was typed since is saved first, so the change notices it and nothing is lost.
    assert!(b.main_file().starts_with("yay"), "{}", b.main_file());
}

#[test]
fn alt_s_stops_it_and_refuses_what_it_asked() {
    let (mut b, _) = Bench::with_assistant(100, 30, vec![calls("edit_file", edit())]);
    let before = b.main_file();
    b.ask("faster");
    b.reply("y");
    b.wait_for("the question", |a| a.assistant.is_asking());
    // Another command puts the question aside without an answer.
    b.control('p');
    assert!(b.app.assistant.waits() && b.app.popup.open);
    b.key(KeySymbol::Escape);
    b.alt('s');
    b.wait_for("the end", |a| !a.assistant.is_working());
    assert!(b.screen().contains("Cancelled."));
    assert_eq!(b.main_file(), before);
}
