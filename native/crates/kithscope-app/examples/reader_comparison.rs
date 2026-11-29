//! Synthetic Mac experiment. Run via native/tools/visual-review/reader-comparison/run.py.
#[cfg(target_os = "macos")]
#[path = "../../../tools/visual-review/reader-comparison/comparison.rs"]
mod comparison;
#[cfg(target_os = "macos")]
#[path = "../../../tools/visual-review/reader-comparison/appkit_reference.rs"]
mod native_log_reader;

#[cfg(target_os = "macos")]
#[path = "../src/log_reader.rs"]
mod log_reader;
#[cfg(target_os = "macos")]
#[path = "../src/log_rotor.rs"]
mod log_rotor;

#[cfg(target_os = "macos")]
fn main() -> std::process::ExitCode {
    comparison::run()
}
#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("The reference reader requires AppKit.");
}
