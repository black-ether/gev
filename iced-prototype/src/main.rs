//! gev iced prototype (scratch): replicate Jo's report screenshot —
//! dark cards, bar charts, serif headline — plus the three things
//! revue could not do together: real image, charts, interaction.
//!
//! Run: cargo run --release
//! Drag the slider (PowerShell bar follows), toggle the checkbox,
//! click the button. Everything is typed Elm-style messages.

use iced::font::{Family, Weight};
use iced::widget::canvas::{self, Canvas, Frame, Geometry, Path, Stroke};
use iced::widget::{button, checkbox, column, container, image, row, slider, text, Space};
use iced::{mouse, Point, Rectangle, Renderer, Size};
use iced::{Background, Border, Color, Element, Font, Length, Task, Theme};

const BG: Color = Color::from_rgb8(0x05, 0x0b, 0x12);
const CARD: Color = Color::from_rgb8(0x0d, 0x1a, 0x24);
const CARD_BORDER: Color = Color::from_rgb8(0x1d, 0x33, 0x42);
const TRACK: Color = Color::from_rgb8(0x16, 0x2a, 0x38);
const GREEN: Color = Color::from_rgb8(0x3d, 0xd6, 0x8f);
const BLUE: Color = Color::from_rgb8(0x7d, 0xb8, 0xf0);
const FG: Color = Color::from_rgb8(0xe8, 0xf1, 0xf5);
const MUTED: Color = Color::from_rgb8(0x9f, 0xb4, 0xc0);

#[derive(Debug, Default, Clone, Copy, PartialEq)]
enum Screen {
    #[default]
    Cards,
    Diagram,
    Timeline,
}

#[derive(Default)]
struct State {
    screen: Screen,
    selected_node: Option<usize>,
    /// PowerShell share driven by the slider (starts at ~23.2%).
    ps_share: f32,
    show_caveats: bool,
    clicks: u32,
}

#[derive(Debug, Clone)]
enum Message {
    Show(Screen),
    NodeClicked(usize),
    Slider(f32),
    ToggleCaveats(bool),
    Clicked,
}

fn boot() -> (State, Task<Message>) {
    (
        State {
            screen: if std::env::args().any(|a| a == "--diagram") {
                Screen::Diagram
            } else if std::env::args().any(|a| a == "--timeline") {
                Screen::Timeline
            } else {
                Screen::Cards
            },
            selected_node: None,
            ps_share: 23.2,
            show_caveats: true,
            clicks: 0,
        },
        Task::none(),
    )
}

fn update(state: &mut State, message: Message) {
    match message {
        Message::Show(screen) => state.screen = screen,
        Message::NodeClicked(i) => state.selected_node = Some(i),
        Message::Slider(v) => state.ps_share = v,
        Message::ToggleCaveats(v) => state.show_caveats = v,
        Message::Clicked => state.clicks += 1,
    }
}

/// One labelled bar: label | track with filled portion | value.
fn bar<'a>(label: &'a str, sub: Option<&'a str>, pct: f32, color: Color, value: String) -> Element<'a, Message> {
    let filled = (pct.clamp(0.0, 100.0) * 10.0) as u16;
    let track = container(
        row![
            container(Space::new())
                .width(Length::FillPortion(filled.max(1)))
                .height(Length::Fill)
                .style(move |_| container::Style {
                    background: Some(Background::Color(color)),
                    border: Border {
                        radius: 7.0.into(),
                        ..Border::default()
                    },
                    ..container::Style::default()
                }),
            Space::new().width(Length::FillPortion(1000 - filled.min(999))),
        ]
        .height(Length::Fill),
    )
    .width(Length::Fill)
    .height(34)
    .style(|_| container::Style {
        background: Some(Background::Color(TRACK)),
        border: Border {
            radius: 7.0.into(),
            ..Border::default()
        },
        ..container::Style::default()
    });

    let label_col = match sub {
        Some(sub) => column![
            text(label).size(17).color(FG).font(bold()),
            text(sub).size(12).color(MUTED),
        ]
        .width(150),
        None => column![text(label).size(17).color(FG).font(bold())].width(150),
    };

    row![
        label_col,
        track,
        text(value).size(17).color(FG).font(bold()).width(90),
    ]
    .spacing(16)
    .align_y(iced::Alignment::Center)
    .into()
}

