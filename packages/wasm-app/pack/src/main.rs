use anyhow::{Context, Result, ensure};
use clap::{Parser, Subcommand, ValueEnum};
use object::elf::{ELF_NOTE_GNU, ELF_NOTE_OS_LINUX, ELFOSABI_LINUX, ELFOSABI_SYSV, NT_GNU_ABI_TAG};
use object::macho::{LC_VERSION_MIN_MACOSX, PLATFORM_MACOS};
use object::pe::{IMAGE_SUBSYSTEM_WINDOWS_CUI, IMAGE_SUBSYSTEM_WINDOWS_GUI};
use object::read::elf::{ElfFile64, ProgramHeader};
use object::read::macho::{
    FatArch, FatArch32, FatArch64, LoadCommandVariant, MachOFatFile, MachOFile64,
};
use object::{Architecture, FileKind, Object, ObjectKind, ObjectSegment, SegmentFlags};
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::{Path, PathBuf},
};

#[derive(Parser)]
#[command(version)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Package one Wasm component alongside a native Omochi GUI host.
    Pack {
        component: PathBuf,
        /// An omochi-app-host executable built for the selected target.
        #[arg(long)]
        host: PathBuf,
        #[arg(long, value_enum)]
        target: Target,
        /// A new distribution directory (.app on macOS).
        #[arg(long)]
        output: PathBuf,
        /// Stable reverse-DNS identifier for a macOS app (defaults to one derived from its name).
        #[arg(long)]
        bundle_id: Option<String>,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum Target {
    LinuxX86_64,
    WindowsX86_64,
    MacosArm64,
}

fn arm64_slice<F: FatArch>(bytes: &[u8]) -> Result<&[u8]> {
    let universal = MachOFatFile::<F>::parse(bytes)?;
    let arch = universal
        .arches()
        .iter()
        .find(|arch| arch.architecture() == Architecture::Aarch64)
        .context("macOS host has no arm64 slice")?;
    Ok(arch.data(bytes)?)
}

fn supports_macos(file: &MachOFile64<'_>) -> Result<bool> {
    let mut commands = file.macho_load_commands()?;
    let mut has_platform = false;
    while let Some(command) = commands.next()? {
        let is_macos = match command.variant()? {
            LoadCommandVariant::BuildVersion(version, _) => {
                version.platform.get(file.endian()) == PLATFORM_MACOS
            }
            LoadCommandVariant::VersionMin(version) => {
                version.cmd.get(file.endian()) == LC_VERSION_MIN_MACOSX
            }
            _ => continue,
        };
        if is_macos {
            return Ok(true);
        }
        has_platform = true;
    }
    // Older Mach-O files can omit deployment platform commands entirely.
    Ok(!has_platform)
}

fn supports_linux(file: &ElfFile64<'_>) -> Result<bool> {
    if !file.is_little_endian()
        || !matches!(
            file.elf_header().e_ident.os_abi,
            ELFOSABI_SYSV | ELFOSABI_LINUX
        )
    {
        return Ok(false);
    }
    let endian = file.endian();
    for header in file.elf_program_headers() {
        // System V is also used on other OSes. Check their explicit loader paths,
        // leaving distributions free to relocate or replace the Linux loader.
        if matches!(
            header.interpreter(endian, file.data())?,
            Some(
                b"/libexec/ld.elf_so"
                    | b"/libexec/ld-elf.so.1"
                    | b"/usr/libexec/ld.so"
                    | b"/lib/amd64/ld.so.1"
                    | b"/usr/lib/amd64/ld.so.1"
                    | b"/system/bin/linker64"
                    | b"/apex/com.android.runtime/bin/linker64"
            )
        ) {
            return Ok(false);
        }
        if let Some(notes) = header.notes(endian, file.data())? {
            for note in notes {
                let note = note?;
                match (note.name(), note.n_type(endian)) {
                    (ELF_NOTE_GNU, NT_GNU_ABI_TAG)
                        if !note.desc().starts_with(&ELF_NOTE_OS_LINUX.to_le_bytes()) =>
                    {
                        return Ok(false);
                    }
                    (
                        b"NetBSD" | b"FreeBSD" | b"OpenBSD" | b"DragonFly" | b"Android",
                        object::elf::NoteType(1),
                    ) => {
                        return Ok(false);
                    }
                    _ => {}
                }
            }
        }
    }
    Ok(true)
}

impl Target {
    fn executable(self) -> &'static str {
        match self {
            Self::LinuxX86_64 => "omochi-app",
            Self::WindowsX86_64 => "omochi-app.exe",
            Self::MacosArm64 => "Contents/MacOS/omochi-app",
        }
    }

    fn check_host(self, path: &Path) -> Result<()> {
        let bytes = fs::read(path)?;
        let bytes = bytes.as_slice();
        let executable_bytes = match (self, FileKind::parse(bytes)?) {
            (Self::MacosArm64, FileKind::MachOFat32) => arm64_slice::<FatArch32>(bytes)?,
            (Self::MacosArm64, FileKind::MachOFat64) => arm64_slice::<FatArch64>(bytes)?,
            _ => bytes,
        };
        let file = object::File::parse(executable_bytes)?;
        let architecture = match self {
            Self::LinuxX86_64 | Self::WindowsX86_64 => Architecture::X86_64,
            Self::MacosArm64 => Architecture::Aarch64,
        };
        ensure!(
            file.architecture() == architecture,
            "host does not match the requested architecture"
        );
        let executable = match (self, &file) {
            (Self::LinuxX86_64, object::File::Elf64(elf)) => {
                ensure!(supports_linux(elf)?, "host does not target Linux");
                let entry = file.entry();
                let has_entry = file.segments().any(|segment| {
                    matches!(segment.flags(), SegmentFlags::Elf { p_flags, .. } if p_flags.contains(object::elf::PF_X))
                        && entry.checked_sub(segment.address()).is_some_and(|offset| offset < segment.file_range().1)
                });
                // ELF uses ET_DYN for position-independent executables and shared libraries.
                matches!(file.kind(), ObjectKind::Executable | ObjectKind::Dynamic)
                    && entry != 0
                    && has_entry
            }
            (Self::WindowsX86_64, object::File::Pe64(pe)) => {
                let subsystem = pe
                    .nt_headers()
                    .optional_header
                    .subsystem
                    .get(object::LittleEndian);
                ensure!(
                    matches!(
                        subsystem,
                        IMAGE_SUBSYSTEM_WINDOWS_GUI | IMAGE_SUBSYSTEM_WINDOWS_CUI
                    ),
                    "host does not target Windows GUI or console"
                );
                file.kind() == ObjectKind::Executable
            }
            (Self::MacosArm64, object::File::MachO64(macho)) => {
                ensure!(supports_macos(macho)?, "host does not target macOS");
                file.kind() == ObjectKind::Executable
            }
            _ => anyhow::bail!("host does not match the requested OS and architecture"),
        };
        ensure!(executable, "host must be a runnable executable");
        Ok(())
    }
}

