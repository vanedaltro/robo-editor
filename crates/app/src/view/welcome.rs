use super::*;
use gpui_component::input::Input;
use gpui_component::scroll::ScrollableElement as _;
use solder_core::project::Template;

impl Workspace {
    pub(super) fn render_welcome(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let weak = cx.weak_entity();
        let schematics = self.render_schematics(cx).into_any_element();
        let theme = cx.theme();
        let w = &self.welcome;
        let muted = theme.muted_foreground;
        let board = w.board;

        let templates = Template::ALL.into_iter().filter(|t| !DEMO || !matches!(t, Template::RustBlink | Template::Web | Template::Circuit)).enumerate().map(|(ix, t)| {
            let selected = t == w.template;
            v_flex()
                .id(("template", ix))
                .w(px(214.))
                .p_3()
                .gap_1()
                .rounded(theme.radius)
                .border_1()
                .cursor_pointer()
                .border_color(if selected { theme.primary } else { theme.border })
                .bg(if selected { theme.list_active } else { theme.colors.list })
                .hover(|d| d.bg(theme.list_hover))
                .child(div().font_weight(FontWeight::SEMIBOLD).child(t.name()))
                .child(div().text_xs().text_color(muted).child(t.description()))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.welcome.template = t;
                    this.welcome.board = t.board(this.welcome.board);
                    if DEMO {
                        // Visitors look at one after the other, without a robot to name.
                        this.welcome.name.update(cx, |i, cx| i.set_value(t.slug(), window, cx));
                    }
                    cx.notify();
                }))
        });

        let board_menu = Button::new("welcome-board")
            .outline()
            .icon(IconName::CircuitBoard)
            .label(board.name)
            .dropdown_caret(true)
            .dropdown_menu(move |menu, _, _| {
                BOARDS.iter().fold(menu, |menu, b| {
                    let weak = weak.clone();
                    // The ESP32 boards, a line, then those by Arduino.
                        menu.when(b.id == "arduino-uno", |m| m.separator()).item(PopupMenuItem::new(b.name).checked(b.id == board.id).on_click(move |_, _, cx| {
                        let _ = weak.update(cx, |this, cx| {
                            this.welcome.board = b;
                            cx.notify();
                        });
                    }))
                })
            });

        let recent = w.recent.iter().enumerate().map(|(ix, path)| {
            let open = path.clone();
            v_flex()
                .id(("recent", ix))
                .px_2()
                .py_1p5()
                .rounded(theme.radius)
                .cursor_pointer()
                .hover(|d| d.bg(theme.list_hover))
                .child(path.file_name().unwrap_or_default().to_string_lossy().into_owned())
                .child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .truncate()
                        .child(path.parent().map(|p| p.display().to_string()).unwrap_or_default()),
                )
                .on_click(cx.listener(move |this, _, window, cx| this.open_project(&open, window, cx)))
        });

        let label = |text: &'static str| div().w(px(80.)).flex_none().text_color(muted).child(text);
        let needs_espup = w.template == Template::RustBlink && board.chip.is_xtensa();

        div().flex_1().min_h_0().child(
            h_flex()
                .size_full()
                .items_start()
                .justify_center()
                .gap(px(56.))
                .px_8()
                .pt(px(64.))
                .overflow_y_scrollbar()
                .child(
                    v_flex()
                        .w(px(666.))
                        .flex_none()
                        .gap_6()
                        .child(div().text_2xl().font_weight(FontWeight::SEMIBOLD).child("What are you building?"))
                        .child(h_flex().flex_wrap().items_stretch().gap_3().children(templates))
                        .child(
                            v_flex()
                                .gap_3()
                                .child(
                                    h_flex().child(label("Board")).child(board_menu).child(
                                        div().pl_3().text_xs().text_color(muted).child(board.blurb),
                                    ),
                                )
                                .child(h_flex().child(label("Name")).child(div().w(px(260.)).child(Input::new(&w.name))))
                                .when(!DEMO, |d| d.child(
                                    h_flex()
                                        .child(label("Folder"))
                                        .child(div().max_w(px(420.)).truncate().child(w.parent.display().to_string()))
                                        .child(Button::new("parent").ghost().small().label("Change").on_click(cx.listener(
                                            |this, _, window, cx| {
                                                this.pick_folder(false, window, cx, |this, path, _, cx| {
                                                    this.welcome.parent = path;
                                                    cx.notify();
                                                })
                                            },
                                        ))),
                                ))
                                .when(needs_espup, |d| {
                                    d.child(div().text_xs().text_color(theme.warning).child(format!(
                                        "Rust on the {} needs Espressif's toolchain: cargo install espup && espup install. The ESP32-C3 works with standard Rust.",
                                        board.chip.name()
                                    )))
                                })
                                .child(h_flex().pt_2().child(label("")).child(
                                    Button::new("create").primary().label("Create project").on_click(
                                        cx.listener(|this, _, window, cx| this.create_project(window, cx)),
                                    ),
                                )),
                        )
                        .child(schematics),
                )
                .child(
                    v_flex()
                        .w(px(260.))
                        .flex_none()
                        .gap_3()
                        .pt_1()
                        .child(div().font_weight(FontWeight::SEMIBOLD).child("Continue"))
                        .when(!DEMO, |d| d.child(
                            Button::new("open")
                                .outline()
                                .icon(IconName::FolderOpen)
                                .label("Open folder")
                                .on_click(cx.listener(|this, _, window, cx| this.open_folder(&OpenFolder, window, cx))),
                        ))
                        .child(
                            div().text_xs().text_color(muted).child(if DEMO {
                                "Projects here are gone when you close or reload the page. The desktop app opens your own folders and works with real boards."
                            } else {
                                "Works with PlatformIO, Arduino sketches, ESP-IDF and Rust projects you already have."
                            }),
                        )
                        .children(recent),
                ),
        )
    }

    /// Circuits to draw and simulate, which need no project.
    fn render_schematics(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let card = |ix: usize, name: &'static str, about: &'static str, example: Option<&'static Example>| {
            v_flex()
                .id(("schematic", ix))
                .w(px(214.))
                .p_3()
                .gap_1()
                .rounded(theme.radius)
                .border_1()
                .cursor_pointer()
                .border_color(theme.border)
                .bg(theme.colors.list)
                .hover(|d| d.bg(theme.list_hover).border_color(theme.primary))
                .child(super::schematic::thumbnail(example, cx))
                .child(div().font_weight(FontWeight::SEMIBOLD).child(name))
                .child(div().text_xs().text_color(muted).child(about))
                .on_click(cx.listener(move |this, _, window, cx| this.new_schematic(example, window, cx)))
        };
        let examples = EXAMPLES.iter().enumerate().map(|(ix, e)| card(ix + 1, e.name, e.description, Some(e)));
        v_flex()
            .gap_3()
            .pt_4()
            .pb(px(64.))
            .child(
                h_flex().justify_between().child(div().text_lg().font_weight(FontWeight::SEMIBOLD).child("Or draw and simulate a circuit"))
                    .when(!DEMO, |d| d.child(Button::new("open-schematic").ghost().small().icon(IconName::CircuitBoard).label("Open schematic").on_click(cx.listener(|this, _, window, cx| this.pick_schematic(window, cx))))),
            )
            .child(h_flex().flex_wrap().items_stretch().gap_3().child(card(0, "Empty schematic", "Start with nothing and type the parts", None)).children(examples))
    }
}