fn bold() -> Font {
    Font {
        weight: Weight::Bold,
        ..Font::DEFAULT
    }
}

fn card<'a>(title: &'a str, body: &'a str, bars: Vec<Element<'a, Message>>, caveat: &'a str, show_caveat: bool) -> Element<'a, Message> {
    let mut col = column![
        text(title).size(19).color(FG).font(bold()),
        text(body).size(15).color(MUTED),
    ]
    .spacing(14);
    for b in bars {
        col = col.push(b);
    }
    if show_caveat {
        col = col.push(text(caveat).size(13).color(MUTED));
    }
    container(col)
        .padding(26)
        .width(Length::Fill)
        .style(|_| container::Style {
            background: Some(Background::Color(CARD)),
            border: Border {
                color: CARD_BORDER,
                width: 1.0,
                radius: 16.0.into(),
            },
            ..container::Style::default()
        })
        .into()
}

fn view(state: &State) -> Element<'_, Message> {
    // Serif headline like the screenshot. Family::Serif resolves to a
    // system serif if the font database has one; a shipped app would
    // bundle the font file with .font(include_bytes!(...)).
    let headline = text("Corpus asymmetry: real, but only a proxy")
        .size(40)
        .color(FG)
        .font(Font {
            family: Family::Serif,
            weight: Weight::Bold,
            ..Font::DEFAULT
        });
    let subtitle = text(
        "Bash/Shell is roughly 2\u{2013}2.6\u{d7} more prevalent than PowerShell in the measurable proxies. \
         No public statistic quantifies docs/Q&A/trajectory shares \u{2014} that part is inference.",
    )
    .size(17)
    .color(MUTED);

    let left = card(
        "The Stack (BigCode, 2022)",
        "3.1 TB permissively-licensed code, 30 languages. Both shells are tiny next to Python (190.73 GB) and JavaScript (486.20 GB).",
        vec![
            bar("Shell", None, 100.0, GREEN, "8.69 GB".into()),
            bar("PowerShell", None, 38.8, BLUE, "3.37 GB".into()),
        ],
        "\u{2248}2.6\u{d7}. Caveats: permissive-licence filter, GitHub-only, 2022, \u{201c}Shell\u{201d} \u{2260} only Bash, and file bytes \u{2260} tokens seen after dedup/upsampling.",
        state.show_caveats,
    );
    let right = card(
        "Stack Overflow Developer Survey 2025",
        "Share of respondents who used each shell. The 2026 survey likewise ranks Bash/Shell 5th, PowerShell 9th.",
        vec![
            bar("Bash/Shell", None, 97.4, GREEN, "48.7%".into()),
            bar(
                "PowerShell",
                Some("secondary reporting \u{2014} less firmly sourced"),
                state.ps_share * 2.0,
                BLUE,
                format!("\u{2248}{:.1}%", state.ps_share),
            ),
        ],
        "Survey usage \u{2260} corpus volume, but the direction agrees.",
        state.show_caveats,
    );

    // Interactive strip: real image widget + slider + checkbox + button.
    let emblem = image(image::Handle::from_bytes(
        include_bytes!("../assets/gev-emblem.png").as_slice(),
    ))
    .width(56)
    .height(56);
    let controls = row![
        emblem,
        column![
            text(format!("PowerShell share: {:.1}%  (drag)", state.ps_share))
                .size(14)
                .color(FG),
            slider(0.0..=50.0, state.ps_share, Message::Slider).width(320),
        ]
        .spacing(6),
        checkbox(state.show_caveats).label("show caveats").on_toggle(Message::ToggleCaveats),
        button(text(format!("clicked {} times", state.clicks))).on_press(Message::Clicked),
    ]
    .spacing(28)
    .align_y(iced::Alignment::Center);

    let content = match state.screen {
        Screen::Cards => column![
            screen_switch(state.screen),
            headline,
            subtitle,
            row![left, right].spacing(22),
            controls,
        ]
        .spacing(24),
        Screen::Diagram => column![
            screen_switch(state.screen),
            Canvas::new(Diagram {
                selected: state.selected_node,
            })
            .width(Length::Fill)
            .height(700),
            text(match state.selected_node {
                Some(i) => format!("selected: {} (click another node)", NODES[i].title),
                None => "click a node".to_string(),
            })
            .size(15)
            .color(MUTED),
        ]
        .spacing(16),
        Screen::Timeline => column![
            screen_switch(state.screen),
            Canvas::new(Timeline)
                .width(Length::Fill)
                .height(700),
        ]
        .spacing(16),
    };

    container(content)
        .padding(36)
        .width(Length::Fill)
        .height(Length::Fill)
        .style(|_| container::Style {
            background: Some(Background::Color(BG)),
            ..container::Style::default()
        })
        .into()
}


