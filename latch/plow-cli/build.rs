//! Records the commit this build came from, for `plow --version`
//! (`build-commit.rs`).

include!("../build-commit.rs");

fn main() {
    println!("cargo:rustc-env=PLOW_COMMIT={}", build_commit());
    // Run again when the source changes too, and only then.
    for path in [
        "build.rs",
        "../build-commit.rs",
        "Cargo.toml",
        "src",
        "tests",
    ] {
        println!("cargo:rerun-if-changed={path}");
    }
}
