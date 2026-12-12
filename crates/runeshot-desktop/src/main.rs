#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![forbid(unsafe_code)]

fn main() {
    #[cfg(windows)]
    rune::set_app_icon_resource(1);

    runeshot_desktop::run();
}
