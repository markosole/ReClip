use std::path::PathBuf;
use std::sync::mpsc;

use rune::{App, WindowSpec};
use runeshot_ui::ThemeMode;
use runeshot_ui::video_preview::{PreviewState, preview_spec, preview_visibility};

fn main() {
    let path = std::env::args_os()
        .nth(1)
        .map(PathBuf::from)
        .expect("recording fixture");
    let (send, _receive) = mpsc::channel();
    rune::run_windows_with_args(rune::RunOptions::default(), [], move |_| {
        let preview = App::new(preview_spec())
            .init(move || PreviewState::new(1, path, true, ThemeMode::Dark, send))
            .on_visibility(preview_visibility);
        [WindowSpec::from_app("recording-preview-probe", preview).boxed()]
    });
}
