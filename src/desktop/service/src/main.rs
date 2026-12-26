#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

fn main() {
    if let Err(err) = desktopctld::run() {
        eprintln!("error: {err}");
        std::process::exit(1);
    }
}
