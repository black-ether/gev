fn main() {
    let target = std::env::var("TARGET").expect("Cargo supplies the build target");
    println!("cargo:rustc-env=GEV_BUILD_TARGET={target}");
}
