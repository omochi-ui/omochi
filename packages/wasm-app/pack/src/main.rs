use anyhow::{Context, Result, ensure};
use clap::{Parser, Subcommand, ValueEnum};
use object::macho::{LC_VERSION_MIN_MACOSX, PLATFORM_MACOS};
use object::read::macho::{
    FatArch, FatArch32, FatArch64, LoadCommandVariant, MachOFatFile, MachOFile64,
};
use object::{
    Architecture, BinaryFormat, FileKind, Object, ObjectKind, ObjectSegment, SegmentFlags,
};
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
            LoadCommandVariant::BuildVersion(version) => {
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
        let expected = match self {
            Self::LinuxX86_64 => (BinaryFormat::Elf, Architecture::X86_64),
            Self::WindowsX86_64 => (BinaryFormat::Pe, Architecture::X86_64),
            Self::MacosArm64 => (BinaryFormat::MachO, Architecture::Aarch64),
        };
        ensure!(
            (file.format(), file.architecture()) == expected,
            "host does not match the requested OS and architecture"
        );
        let executable = match (file.format(), file.kind()) {
            // ELF uses ET_DYN for position-independent executables and shared libraries.
            (BinaryFormat::Elf, ObjectKind::Executable | ObjectKind::Dynamic) => {
                let entry = file.entry();
                entry != 0 && file.segments().any(|segment| {
                    matches!(segment.flags(), SegmentFlags::Elf { p_flags } if p_flags & object::elf::PF_X != 0)
                        && entry.checked_sub(segment.address()).is_some_and(|offset| offset < segment.file_range().1)
                })
            }
            (_, kind) => kind == ObjectKind::Executable,
        };
        ensure!(executable, "host must be a runnable executable");
        if matches!(self, Self::MacosArm64) {
            let object::File::MachO64(macho) = file else {
                anyhow::bail!("macOS host must be a 64-bit Mach-O executable");
            };
            ensure!(supports_macos(&macho)?, "host does not target macOS");
        }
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
    target.check_host(host)?;

    let parent = output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let staging = tempfile::tempdir_in(parent)?;
    let binary = staging.path().join(target.executable());
    let binary_dir = binary.parent().context("missing binary directory")?;
    fs::create_dir_all(binary_dir)?;
    fs::copy(host, &binary)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&binary, fs::Permissions::from_mode(0o755))?;
    }
    fs::write(binary_dir.join("app.wasm"), &bytes)?;
    if let Some(plist) = plist {
        fs::write(staging.path().join("Contents/Info.plist"), plist)?;
    }
    ensure!(!output.try_exists()?, "output already exists");
    fs::rename(staging.path(), output)?;
    Ok(())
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
