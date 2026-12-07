//! Prints the games QS Launcher would show: `cargo run -p qs-library --example list`.
fn main() {
    let games = qs_library::scan(std::path::Path::new("library.toml"));
    for g in &games {
        println!(
            "{:<14} {:<40} installed={} cover={} genres={}",
            g.id,
            g.title,
            g.installed,
            g.cover.is_some(),
            g.genres.join(",")
        );
    }
    let installed = games.iter().filter(|g| g.installed).count();
    println!("{} games, {installed} installed", games.len());
    for d in qs_library::steam::downloads() {
        println!("downloading {d:?}");
    }
}
