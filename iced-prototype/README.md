# gev-iced prototype (scratch, not production)

Replicates Jo's report screenshot (dark cards + bar charts) in iced
0.14 to judge whether iced can do HTML-like UI for gev: cards, bars,
image widget, slider/checkbox/button interaction.

    cargo run --release            # Cards screen
cargo run --release -- --diagram  # tree diagram screen

Left/Right not needed: drag the slider, toggle the checkbox, click
the button. The PowerShell bar follows the slider. Cards/Diagram
buttons switch screens; diagram nodes are click-to-select.
