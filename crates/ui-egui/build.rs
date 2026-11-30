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
    let mut watched = vec!["HEAD".to_owned(), "packed-refs".to_owned()];
    let branch = git(&["symbolic-ref", "-q", "HEAD"]);
    if !branch.is_empty() {
        watched.push(branch);
    }
    for name in watched {
        let path = git(&["rev-parse", "--git-path", &name]);
        // A path that does not exist would make the script run at every build.
        if !path.is_empty() && std::path::Path::new(&path).exists() {
            println!("cargo:rerun-if-changed={path}");
        }
    }
    git(&["rev-parse", "--short=7", "HEAD"])
}
