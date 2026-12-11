//! `include_dir!` does not tell cargo about files added to the embedded folders, so a new skill,
//! starter kit or bundle file would be silently missing from the binary until a clean build.
//! Directories passed to `rerun-if-changed` are scanned recursively by cargo.
fn main() {
    for dir in ["bundle", "starter", "skills", "testkits", "shaders"] {
        println!("cargo:rerun-if-changed={dir}");
    }
}
