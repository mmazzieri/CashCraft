// The commit the build comes from, which the window title shows next to the version.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rustc-env=CASHCRAFT_COMMIT={}", commit());
}

/// The short commit this build comes from, which the window title shows next to the version;
/// empty when git or the repository is missing, as in a source archive. The build script runs
/// again when HEAD moves: a checkout changes HEAD, a commit changes the branch it names.
fn commit() -> String {
    let git = |args: &[&str]| -> String {
        std::process::Command::new("git")
            .args(args)
            .output()
            .ok()
            .filter(|out| out.status.success())
            .and_then(|out| String::from_utf8(out.stdout).ok())
            .map(|text| text.trim().to_owned())
            .unwrap_or_default()
    };
    // Sources outside a repository of their own, such as an archive unpacked inside another
    // repository, have no commit: git would otherwise answer for the repository around them.
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    if !root.join(".git").exists() {
        return String::new();
    }
    for name in ["HEAD", "packed-refs"] {
        let path = git(&["rev-parse", "--git-path", name]);
        // A path that does not exist would make the script run at every build.
        if !path.is_empty() && std::path::Path::new(&path).exists() {
            println!("cargo:rerun-if-changed={path}");
        }
    }
    // A commit moves the branch HEAD names. A branch kept only in packed-refs gets a file of its
    // own at the next commit, so while that file is missing the nearest folder under refs that
    // exists is watched, for the file appearing.
    let branch = git(&["symbolic-ref", "-q", "HEAD"]);
    let refs = git(&["rev-parse", "--git-path", "refs"]);
    if !branch.is_empty() && !refs.is_empty() {
        let refs = std::path::PathBuf::from(refs);
        let mut watch = std::path::PathBuf::from(git(&["rev-parse", "--git-path", &branch]));
        while !watch.exists() && watch.starts_with(&refs) && watch != refs {
            watch.pop();
        }
        if watch.exists() && watch.starts_with(&refs) {
            println!("cargo:rerun-if-changed={}", watch.display());
        }
    }
    git(&["rev-parse", "--short=7", "HEAD"])
}
