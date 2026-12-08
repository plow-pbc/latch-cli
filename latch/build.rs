//! Records where this build came from, for `latch --version`: the commit
//! (`build-commit.rs`) and when it was built.

include!("build-commit.rs");

fn main() {
    let commit = build_commit();
    let built = jiff::Timestamp::now().strftime("%Y-%m-%d %H:%M UTC");
    println!("cargo:rustc-env=LATCH_COMMIT={commit}");
    println!("cargo:rustc-env=LATCH_BUILT={built}");

    // Run again when the source changes too, and only then.
    for path in [
        "build.rs",
        "build-commit.rs",
        "Cargo.toml",
        "Cargo.lock",
        "src",
        "tests",
    ] {
        println!("cargo:rerun-if-changed={path}");
    }
}
