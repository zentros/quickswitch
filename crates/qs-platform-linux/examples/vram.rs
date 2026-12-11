//! Prints the GPU's video memory and, for each PID given, what it holds: `cargo run --example vram -- 1234`.
fn main() {
    #[cfg(target_os = "linux")]
    {
        use qs_platform_linux::gpu;
        println!("{:?}", gpu::memory());
        for a in std::env::args().skip(1) {
            if let Ok(pid) = a.parse::<u32>() {
                println!("pid {pid}: {:?} bytes", gpu::used_by(&[pid]));
            }
        }
    }
}
