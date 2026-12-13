use rune::{App, CloseResponse, raw_window_handle::RawWindowHandle};
use runeshot_platform_windows::LauncherSettingsSize;
use runeshot_ui::{SETTINGS_LAUNCHER_MIN_SIZE, State};

pub(super) fn configure(app: App<State>) -> App<State> {
    let main = app.handle();
    app.on_window(move |window| {
        let window = window.clone();
        main.update(move |state, _| {
            let mut session = None;
            state.set_launcher_settings_resize(move |open| {
                let _ = window.with_raw_handle(|raw| {
                    let RawWindowHandle::Win32(raw) = raw.as_raw() else {
                        return;
                    };
                    let result = if open {
                        if session.is_some() {
                            return;
                        }
                        LauncherSettingsSize::open(raw.hwnd, SETTINGS_LAUNCHER_MIN_SIZE)
                            .map(|size| session = Some(size))
                    } else if let Some(size) = session.take() {
                        size.restore(raw.hwnd)
                    } else {
                        return;
                    };
                    if let Err(error) = result {
                        eprintln!("ReClip could not resize the Settings launcher: {error}");
                    }
                });
            });
        });
    })
    .on_close_request(|state, _| {
        // Rune snapshots the live bounds before hiding or recreating a closed window.
        state.restore_launcher_window_size();
        CloseResponse::Close
    })
}
