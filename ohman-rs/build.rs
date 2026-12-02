// Neutralised in the limiter project's COPY of ohman-rs (the original in "Project Rust Convert" is unchanged).
// The original build script embeds an icon and an administrator manifest, which would clash with the limiter's own
// resources (gui\build.rs) when this crate is linked as a library. The engine itself needs nothing from it.
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
}
