//! GUI-subsystem fake game (no console), like a real game. Use with `--window TITLE`.
#![cfg_attr(windows, windows_subsystem = "windows")]

fn main() {
    qs_testkit::fake_game_main();
}
