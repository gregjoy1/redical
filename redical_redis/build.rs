use std::process::Command;

// Takes a semver string and converts it to an integer
// e.g. 0.2.1 -> 10200
// e.g. 1.2.3 -> 30201
fn convert_semver_to_integer(tag: String) -> u32 {
    let mut version = 0;
    let mut multiplier = 1;

    for part in tag.trim().split(".") {
        let part = part.parse::<u32>().unwrap_or(0);

        version += part * multiplier;
        multiplier *= 100;
    }

    version
}

// Runs git and returns its trimmed output, or None when git is missing or
// fails, for example when building outside a git checkout.
fn git(args: &[&str]) -> Option<String> {
    let output = Command::new("git").args(args).output().ok()?;

    if !output.status.success() {
        return None;
    }

    let stdout = String::from_utf8(output.stdout).ok()?;

    Some(stdout.trim().to_string())
}

// Without these lines cargo reruns this script only when a package file
// changes, so an incremental build keeps the GIT_SHA of an earlier commit.
// Asking git for each path keeps this working in worktrees, where branch refs
// live in the common git dir. Git prints paths relative to the package root,
// which is also how cargo reads them.
fn rerun_if_git_refs_change() {
    let mut git_refs = vec![
        String::from("HEAD"),
        String::from("packed-refs"),
        String::from("refs/tags"),
    ];

    if let Some(head_ref) = git(&["symbolic-ref", "-q", "HEAD"]) {
        git_refs.push(head_ref);
    }

    for git_ref in git_refs {
        if let Some(path) = git(&["rev-parse", "--git-path", &git_ref]) {
            println!("cargo:rerun-if-changed={path}");
        }
    }
}

// A source edit can make the checkout dirty, so cargo must rerun this script
// when the module's source changes. Cargo scans each directory for changes.
fn rerun_if_sources_change() {
    for path in ["src", "../redical_core/src", "../redical_ical/src"] {
        println!("cargo:rerun-if-changed={path}");
    }
}

// Two builds of the same commit with different uncommitted changes would share
// a SHA. The module skips the fast RDB load path for a SHA with this suffix.
// When git can't answer, the build counts as dirty.
fn dirty_suffix() -> &'static str {
    match git(&["status", "--porcelain", "--untracked-files=no"]) {
        Some(changes) if changes.is_empty() => "",
        _ => "-dirty",
    }
}

fn main() {
    rerun_if_git_refs_change();
    rerun_if_sources_change();

    // Expose GIT_SHA env var
    if let Some(sha) = git(&["rev-parse", "--short", "HEAD"]) {
        println!("cargo:rustc-env=GIT_SHA={sha}{}", dirty_suffix());
    }

    // Expose version via the latest git tag. The build doesn't fetch tags, so
    // the checkout must already have them. The release workflow fetches them.
    let git_tag = Command::new("git")
        .args(["describe", "--tags", "--abbrev=0"])
        .output();

    if let Ok(tag) = git_tag {
        let tag = String::from_utf8(tag.stdout).unwrap();
        println!("cargo:rustc-env=GIT_TAG={tag}");

        let module_version = convert_semver_to_integer(tag);
        println!("cargo:rustc-env=MODULE_VERSION={module_version}");
    }

    // Expose BUILD_DATE_STRING env var
    let build_date_string = Command::new("date")
        .args(["-u", "+%Y-%m-%dT%H:%M:%S %Z"])
        .output();

    if let Ok(date_string) = build_date_string {
        let date_string = String::from_utf8(date_string.stdout).unwrap();

        println!("cargo:rustc-env=BUILD_DATE_STRING={date_string}");
    }
}