fn screen_switch<'a>(screen: Screen) -> Element<'a, Message> {
    row![
        button(text("Cards")).on_press(Message::Show(Screen::Cards)),
        button(text("Diagram")).on_press(Message::Show(Screen::Diagram)),
        button(text("Timeline")).on_press(Message::Show(Screen::Timeline)),
        text(match screen {
            Screen::Cards => "report cards (screenshot replica)",
            Screen::Diagram => "tree diagram on canvas (click nodes)",
            Screen::Timeline => "session sequence diagram (curved/dashed arrows)",
        })
        .size(14)
        .color(MUTED),
    ]
    .spacing(12)
    .align_y(iced::Alignment::Center)
    .into()
}

// ---------------------------------------------------------------------
// Tree diagram (Jo's custody-registry screenshot) on iced canvas:
// elbow connectors, rounded nodes, legend, click-to-select.
// Coordinates are in a 1150x700 design space, scaled to fit.
// ---------------------------------------------------------------------

struct Node {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    title: &'static str,
    sub: &'static str,
    kind: Kind,
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Accepted,
    Scope,
    Neutral,
}

impl Kind {
    fn border(self) -> Color {
        match self {
            Kind::Accepted => Color::from_rgb8(0x1d, 0xb8, 0x5a),
            Kind::Scope => Color::from_rgb8(0xe8, 0x86, 0x0c),
            Kind::Neutral => Color::from_rgb8(0x5a, 0x5a, 0x5a),
        }
    }
    fn fill(self) -> Color {
        match self {
            Kind::Accepted => Color::from_rgb8(0x03, 0x1a, 0x0c),
            Kind::Scope => Color::from_rgb8(0x1d, 0x10, 0x02),
            Kind::Neutral => Color::from_rgb8(0x10, 0x10, 0x10),
        }
    }
    fn sub_color(self) -> Color {
        match self {
            Kind::Accepted => Color::from_rgb8(0x2e, 0xc4, 0x6b),
            Kind::Scope => Color::from_rgb8(0xf0, 0x8c, 0x1a),
            Kind::Neutral => FG,
        }
    }
}

const NODES: &[Node] = &[
    Node { x: 275.0, y: 10.0, w: 600.0, h: 95.0, title: "Shared custody registry", sub: "Accepted", kind: Kind::Accepted },
    Node { x: 40.0, y: 205.0, w: 470.0, h: 110.0, title: "Unix backend", sub: "Accepted", kind: Kind::Accepted },
    Node { x: 640.0, y: 205.0, w: 470.0, h: 110.0, title: "Windows backend", sub: "SE2b.1 \u{2014} Next", kind: Kind::Scope },
    Node { x: 380.0, y: 410.0, w: 360.0, h: 105.0, title: "Process supervision", sub: "Job Object", kind: Kind::Scope },
    Node { x: 770.0, y: 410.0, w: 340.0, h: 105.0, title: "Reader", sub: "Overlapped I/O", kind: Kind::Scope },
    Node { x: 240.0, y: 585.0, w: 820.0, h: 75.0, title: "Windows lease \u{2014} independent settlement", sub: "", kind: Kind::Neutral },
];

/// Elbow connector polylines in design coordinates.
const LINKS: &[&[(f32, f32)]] = &[
    // registry -> unix / windows
    &[(575.0, 105.0), (575.0, 160.0), (275.0, 160.0), (275.0, 205.0)],
    &[(575.0, 160.0), (875.0, 160.0), (875.0, 205.0)],
    // windows -> supervision / reader
    &[(875.0, 315.0), (875.0, 365.0), (560.0, 365.0), (560.0, 410.0)],
    &[(875.0, 365.0), (940.0, 365.0), (940.0, 410.0)],
    // supervision / reader -> lease
    &[(560.0, 515.0), (560.0, 550.0), (650.0, 550.0), (650.0, 585.0)],
    &[(940.0, 515.0), (940.0, 550.0), (650.0, 550.0)],
];

