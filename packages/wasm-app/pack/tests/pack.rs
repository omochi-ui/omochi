use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

const APPLICATION: &str = include_str!("fixtures/application.wat");

fn pack(wat: &str, output: &Path, target: &str, extra: &[&str]) -> Output {
    pack_with_host(
        wat,
        output,
        target,
        extra,
        &std::env::current_exe().unwrap(),
    )
}

fn pack_with_host(wat: &str, output: &Path, target: &str, extra: &[&str], host: &Path) -> Output {
    let input = output.with_extension("wasm");
    fs::write(&input, wat::parse_str(wat).unwrap()).unwrap();
    Command::new(env!("CARGO_BIN_EXE_omochi"))
        .arg("pack")
        .arg(input)
        .arg("--host")
        .arg(host)
        .args(["--target", target, "--output"])
        .arg(output)
        .args(extra)
        .output()
        .unwrap()
}

#[test]
fn rejects_missing_exports_and_incompatible_signatures_before_creating_output() {
    let temp = tempfile::tempdir().unwrap();
    let output = temp.path().join("Counter");
    let wrong_action = APPLICATION.replace(
        r#"(export "action" (func $action))"#,
        r#"(export "action" (func $initialize))"#,
    );
    for (component, reason) in [
        ("(component)", "no export"),
        (wrong_action.as_str(), "type-checking export"),
    ] {
        let result = pack(component, &output, "linux-x86-64", &[]);
        let stderr = String::from_utf8_lossy(&result.stderr);
        assert!(
            !result.status.success() && stderr.contains(reason),
            "{stderr}"
        );
        assert!(!output.exists());
    }
}

#[test]
fn packs_compatible_component_without_executing_its_start_function() {
    let temp = tempfile::tempdir().unwrap();
    let (target, name) = match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux", "x86_64") => ("linux-x86-64", "Counter"),
        ("windows", "x86_64") => ("windows-x86-64", "Counter"),
        ("macos", "aarch64") => ("macos-arm64", "Counter.app"),
        _ => return,
    };
    let result = pack(APPLICATION, &temp.path().join(name), target, &[]);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
#[test]
fn writes_stable_distinct_bundle_ids_and_preserves_the_publishers_id() {
    let temp = tempfile::tempdir().unwrap();
    let id = |parent: &str, name: &str, extra: &[&str]| {
        let parent = temp.path().join(parent);
        fs::create_dir_all(&parent).unwrap();
        let output = parent.join(name);
        let result = pack(APPLICATION, &output, "macos-arm64", extra);
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        let plist = Command::new("plutil")
            .args(["-extract", "CFBundleIdentifier", "raw", "-o", "-"])
            .arg(output.join("Contents/Info.plist"))
            .output()
            .unwrap();
        assert!(
            plist.status.success(),
            "{}",
            String::from_utf8_lossy(&plist.stderr)
        );
        String::from_utf8(plist.stdout).unwrap().trim().to_owned()
    };
    let counter = id("first", "Counter.app", &[]);
    assert_eq!(counter, id("release", "Counter.app", &[]));
    assert_ne!(counter, id("first", "Timer.app", &[]));
    assert_eq!(
        id(
            "release",
            "Timer.app",
            &["--bundle-id", "com.example.timer"]
        ),
        "com.example.timer"
    );
}

#[test]
fn rejects_invalid_bundle_ids_before_creating_output() {
    let temp = tempfile::tempdir().unwrap();
    let output = temp.path().join("Counter.app");
    let result = pack(
        APPLICATION,
        &output,
        "macos-arm64",
        &["--bundle-id", "app.<bad>"],
    );
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("--bundle-id"));
    assert!(!output.exists());
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
fn rejects_relocatable_and_shared_elf_hosts() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("host.c");
    fs::write(&source, "int answer(void) { return 42; }").unwrap();
    for (flag, name) in [("-c", "host.o"), ("-shared", "host.so")] {
        let host = temp.path().join(name);
        assert!(
            Command::new("cc")
                .arg(flag)
                .arg(&source)
                .arg("-o")
                .arg(&host)
                .status()
                .unwrap()
                .success()
        );
        let output = temp.path().join("Counter");
        let result = pack_with_host(APPLICATION, &output, "linux-x86-64", &[], &host);
        assert!(!result.status.success());
        assert!(String::from_utf8_lossy(&result.stderr).contains("runnable executable"));
        assert!(!output.exists());
    }
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
#[test]
fn packs_universal_host_with_arm64_slice_without_modifying_it() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("host.c");
    let host = temp.path().join("universal-host");
    fs::write(&source, "int main(void) { return 0; }").unwrap();
    assert!(
        Command::new("cc")
            .args(["-arch", "arm64", "-arch", "x86_64"])
            .arg(&source)
            .arg("-o")
            .arg(&host)
            .status()
            .unwrap()
            .success()
    );
    let output = temp.path().join("Counter.app");
    let result = pack_with_host(APPLICATION, &output, "macos-arm64", &[], &host);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(
        fs::read(host).unwrap(),
        fs::read(output.join("Contents/MacOS/omochi-app")).unwrap()
    );
}
