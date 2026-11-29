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

#[test]
fn checks_modern_and_legacy_macho_platform_commands() {
    use object::macho::*;

    let temp = tempfile::tempdir().unwrap();
    let host = temp.path().join("arm64-host");
    for (name, command, supported) in [
        (
            "macOS",
            &[LC_BUILD_VERSION.0, 24, PLATFORM_MACOS.0, 0, 0, 0][..],
            true,
        ),
        (
            "iOS",
            &[LC_BUILD_VERSION.0, 24, PLATFORM_IOS.0, 0, 0, 0],
            false,
        ),
        ("LegacyMac", &[LC_VERSION_MIN_MACOSX.0, 16, 0, 0], true),
        ("LegacyPhone", &[LC_VERSION_MIN_IPHONEOS.0, 16, 0, 0], false),
    ] {
        let header = [
            MH_MAGIC_64,
            CPU_TYPE_ARM64.0,
            CPU_SUBTYPE_ARM64_ALL.0,
            MH_EXECUTE.0,
            1,
            command.len() as u32 * 4,
            0,
            0,
        ];
        let bytes: Vec<u8> = header
            .iter()
            .chain(command)
            .flat_map(|word| word.to_le_bytes())
            .collect();
        fs::write(&host, bytes).unwrap();
        let output = temp.path().join(format!("{name}.app"));
        let result = pack_with_host(APPLICATION, &output, "macos-arm64", &[], &host);
        let stderr = String::from_utf8_lossy(&result.stderr);
        assert_eq!(result.status.success(), supported, "{name}: {stderr}");
        assert_eq!(output.exists(), supported);
        if !supported {
            assert!(stderr.contains("does not target macOS"), "{stderr}");
        }
    }
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
fn checks_linux_elf_os_abi() {
    use object::elf::{ELFOSABI_FREEBSD, ELFOSABI_LINUX, ELFOSABI_SYSV, Ident};

    let temp = tempfile::tempdir().unwrap();
    let host = temp.path().join("host");
    let mut bytes = fs::read(std::env::current_exe().unwrap()).unwrap();
    for (abi, supported) in [
        (ELFOSABI_SYSV, true),
        (ELFOSABI_LINUX, true),
        (ELFOSABI_FREEBSD, false),
    ] {
        bytes[std::mem::offset_of!(Ident, os_abi)] = abi.0;
        fs::write(&host, &bytes).unwrap();
        let output = temp.path().join(format!("Counter-{abi}"));
        let result = pack_with_host(APPLICATION, &output, "linux-x86-64", &[], &host);
        let stderr = String::from_utf8_lossy(&result.stderr);
        assert_eq!(result.status.success(), supported, "OS/ABI {abi}: {stderr}");
        assert_eq!(output.exists(), supported);
        if !supported {
            assert!(stderr.contains("does not target Linux"), "{stderr}");
        }
    }
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
fn checks_system_v_elf_interpreters_and_platform_notes() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("host.S");
    let host = temp.path().join("host");
    for (name, interpreter, platform_note, supported) in [
        ("Static", None, None, true),
        ("Musl", Some("/lib/ld-musl-x86_64.so.1"), None, true),
        ("Custom", Some("/opt/publisher/lib/loader"), None, true),
        ("NetBSD", Some("/libexec/ld.elf_so"), None, false),
        ("Android", Some("/system/bin/linker64"), None, false),
        ("StaticNetBSD", None, Some(("NetBSD", 999000000)), false),
        ("StaticAndroid", None, Some(("Android", 35)), false),
        ("GnuLinux", None, Some(("GNU", 0)), true),
        ("GnuFreeBSD", None, Some(("GNU", 3)), false),
    ] {
        let mut assembly = String::from(".text\n.global _start\n_start: ret\n");
        if let Some((owner, os)) = platform_note {
            let descriptor = if owner == "GNU" {
                format!("{os},0,0,0")
            } else {
                os.to_string()
            };
            assembly.push_str(&format!(
                ".section .note.platform,\"a\",@note\n.balign 4\n.long 2f-1f,4f-3f,1\n\
                 1: .asciz \"{owner}\"\n2: .balign 4\n3: .long {descriptor}\n4:\n"
            ));
        }
        fs::write(&source, assembly).unwrap();
        let mut cc = Command::new("cc");
        cc.arg("-nostdlib");
        if let Some(path) = interpreter {
            cc.arg("-pie").arg(format!("-Wl,--dynamic-linker,{path}"));
        } else {
            cc.args(["-static", "-no-pie"]);
        }
        assert!(
            cc.arg(&source)
                .arg("-o")
                .arg(&host)
                .status()
                .unwrap()
                .success()
        );
        let output = temp.path().join(name);
        let result = pack_with_host(APPLICATION, &output, "linux-x86-64", &[], &host);
        let stderr = String::from_utf8_lossy(&result.stderr);
        assert_eq!(result.status.success(), supported, "{name}: {stderr}");
        assert_eq!(output.exists(), supported);
        if !supported {
            assert!(stderr.contains("does not target Linux"), "{stderr}");
        }
    }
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

#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
#[test]
fn preserves_readonly_hosts_and_removes_their_failed_staging_directories() {
    let temp = tempfile::tempdir().unwrap();
    let host = temp.path().join("host.exe");
    fs::copy(std::env::current_exe().unwrap(), &host).unwrap();
    let original = host.metadata().unwrap().permissions();
    let mut readonly = original.clone();
    readonly.set_readonly(true);
    fs::set_permissions(&host, readonly).unwrap();

    let dist = temp.path().join("dist");
    fs::create_dir(&dist).unwrap();
    let output = dist.join("Counter");
    let run = |target| pack_with_host(APPLICATION, &output, target, &[], &host);
    let rejected = run("linux-x86-64");
    assert!(!rejected.status.success());
    assert!(String::from_utf8_lossy(&rejected.stderr).contains("requested OS and architecture"));
    // pack_with_host writes Counter.wasm alongside the requested output.
    assert!(output.with_extension("wasm").is_file());
    assert_eq!(fs::read_dir(&dist).unwrap().count(), 1);

    let accepted = run("windows-x86-64");
    assert!(
        accepted.status.success(),
        "{}",
        String::from_utf8_lossy(&accepted.stderr)
    );
    let executable = output.join("omochi-app.exe");
    assert!(executable.metadata().unwrap().permissions().readonly());
    let collision = run("windows-x86-64");
    assert!(!collision.status.success());
    assert!(String::from_utf8_lossy(&collision.stderr).contains("output already exists"));
    assert_eq!(fs::read_dir(&dist).unwrap().count(), 2);
    assert!(host.metadata().unwrap().permissions().readonly());
    assert!(executable.metadata().unwrap().permissions().readonly());

    fs::set_permissions(&host, original.clone()).unwrap();
    fs::set_permissions(&executable, original).unwrap();
}

#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
#[test]
fn checks_windows_pe_subsystem() {
    use object::pe::{
        IMAGE_SUBSYSTEM_EFI_APPLICATION, IMAGE_SUBSYSTEM_WINDOWS_CUI, IMAGE_SUBSYSTEM_WINDOWS_GUI,
        ImageDosHeader, ImageNtHeaders64,
    };

    let temp = tempfile::tempdir().unwrap();
    let host = temp.path().join("host.exe");
    let mut bytes = fs::read(std::env::current_exe().unwrap()).unwrap();
    let header = ImageDosHeader::parse(bytes.as_slice())
        .unwrap()
        .nt_headers_offset() as usize;
    let offset = header + std::mem::offset_of!(ImageNtHeaders64, optional_header.subsystem);
    for (subsystem, supported) in [
        (IMAGE_SUBSYSTEM_WINDOWS_GUI, true),
        (IMAGE_SUBSYSTEM_WINDOWS_CUI, true),
        (IMAGE_SUBSYSTEM_EFI_APPLICATION, false),
    ] {
        bytes[offset..offset + 2].copy_from_slice(&subsystem.0.to_le_bytes());
        fs::write(&host, &bytes).unwrap();
        let output = temp.path().join(format!("Counter-{subsystem}"));
        let result = pack_with_host(APPLICATION, &output, "windows-x86-64", &[], &host);
        let stderr = String::from_utf8_lossy(&result.stderr);
        assert_eq!(
            result.status.success(),
            supported,
            "subsystem {subsystem}: {stderr}"
        );
        assert_eq!(output.exists(), supported);
        if !supported {
            assert!(stderr.contains("does not target Windows"), "{stderr}");
        }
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