struct Diagram {
    selected: Option<usize>,
}

impl Diagram {
    fn scale(bounds: Rectangle) -> f32 {
        (bounds.width / 1150.0).min(bounds.height / 700.0)
    }
}

impl canvas::Program<Message> for Diagram {
    type State = ();

    fn update(
        &self,
        _state: &mut (),
        event: &canvas::Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<canvas::Action<Message>> {
        let canvas::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) = event
        else {
            return None;
        };
        let pos = cursor.position_in(bounds)?;
        let s = Self::scale(bounds);
        let (x, y) = (pos.x / s, pos.y / s);
        NODES
            .iter()
            .position(|n| x >= n.x && x <= n.x + n.w && y >= n.y && y <= n.y + n.h)
            .map(|i| canvas::Action::publish(Message::NodeClicked(i)).and_capture())
    }

    fn draw(
        &self,
        _state: &(),
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let mut frame = Frame::new(renderer, bounds.size());
        let s = Self::scale(bounds);
        frame.scale(s);

        // Connectors first, under the nodes.
        for link in LINKS {
            let path = Path::new(|p| {
                p.move_to(Point::new(link[0].0, link[0].1));
                for &(x, y) in &link[1..] {
                    p.line_to(Point::new(x, y));
                }
            });
            frame.stroke(
                &path,
                Stroke::default()
                    .with_color(Color::from_rgb8(0x66, 0x66, 0x66))
                    .with_width(2.0),
            );
        }

        for (i, node) in NODES.iter().enumerate() {
            let rect = Path::rounded_rectangle(
                Point::new(node.x, node.y),
                Size::new(node.w, node.h),
                16.0.into(),
            );
            frame.fill(&rect, node.kind.fill());
            let selected = self.selected == Some(i);
            frame.stroke(
                &rect,
                Stroke::default()
                    .with_color(if selected { FG } else { node.kind.border() })
                    .with_width(if selected { 4.0 } else { 2.0 }),
            );
            let cx = node.x + node.w / 2.0;
            let title_y = if node.sub.is_empty() {
                node.y + node.h / 2.0
            } else {
                node.y + node.h / 2.0 - 20.0
            };
            frame.fill_text(canvas::Text {
                content: node.title.to_string(),
                position: Point::new(cx, title_y),
                color: FG,
                size: 30.0.into(),
                font: bold(),
                align_x: iced::alignment::Horizontal::Center.into(),
                align_y: iced::alignment::Vertical::Center,
                ..canvas::Text::default()
            });
            if !node.sub.is_empty() {
                frame.fill_text(canvas::Text {
                    content: node.sub.to_string(),
                    position: Point::new(cx, node.y + node.h / 2.0 + 22.0),
                    color: node.kind.sub_color(),
                    size: 24.0.into(),
                    align_x: iced::alignment::Horizontal::Center.into(),
                    align_y: iced::alignment::Vertical::Center,
                    ..canvas::Text::default()
                });
            }
        }

        // Legend.
        for (x, color, label) in [
            (430.0, Kind::Accepted.border(), "Accepted"),
            (590.0, Kind::Scope.border(), "Implementation scope"),
        ] {
            frame.fill(
                &Path::circle(Point::new(x, 685.0), 6.0),
                color,
            );
            frame.fill_text(canvas::Text {
                content: label.to_string(),
                position: Point::new(x + 14.0, 685.0),
                color: MUTED,
                size: 17.0.into(),
                align_y: iced::alignment::Vertical::Center,
                ..canvas::Text::default()
            });
        }

        vec![frame.into_geometry()]
    }
}


// ---------------------------------------------------------------------
// Session sequence diagram (Jo's challenging one): lifelines, event
// dots, curved solid/dashed arrows with arrowheads. Quadratic bezier
// per arrow; arrowhead is a triangle aligned to the curve tangent
// at its end (direction from control point to end point).
// ---------------------------------------------------------------------

