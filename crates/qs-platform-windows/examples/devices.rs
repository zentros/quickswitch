//! Prints sound outputs, the volume and the controller battery: `cargo run -p qs-platform-windows --example devices`.
fn main() {
    #[cfg(windows)]
    {
        use qs_platform_windows::{audio, battery};
        println!("outputs: {:?}", audio::outputs());
        println!("volume: {:?}", audio::volume());
        println!("steam wrote: {:?}", qs_platform_windows::system::bytes_written_by("steam.exe"));
        println!("controller battery: {:?}", battery::controller());
        if std::env::args().any(|a| a == "kbd") {
            println!("keyboard: {:?}", qs_platform_windows::pointer::toggle_keyboard());
        }
    }
}
