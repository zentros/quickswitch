//! Prints sound outputs, the volume and the controller battery: `cargo run -p qs-platform-windows --example devices`.
fn main() {
    #[cfg(windows)]
    {
        use qs_platform_windows::{audio, battery};
        println!("outputs: {:?}", audio::outputs());
        println!("volume: {:?}", audio::volume());
        println!("controller battery: {:?}", battery::controller());
    }
}
