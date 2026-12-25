//! The assistant panel. Text from a model, a project or another program is
//! drawn as plain text, never as links or pictures, and a change that waits for
//! an answer has a bar beside every line that is not Solder's own.

use super::bottom::empty;
use super::*;
use crate::assistant::{About, Item, KeyState, Mark, Page, Program, Question, Shown, Step, read_long_enough};
use gpui::{ClipboardItem, list, relative};
use gpui_component::input::{Input, Textarea};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::switch::Switch;
use solder_core::assistant::Answer;
use solder_core::door;
use std::sync::Arc;

const BUILD: &str = "Mount this on the breadboard, wire it to free pins, write the code for it and test it in the simulator: ";
const ANALYSE: &str = "What do the signals on the scope show? Name what looks wrong, and what may cause it.";
const EXPLAIN: &str = "Explain what this project does, and what is still missing or wrong.";

fn words(text: impl Into<SharedString>, cx: &Context<Workspace>) -> gpui::Div {
    div().text_color(cx.theme().muted_foreground).child(text.into())
}

fn heading(text: &'static str) -> gpui::Div {
    div().font_weight(FontWeight::SEMIBOLD).child(text)
}

fn line(l: &Shown, cx: &gpui::App) -> AnyElement {
    let theme = cx.theme();
    let (bar, ground, text) = match l.mark {
        Mark::Added => (theme.success, theme.success.opacity(0.10), theme.foreground),
        Mark::Removed => (theme.danger, theme.danger.opacity(0.10), theme.foreground),
        Mark::Same => (theme.muted_foreground, gpui::transparent_black(), theme.foreground),
        // No bar: these are Solder's own words.
        Mark::Solder => return div().px_2().py_0p5().text_xs().text_color(theme.muted_foreground).child(l.text.clone()).into_any_element(),
    };
    // The bar belongs to the whole row, so a line that wraps keeps it on each part.
    div().w_full().border_l_4().border_color(bar).bg(ground).pl_2().pr_1().font_family(MONO).text_size(px(12.)).line_height(px(18.)).text_color(text)
        .child(l.text.clone()).into_any_element()
}

impl Workspace {
    pub(super) fn render_assistant(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let a = &self.assistant;
        let page = a.page;
        let tool = |id: &'static str, icon: IconName, tip: &'static str| Button::new(id).ghost().xsmall().icon(icon).tooltip(tip);
        let header = panel_header("Assistant", cx).child(h_flex().gap_1()
            .child(tool("assistant-new", IconName::MessageSquarePlus, "New conversation").disabled(a.items.is_empty())
                .on_click(cx.listener(|this, _, _, cx| this.new_conversation(cx))))
            .child(Button::new("assistant-others").ghost().xsmall().icon(IconName::Plug).selected(page == Page::Others)
                .label(match a.clients.len() { 0 if a.is_door_open() => "Open to others".to_string(), 0 => "Others".into(), n => format!("{n} connected") })
                .tooltip("Let Claude Code, Codex, Cursor and others work on this project")
                .on_click(cx.listener(|this, _, window, cx| this.show_page(Page::Others, window, cx))))
            .child(Button::new("assistant-set-up").ghost().xsmall().icon(IconName::KeyRound).label("Set up").selected(page == Page::SetUp)
                .on_click(cx.listener(|this, _, window, cx| this.show_page(Page::SetUp, window, cx))))
            .child(tool("assistant-close", IconName::X, if a.questions.is_empty() { "Close" } else { "Close, and refuse what is asked" })
                .on_click(cx.listener(|this, _, _, cx| this.close_assistant(cx)))));
        let panel = v_flex().size_full().bg(cx.theme().sidebar).child(header);
        if let Some(why) = &a.trouble {
            return panel.child(div().p_4().text_color(cx.theme().warning).child(why.clone()));
        }
        let body = match page {
            Page::Talk if a.items.is_empty() => self.render_starts(cx).into_any_element(),
            Page::Talk => self.render_talk(cx),
            Page::SetUp => self.render_set_up(cx).into_any_element(),
            Page::Others => self.render_others(cx).into_any_element(),
        };
        // What waits for an answer is there on every page.
        let question = self.assistant.questions.front().map(|q| self.render_question(q, cx));
        let consent = self.assistant.consent.clone().filter(|_| page == Page::Talk && question.is_none()).map(|c| self.render_consent(c, cx));
        panel.child(div().flex_1().min_h_0().child(body)).children(question).children(consent)
            .when(page == Page::Talk, |d| d.child(self.render_ask(cx)))
    }

