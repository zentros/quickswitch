//! Controller battery on Linux: the kernel lists a controller's battery with the PC's own in
//! `/sys/class/power_supply`, marked `scope = Device` (xpad, xpadneo, hid-sony, hid-playstation,
//! hid-nintendo, hid-steam do this).

use std::path::Path;

/// A controller's battery, in percent, and its name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Battery {
    pub name: String,
    pub percent: u8,
}

pub fn controller() -> Option<Battery> {
    controller_in(Path::new("/sys/class/power_supply"))
}

fn read(p: &Path) -> Option<String> {
    std::fs::read_to_string(p).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

/// The emptiest controller battery under `root` (the one to warn about).
fn controller_in(root: &Path) -> Option<Battery> {
    let mut found: Vec<Battery> = std::fs::read_dir(root)
        .ok()?
        .flatten()
        .filter_map(|e| {
            let d = e.path();
            if read(&d.join("scope")).as_deref() != Some("Device") {
                return None;
            }
            let percent = match read(&d.join("capacity")).and_then(|c| c.parse::<u8>().ok()) {
                Some(p) => p.min(100),
                // Some drivers only give a level.
                None => match read(&d.join("capacity_level"))?.as_str() {
                    "Full" => 100,
                    "High" => 80,
                    "Normal" => 50,
                    "Low" => 20,
                    "Critical" => 5,
                    _ => return None,
                },
            };
            // The device's own name: the battery's model, else the input device the driver made.
            let name = read(&d.join("model_name"))
                .or_else(|| {
                    let inputs = std::fs::read_dir(d.join("device/input")).ok()?;
                    inputs.flatten().find_map(|i| read(&i.path().join("name")))
                })
                .unwrap_or_else(|| "Controller".into());
            Some(Battery { name, percent })
        })
        .collect();
    found.sort_by_key(|b| b.percent);
    found.into_iter().next()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_emptiest_controller() {
        let root = tempfile::tempdir().unwrap();
        let add = |name: &str, files: &[(&str, &str)]| {
            let d = root.path().join(name);
            for (f, v) in files {
                let p = d.join(f);
                std::fs::create_dir_all(p.parent().unwrap()).unwrap();
                std::fs::write(p, format!("{v}\n")).unwrap();
            }
        };
        add("BAT0", &[("scope", "System"), ("capacity", "3")]);
        add(
            "ps-controller-battery-aa",
            &[("scope", "Device"), ("capacity", "60"), ("device/input/input9/name", "DualSense Wireless Controller")],
        );
        add(
            "xpadneo-bb",
            &[("scope", "Device"), ("capacity_level", "Low"), ("model_name", "Xbox Wireless Controller")],
        );
        add("hid-cc", &[("scope", "Device"), ("capacity_level", "Unknown")]);
        assert_eq!(controller_in(root.path()), Some(Battery { name: "Xbox Wireless Controller".into(), percent: 20 }));
        std::fs::remove_dir_all(root.path().join("xpadneo-bb")).unwrap();
        assert_eq!(
            controller_in(root.path()),
            Some(Battery { name: "DualSense Wireless Controller".into(), percent: 60 })
        );
    }
}
