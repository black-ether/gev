//! gev iced prototype (scratch): replicate Jo's report screenshot —
//! dark cards, bar charts, serif headline — plus the three things
//! revue could not do together: real image, charts, interaction.
//!
//! Run: cargo run --release
//! Drag the slider (PowerShell bar follows), toggle the checkbox,
//! click the button. Everything is typed Elm-style messages.

use iced::font::{Family, Weight};
use iced::widget::{button, checkbox, column, container, image, row, slider, text, Space};
use iced::{Background, Border, Color, Element, Font, Length, Task, Theme};

const BG: Color = Color::from_rgb8(0x05, 0x0b, 0x12);
const CARD: Color = Color::from_rgb8(0x0d, 0x1a, 0x24);
const CARD_BORDER: Color = Color::from_rgb8(0x1d, 0x33, 0x42);
const TRACK: Color = Color::from_rgb8(0x16, 0x2a, 0x38);
const GREEN: Color = Color::from_rgb8(0x3d, 0xd6, 0x8f);
const BLUE: Color = Color::from_rgb8(0x7d, 0xb8, 0xf0);
const FG: Color = Color::from_rgb8(0xe8, 0xf1, 0xf5);
const MUTED: Color = Color::from_rgb8(0x9f, 0xb4, 0xc0);

#[derive(Default)]
struct State {
    /// PowerShell share driven by the slider (starts at ~23.2%).
    ps_share: f32,
    show_caveats: bool,
    clicks: u32,
}

#[derive(Debug, Clone)]
enum Message {
    Slider(f32),
    ToggleCaveats(bool),
    Clicked,
}

fn boot() -> (State, Task<Message>) {
    (
        State {
            ps_share: 23.2,
            show_caveats: true,
            clicks: 0,
        },
        Task::none(),
    )
}

fn update(state: &mut State, message: Message) {
    match message {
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

    let content = column![
        headline,
        subtitle,
        row![left, right].spacing(22),
        controls,
    ]
    .spacing(24);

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

fn main() -> iced::Result {
    iced::application(boot, update, view)
        .title("gev — iced prototype")
        .window_size((1280.0, 760.0))
        .theme(|_: &State| Theme::Dark)
        .run()
}
