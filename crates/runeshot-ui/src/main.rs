#![forbid(unsafe_code)]

fn main() {
    rune::App::new(runeshot_ui::app_spec())
        .on_modifiers(runeshot_ui::State::canvas_modifiers_changed)
        .run();
}