struct Timeline;

const TEAL: Color = Color::from_rgb8(0x0e, 0x9b, 0x8a);
const DOT: Color = Color::from_rgb8(0x5f, 0x74, 0x8c);

/// (from, control, to, label, label_pos, dashed)
const ARROWS: &[((f32, f32), (f32, f32), (f32, f32), &str, (f32, f32), bool)] = &[
    ((206.0, 300.0), (377.0, 165.0), (549.0, 300.0), "Spawn", (377.0, 205.0), false),
    ((206.0, 600.0), (360.0, 520.0), (549.0, 450.0), "Observe", (300.0, 470.0), true),
    ((601.0, 600.0), (772.0, 465.0), (944.0, 600.0), "Delegate", (772.0, 505.0), false),
];

impl canvas::Program<Message> for Timeline {
    type State = ();

    fn draw(
        &self,
        _state: &(),
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let mut frame = Frame::new(renderer, bounds.size());
        frame.scale(Diagram::scale(bounds));
        // black backdrop like the screenshot
        frame.fill(
            &Path::rectangle(Point::new(0.0, 0.0), Size::new(1150.0, 700.0)),
            Color::BLACK,
        );

        let sessions = [(180.0, "Session A"), (575.0, "Session B"), (970.0, "Session C")];
        let rows = [150.0, 300.0, 450.0, 600.0];

        // Lifelines.
        for (x, _) in sessions {
            frame.stroke(
                &Path::line(Point::new(x, 110.0), Point::new(x, 640.0)),
                Stroke::default()
                    .with_color(Color::from_rgb8(0x33, 0x33, 0x33))
                    .with_width(5.0),
            );
        }

        // Arrows under the dots.
        for &(from, ctrl, to, label, label_pos, dashed) in ARROWS {
            let curve = Path::new(|p| {
                p.move_to(Point::new(from.0, from.1));
                p.quadratic_curve_to(Point::new(ctrl.0, ctrl.1), Point::new(to.0, to.1));
            });
            let mut stroke = Stroke::default().with_color(TEAL).with_width(4.0);
            if dashed {
                stroke.line_dash = canvas::LineDash {
                    segments: &[12.0, 10.0],
                    offset: 0,
                };
            }
            frame.stroke(&curve, stroke);

            // Arrowhead: triangle pointing along ctrl -> to tangent.
            let (dx, dy) = (to.0 - ctrl.0, to.1 - ctrl.1);
            let len = (dx * dx + dy * dy).sqrt();
            let (ux, uy) = (dx / len, dy / len);
            let (px, py) = (-uy, ux);
            let tip = Point::new(to.0, to.1);
            let base = Point::new(to.0 - ux * 42.0, to.1 - uy * 42.0);
            let head = Path::new(|p| {
                p.move_to(tip);
                p.line_to(Point::new(base.x + px * 20.0, base.y + py * 20.0));
                p.line_to(Point::new(base.x - px * 20.0, base.y - py * 20.0));
                p.close();
            });
            frame.fill(&head, TEAL);

            frame.fill_text(canvas::Text {
                content: label.to_string(),
                position: Point::new(label_pos.0, label_pos.1),
                color: TEAL,
                size: 27.0.into(),
                align_x: iced::alignment::Horizontal::Center.into(),
                align_y: iced::alignment::Vertical::Center,
                ..canvas::Text::default()
            });
        }

        // Headers and event dots on top.
        for (x, name) in sessions {
            frame.fill_text(canvas::Text {
                content: name.to_string(),
                position: Point::new(x, 45.0),
                color: FG,
                size: 38.0.into(),
                font: bold(),
                align_x: iced::alignment::Horizontal::Center.into(),
                align_y: iced::alignment::Vertical::Center,
                ..canvas::Text::default()
            });
            for y in rows {
                frame.fill(&Path::circle(Point::new(x, y), 26.0), DOT);
            }
        }

        vec![frame.into_geometry()]
    }
}

fn main() -> iced::Result {
    iced::application(boot, update, view)
        .title("gev — iced prototype")
        .window_size((1280.0, 860.0))
        .theme(|_: &State| Theme::Dark)
        .run()
}