    fn render_starts(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let signals = self.signals().is_some();
        let start = |id: &'static str, icon: IconName, label: &'static str| Button::new(id).outline().small().icon(icon).label(label);
        let problems = self.problems();
        v_flex().p_4().gap_3()
            .child(words("It can read this project, write code, mount circuits, simulate them and analyse signals. It asks before each change and before it runs anything. It never touches a real board.", cx))
            .child(v_flex().gap_2().items_start()
                .child(start("start-circuit", IconName::Cable, "Build a circuit…").on_click(cx.listener(|this, _, window, cx| this.suggest(BUILD, false, window, cx))))
                .child(start("start-signals", IconName::Activity, "Analyse the signals on the scope").disabled(!signals)
                    .on_click(cx.listener(|this, _, window, cx| this.suggest(ANALYSE, true, window, cx))))
                .when(!signals, |d| d.child(words("Put probes on pins in the Scope tab and simulate, then it has signals to analyse.", cx).text_xs()))
                .children(problems.into_iter().next().map(|p| start("start-problem", IconName::Wrench, "Explain and fix the first problem")
                    .on_click(cx.listener(move |this, _, window, cx| this.ask_about(&p, window, cx)))))
                .child(start("start-explain", IconName::BookOpen, "Explain this project").on_click(cx.listener(|this, _, window, cx| this.suggest(EXPLAIN, false, window, cx)))))
            .child(words("Solder saves your open files before each of its steps, because it works on the files. Changes appear in the editor and the circuit, and Undo takes them back there.", cx).text_xs())
    }

    fn render_talk(&self, cx: &mut Context<Self>) -> AnyElement {
        let state = self.assistant.list.clone();
        let row = cx.processor(|this: &mut Workspace, ix: usize, _, cx| this.render_item(ix, cx));
        div().size_full().py_1().vertical_scrollbar(&state).child(list(state.clone(), row).size_full()).into_any_element()
    }