fn macos_bundle_id(output: &Path, requested: Option<&str>) -> Result<String> {
    ensure!(
        output.extension().is_some_and(|s| s == "app"),
        "macOS output must have the .app extension"
    );
    if let Some(id) = requested {
        ensure!(
            id.contains('.')
                && id.split('.').all(|part| !part.is_empty()
                    && part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')),
            "--bundle-id must be a dotted identifier containing ASCII letters, digits or hyphens"
        );
        return Ok(id.to_owned());
    }
    let name = output
        .file_stem()
        .and_then(|s| s.to_str())
        .context("supply --bundle-id for a non-UTF-8 app name")?;
    let digest = format!("{:x}", Sha256::digest(name.as_bytes()));
    Ok(format!("fyi.omochi.app-{}", &digest[..32]))
}

fn pack(
    component: &Path,
    host: &Path,
    target: Target,
    output: &Path,
    bundle_id: Option<&str>,
) -> Result<()> {
    let plist = if matches!(target, Target::MacosArm64) {
        let id = macos_bundle_id(output, bundle_id)?;
        Some(include_str!("Info.plist").replace("BUNDLE_IDENTIFIER", &id))
    } else {
        ensure!(
            bundle_id.is_none(),
            "--bundle-id is only valid for a macOS target"
        );
        None
    };
    let bytes = fs::read(component)?;
    omochi_app_host::validate_component(&bytes)
        .context("component is incompatible with the omochi:app application host")?;

    let parent = output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let staging = tempfile::tempdir_in(parent)?;
    let binary = staging.path().join(target.executable());
    let binary_dir = binary.parent().context("missing binary directory")?;
    fs::create_dir_all(binary_dir)?;
    let publish = || -> Result<()> {
        fs::copy(host, &binary)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            // A shared host may have granted us read access only through its group or other bits.
            fs::set_permissions(&binary, fs::Permissions::from_mode(0o755))?;
        }
        target.check_host(&binary)?;
        fs::write(binary_dir.join("app.wasm"), &bytes)?;
        if let Some(plist) = plist {
            fs::write(staging.path().join("Contents/Info.plist"), plist)?;
        }
        ensure!(!output.try_exists()?, "output already exists");
        fs::rename(staging.path(), output)?;
        Ok(())
    };
    let result = publish();
    #[cfg(windows)]
    if let Err(error) = &result
        && let Ok(metadata) = binary.metadata()
    {
        let mut permissions = metadata.permissions();
        if permissions.readonly() {
            // Windows filesystems such as FAT require this before TempDir can remove the copy.
            permissions.set_readonly(false);
            fs::set_permissions(&binary, permissions).with_context(|| {
                format!(
                    "{error:#}; could not clear the staged host's read-only attribute for cleanup"
                )
            })?;
        }
    }
    result
}

fn main() -> Result<()> {
    let Command::Pack {
        component,
        host,
        target,
        output,
        bundle_id,
    } = Cli::parse().command;
    pack(&component, &host, target, &output, bundle_id.as_deref())
}
