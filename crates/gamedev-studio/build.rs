fn main() {
    println!("cargo:rerun-if-changed=native/movie.m");
    println!("cargo:rerun-if-changed=native/scene_motion.m");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        cc::Build::new()
            .file("native/movie.m")
            .file("native/scene_motion.m")
            .flag("-fobjc-arc")
            .compile("mags_movie");
        for name in ["Foundation", "AVFoundation", "CoreMedia", "CoreGraphics"] {
            println!("cargo:rustc-link-lib=framework={name}");
        }
    }
}
