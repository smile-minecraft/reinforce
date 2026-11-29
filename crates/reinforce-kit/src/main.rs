//! Thin entry point: all behaviour lives in the library so tests can drive it.

fn main() {
    std::process::exit(reinforce_kit::cli::run());
}
