use std::{
    env,
    path::{Path, PathBuf},
    process::{Command, Output},
};

const CALCULATOR: &str = "tools/bash/build/release-version.sh";

fn main() {
    println!("cargo:rerun-if-env-changed=RADIANCE_BUILD_VERSION");
    let version = match env::var("RADIANCE_BUILD_VERSION") {
        Ok(version) if valid_release(&version) => version,
        Ok(_) => panic!("RADIANCE_BUILD_VERSION must be a YY.M.N release version"),
        Err(env::VarError::NotPresent) => checkout_version(),
        Err(error) => panic!("cannot read RADIANCE_BUILD_VERSION: {error}"),
    };
    println!("cargo:rustc-env=RADIANCE_EMBEDDED_VERSION={version}");
}

fn checkout_version() -> String {
    let manifest =
        PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("Cargo manifest directory"));
    let root = manifest.join("../..");
    let marker = root.join(".git");
    // Do not let Git discover an unrelated parent repository around an archive.
    if !marker.exists() {
        return "dev".into();
    }

    let calculator = root.join(CALCULATOR);
    watch(&calculator);
    if marker.is_file() {
        watch(&marker);
    }

    // Ask Git to resolve the private HEAD and the shared refs of a linked worktree.
    let paths = checked(
        git(
            &root,
            &[
                "rev-parse",
                "--path-format=absolute",
                "--git-path",
                "HEAD",
                "--git-path",
                "refs",
                "--git-path",
                "packed-refs",
                "--git-path",
                "shallow",
                "--git-path",
                "reftable",
                "--git-common-dir",
            ],
        ),
        "resolve Git metadata paths",
    );
    let paths = std::str::from_utf8(&paths.stdout).expect("Git metadata paths must be UTF-8");
    for path in paths.lines().take(5).map(Path::new) {
        if path.exists() {
            watch(path);
        }
    }
    if let Some(common) = paths.lines().nth(5) {
        let tables = Path::new(common).join("reftable");
        if tables.exists() {
            watch(&tables);
        }
    }

    // An initialized but unborn branch, like an archive, has no version to compute.
    let head = git(&root, &["symbolic-ref", "--quiet", "HEAD"]);
    if head.status.success() {
        let reference = std::str::from_utf8(&head.stdout)
            .expect("HEAD must be UTF-8")
            .trim_end();
        let refs = git(&root, &["for-each-ref", "--format=%(refname)", reference]);
        if refs.status.success()
            && refs.stderr.is_empty()
            && !refs
                .stdout
                .split(|&byte| byte == b'\n')
                .any(|entry| entry == reference.as_bytes())
        {
            return "dev".into();
        }
    }

    let output = checked(
        Command::new("bash")
            .arg(&calculator)
            .args(["--commit", "HEAD"])
            .current_dir(&root)
            .output()
            .expect("run the Radiance version calculator"),
        "calculate the version for HEAD",
    );
    let version = String::from_utf8(output.stdout).expect("version output must be UTF-8");
    let version = version.trim_end();
    assert!(
        valid_release(version),
        "invalid calculated Radiance version: {version:?}"
    );
    version.to_owned()
}

fn git(root: &Path, args: &[&str]) -> Output {
    Command::new("git")
        .args(args)
        .current_dir(root)
        .output()
        .expect("run Git for the Radiance version")
}

fn checked(output: Output, action: &str) -> Output {
    assert!(
        output.status.success(),
        "cannot {action}: {}",
        String::from_utf8_lossy(&output.stderr).trim()
    );
    output
}

fn watch(path: &Path) {
    println!("cargo:rerun-if-changed={}", path.display());
}

fn valid_release(value: &str) -> bool {
    let mut parts = value.split('.');
    let (Some(year), Some(month), Some(count), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return false;
    };
    year.len() == 2
        && year.bytes().all(|byte| byte.is_ascii_digit())
        && (1..=12).any(|value| month == value.to_string())
        && !count.is_empty()
        && !count.starts_with('0')
        && count.bytes().all(|byte| byte.is_ascii_digit())
}