    fn render_item(&self, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let row = div().px_3().py_1p5();
        match self.assistant.items.get(ix) {
            None => row.into_any_element(),
            Some(Item::You(text, signals)) => row.child(v_flex().px_3().py_2().gap_1().rounded(theme.radius).bg(theme.secondary).child(text.clone())
                .when(*signals, |d| d.child(words("with the signals on the scope", cx).text_xs()))).into_any_element(),
            Some(Item::Said(text)) => {
                let copy = text.clone();
                row.child(v_flex().gap_1().child(text.clone()).child(h_flex().child(
                    Button::new(("copy-answer", ix)).ghost().xsmall().icon(IconName::Copy).tooltip("Copy this answer")
                        .on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()))))))
                    .into_any_element()
            }
            Some(Item::Note(text, wrong)) => row.text_color(if *wrong { theme.danger } else { theme.muted_foreground }).child(text.clone()).into_any_element(),
            Some(Item::Step(s)) => self.render_step(ix, s, cx),
        }
    }

    fn render_step(&self, ix: usize, s: &Step, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let asked = self.assistant.questions.iter().any(|q| s.result.is_none() && self.assistant.name_of(q.who) == s.client);
        let (icon, color, more) = match &s.result {
            _ if s.refused => (IconName::CircleX, theme.muted_foreground, "refused".to_string()),
            Some((text, true)) => (IconName::CircleX, theme.danger, text.lines().next().unwrap_or("").to_string()),
            Some(_) => (IconName::CircleCheck, theme.success, String::new()),
            None if asked => (IconName::CircleQuestionMark, theme.warning, "waits for your answer".into()),
            None => (IconName::LoaderCircle, theme.info, s.progress.clone()),
        };
        let block = |title: &'static str, text: String| v_flex().gap_1().child(words(title, cx))
            .child(mono().w_full().text_size(px(11.)).line_height(px(16.)).child(text));
        let result = s.result.as_ref().map(|r| r.0.clone());
        v_flex().w_full().px_3().py_0p5().text_xs()
            .child(h_flex().id(("step", ix)).w_full().py_0p5().gap_2().cursor_pointer().hover(|d| d.text_color(theme.foreground)).text_color(theme.muted_foreground)
                .child(Icon::new(icon).xsmall().text_color(color))
                .child(div().flex_none().max_w(relative(0.7)).truncate().text_color(theme.foreground).child(s.what.clone()))
                .child(div().flex_1().min_w_0().truncate().child(more))
                .children(s.client.clone().map(|c| div().flex_none().child(c)))
                .child(Icon::new(if s.open { IconName::ChevronDown } else { IconName::ChevronRight }).xsmall())
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(Item::Step(s)) = this.assistant.items.get_mut(ix) {
                        s.open = !s.open;
                        this.assistant.list.remeasure_items(ix..ix + 1);
                        cx.notify();
                    }
                })))
            .when(s.open, |d| d.child(v_flex().ml_5().my_1().p_2().gap_2().rounded(theme.radius).bg(theme.background).border_1().border_color(theme.border)
                .children((s.detail != "{}").then(|| block("What it asked for", s.detail.clone())))
                .children(result.map(|t| block("What it got back", t)))))
            .into_any_element()
    }

    // ---- Questions

    /// Refuse comes first for the Tab key, and nothing here takes the focus.
    fn render_question(&self, q: &Question, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let who = self.assistant.name_of(q.who);
        let outside = who.is_some();
        let name = who.map_or("The assistant".into(), |n| format!("{n}, a program that connected from outside,"));
        let (title, always, body) = match &q.about {
            About::Change { title, path, text } => (
                format!("{name} wants to change {path}"),
                if outside { "Allow all changes until it disconnects" } else { "Allow changes for this conversation" },
                self.render_change(title, &q.rows, text.clone(), cx),
            ),
            About::Run { title, warning, builds } => (
                format!("{name} wants to run this project: {}", title.to_lowercase()),
                match (builds, outside) {
                    (true, true) => "Allow all builds until it disconnects",
                    (true, false) => "Allow builds for this conversation",
                    (false, true) => "Allow all simulations until it disconnects",
                    (false, false) => "Allow simulations for this conversation",
                },
                div().text_color(if *builds { theme.warning } else { theme.foreground }).child(*warning).into_any_element(),
            ),
        };
        let (id, ready, more) = (q.id, q.can_agree(), self.assistant.questions.len() - 1);
        // The number in each name keeps the focus of an older button from coming back.
        let button = |name: &'static str, label: &'static str, answer: Answer| Button::new((name, id as usize)).small().label(label)
            .on_click(cx.listener(move |this, _, window, cx| this.answer(id, answer, window, cx)));
        v_flex().flex_none().max_h(relative(0.72)).m_2().p_3().gap_2().rounded(theme.radius).border_2().border_color(theme.warning).bg(theme.background)
            .child(div().flex_none().font_weight(FontWeight::SEMIBOLD).child(title))
            .when(outside, |d| d.child(words("The name is what the program calls itself. Solder cannot check it.", cx).flex_none().text_xs()))
            .child(body)
            .child(h_flex().flex_none().flex_wrap().gap_2()
                .child(button("refuse", "Refuse", Answer::No))
                .child(button("allow", "Allow", Answer::Yes).outline().disabled(!ready))
                .child(button("always", always, Answer::Always).ghost().disabled(!ready))
                .when(more > 0, |d| d.child(words(format!("{more} more after this"), cx).text_xs())))
            .into_any_element()
    }

    fn render_change(&self, title: &str, state: &gpui::ListState, text: Arc<[Shown]>, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let count = text.len();
        let long = count > 8 || text.iter().map(|l| l.text.len()).sum::<usize>() > 400;
        let row = {
            let text = text.clone();
            move |ix: usize, _: &mut Window, cx: &mut gpui::App| text.get(ix).map_or_else(|| div().into_any_element(), |l| line(l, cx))
        };
        let frame = div().w_full().min_h_0().border_1().border_color(theme.border).rounded(theme.radius);
        let title = Shown { mark: Mark::Same, text: title.to_string().into() };
        v_flex().flex_1().min_h_0().gap_1()
            .child(words(if long { format!("All {count} lines are here. Scroll to read them. What does not come from Solder has a bar on its left.") }
                else { "What does not come from Solder has a bar on its left.".into() }, cx).flex_none().text_xs())
            .child(div().flex_none().child(line(&title, cx)))
            .child(if long {
                frame.h(px(340.)).flex_shrink_1().vertical_scrollbar(state).child(list(state.clone(), row).size_full())
            } else {
                // Few enough to fit, and never cut off.
                frame.flex_none().child(v_flex().children(text.iter().map(|l| line(l, cx))))
            })
            .into_any_element()
    }

    fn render_consent(&self, (text, since): (String, Option<std::time::Instant>), cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        v_flex().flex_none().max_h(relative(0.72)).m_2().p_3().gap_2().rounded(theme.radius).border_2().border_color(theme.warning).bg(theme.background)
            .child(heading("Send parts of this project?").flex_none())
            .child(v_flex().min_h_0().text_xs().overflow_y_scrollbar().children(text.lines().map(|l| div().child(l.to_string()))))
            .child(h_flex().flex_none().gap_2()
                .child(Button::new("consent-no").small().label("Not now").on_click(cx.listener(|this, _, _, cx| {
                    this.assistant.consent = None;
                    cx.notify();
                })))
                .child(Button::new("consent-yes").small().outline().label("Agree for this project, and send").disabled(!read_long_enough(since))
                    .on_click(cx.listener(|this, _, window, cx| this.agree_to_send(window, cx)))))
            .into_any_element()
    }

    fn render_ask(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (a, theme) = (&self.assistant, cx.theme().clone());
        let u = a.usage;
        v_flex().flex_none().p_2().gap_2().border_t_1().border_color(theme.border)
            .when(a.with_signals, |d| d.child(h_flex().gap_2().text_xs().child(Icon::new(IconName::Activity).xsmall())
                .child("With the signals on the scope")
                .child(Button::new("without-signals").ghost().xsmall().icon(IconName::X).tooltip("Ask without them").on_click(cx.listener(|this, _, _, cx| {
                    this.assistant.with_signals = false;
                    cx.notify();
                })))))
            .child(Textarea::new(&a.question))
            .child(h_flex().justify_between().gap_2()
                .child(words(if u.requests > 0 {
                    format!("{} tokens in ({} cached), {} out", u.input, u.cached, u.output)
                } else {
                    format!("{} at {}", a.settings.model, a.settings.host().unwrap_or_else(|_| "?".into()))
                }, cx).id("tokens").text_xs().min_w_0().truncate())
                .child(if a.is_working() {
                    Button::new("assistant-stop").small().danger().icon(IconName::Square).label("Stop").on_click(cx.listener(|this, _, _, cx| this.stop_assistant(cx)))
                } else {
                    Button::new("assistant-ask").small().primary().label("Ask").on_click(cx.listener(|this, _, window, cx| this.ask_assistant(window, cx)))
                }))
    }

    // ---- Set-up

    fn render_set_up(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (a, theme) = (&self.assistant, cx.theme().clone());
        let host = a.settings.host().unwrap_or_else(|_| "this address".into());
        let there = a.key == KeyState::Kept(true);
        let state = match (&a.key, a.variable()) {
            (_, Some(name)) => format!("{name} is set and is used first for {host}."),
            (KeyState::Kept(true), _) => format!("There is a key for {host}. It is in the system's keychain and is never shown."),
            (KeyState::Kept(false), _) if a.settings.is_local() => "No key is stored. A server on this computer may work without one.".into(),
            (KeyState::Kept(false), _) => format!("There is no key for {host}."),
            (KeyState::Unknown | KeyState::Checking, _) => "Asking the system's keychain…".into(),
            (KeyState::Failed(why), _) => why.clone(),
        };
        let busy = a.key == KeyState::Checking;
        let field = |name: &'static str, input: Input| v_flex().gap_1().child(words(name, cx)).child(input);
        v_flex().size_full().overflow_y_scrollbar().child(v_flex().p_4().gap_5().text_xs()
            .children(a.complaint.clone().map(|c| div().text_color(theme.danger).child(c)))
            .child(v_flex().gap_2().child(heading("API key").text_sm()).child(state)
                .child(field(if there { "Replace it" } else { "Your key, from platform.openai.com" }, Input::new(&a.key_input).small()))
                .child(h_flex().gap_2()
                    .child(Button::new("save-key").small().label(if there { "Replace" } else { "Store in the keychain" }).disabled(busy)
                        .on_click(cx.listener(|this, _, window, cx| this.save_key(window, cx))))
                    .when(there, |d| d.child(Button::new("remove-key").small().outline().label("Remove")
                        .on_click(cx.listener(|this, _, window, cx| this.remove_key(window, cx)))))))
            .child(v_flex().gap_2().child(heading("Model").text_sm())
                .child(field("Name", Input::new(&a.model).small()))
                .child(field("Address of the server", Input::new(&a.url).small()))
                .child(words("Another server has to speak OpenAI's Responses API. Each address has its own key, and each project needs your agreement again.", cx))
                .child(h_flex().child(Button::new("save-assistant").small().label("Save")
                    .on_click(cx.listener(|this, _, window, cx| this.save_assistant_settings(window, cx))))))
            .child(words("Each question costs tokens, which the provider bills to you.", cx)))
    }

    // ---- Other programs

    fn render_others(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (a, theme, weak) = (&self.assistant, cx.theme().clone(), cx.weak_entity());
        let Some(root) = self.project.as_ref().map(|p| p.root.clone()) else { return div().child(empty("Open a project first.", cx)) };
        let text = a.program.text(&root);
        let copy = text.clone();
        let clients = a.clients.iter().map(|c| {
            let id = c.id;
            h_flex().gap_2().justify_between().child(div().size(px(7.)).rounded_full().bg(theme.success)).child(div().flex_1().child(c.name.clone()))
                .child(Button::new(("cut-off", id as usize)).outline().xsmall().label("Disconnect").on_click(cx.listener(move |this, _, _, cx| this.cut_off(id, cx))))
        }).collect::<Vec<_>>();
        div().size_full().child(v_flex().size_full().overflow_y_scrollbar().child(v_flex().p_4().gap_5().text_xs()
            .child(v_flex().gap_2()
                .child(Switch::new("door").checked(a.is_door_open()).label("Let other assistants connect").on_change(move |on, window, cx| {
                    let on = *on;
                    let _ = weak.update(cx, |this, cx| this.set_door(on, window, cx));
                }))
                .child(words("Programs of your own on this computer can then read this project's files, the signals on your scope, and the state and output of your simulation. They ask you here before each change, simulation and build. What they read goes to whoever runs their model. Solder saves your open files before each of their steps. This ends when you close or change the project.", cx)))
            .when(a.is_door_open(), |d| d.child(v_flex().gap_2().child(heading("Connected").text_sm())
                .when(clients.is_empty(), |d| d.child(words("Nobody yet.", cx))).children(clients)
                .when(a.clients.len() >= door::MOST, |d| d.child(words(format!("{} programs are the most. Disconnect one to let another in.", door::MOST), cx)))
                .child(words("Names are what the programs call themselves. A program you disconnect can come back while the switch is on, but has to ask for everything again.", cx))))
            .child(v_flex().gap_2().child(heading("Set up the other program").text_sm())
                .child(h_flex().gap_1().children(Program::ALL.into_iter().enumerate().map(|(ix, p)| {
                    Button::new(("program", ix)).xsmall().ghost().label(p.name()).selected(p == a.program).on_click(cx.listener(move |this, _, _, cx| {
                        this.assistant.program = p;
                        cx.notify();
                    }))
                })))
                .child(words(a.program.place(), cx))
                .child(mono().p_2().rounded(theme.radius).bg(theme.background).border_1().border_color(theme.border).child(text))
                .child(h_flex().child(Button::new("copy-program").small().icon(IconName::Copy).label("Copy")
                    .on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(copy.clone())))))
                .child(words("This needs solder-cli. If the program does not find it, write its full path. Without --app, solder-cli works on the files alone and does not ask you.", cx)))))
    }
}
