//! Prints the games QS Launcher would show: `cargo run -p qs-library --example list`.
fn main() {
    for g in qs_library::scan(std::path::Path::new("library.toml")) {
        println!(
            "{:<10} {:<40} cover={} banner={} dir={}",
            g.id,
            g.title,
            g.cover.is_some(),
            g.banner.is_some(),
            g.install_dir.map(|d| d.display().to_string()).unwrap_or_default()
        );
    }
}
