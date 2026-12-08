// The commit a build came from, shared by the workspace's build scripts
// (`include!`d, so it needs no crate of its own): `LATCH_BUILD_COMMIT` when
// set (a container given only the source has no git), else HEAD's short
// hash with `-dirty` when a tracked file in the crate differs, else
// `unknown`. Asks Cargo to run the script again when the commit changes.

fn build_commit() -> String {
    println!("cargo:rerun-if-env-changed=LATCH_BUILD_COMMIT");
    let branch = git(&["rev-parse", "--symbolic-full-name", "HEAD"]);
    for name in ["HEAD", "index"].into_iter().chain(branch.as_deref()) {
        if let Some(path) = git(&["rev-parse", "--git-path", name]) {
            println!("cargo:rerun-if-changed={path}");
        }
    }
    std::env::var("LATCH_BUILD_COMMIT")
        .ok()
        .filter(|commit| !commit.is_empty())
        .or_else(git_commit)
        .unwrap_or_else(|| "unknown".to_string())
}

/// HEAD's short hash, plus `-dirty` if a tracked file in this crate differs.
fn git_commit() -> Option<String> {
    let commit = git(&["rev-parse", "--short=9", "HEAD"])?;
    let changes = git(&["status", "--porcelain", "--untracked-files=no", "--", "."])?;
    Some(if changes.is_empty() {
        commit
    } else {
        format!("{commit}-dirty")
    })
}

fn git(args: &[&str]) -> Option<String> {
    let output = std::process::Command::new("git").args(args).output().ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).trim().to_string())
}
