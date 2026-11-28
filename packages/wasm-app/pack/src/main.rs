use anyhow::{Context, Result, ensure};
use clap::{Parser, Subcommand, ValueEnum};
use object::{Architecture, BinaryFormat, Object};
use std::{
    fs,
    io::Read,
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
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum Target {
    LinuxX86_64,
    WindowsX86_64,
    MacosArm64,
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
        let file = object::File::parse(bytes.as_slice())?;
        let expected = match self {
            Self::LinuxX86_64 => (BinaryFormat::Elf, Architecture::X86_64),
            Self::WindowsX86_64 => (BinaryFormat::Pe, Architecture::X86_64),
            Self::MacosArm64 => (BinaryFormat::MachO, Architecture::Aarch64),
        };
        ensure!(
            (file.format(), file.architecture()) == expected,
            "host does not match the requested OS and architecture"
        );
        Ok(())
    }
}

fn pack(component: &Path, host: &Path, target: Target, output: &Path) -> Result<()> {
    let mut header = [0; 8];
    fs::File::open(component)?.read_exact(&mut header)?;
    ensure!(&header == b"\0asm\x0d\0\x01\0", "expected a Wasm component");
    target.check_host(host)?;
    if matches!(target, Target::MacosArm64) {
        ensure!(
            output.extension().is_some_and(|s| s == "app"),
            "macOS output must have the .app extension"
        );
    }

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
    fs::copy(component, binary_dir.join("app.wasm"))?;
    if matches!(target, Target::MacosArm64) {
        fs::write(
            staging.path().join("Contents/Info.plist"),
            include_str!("Info.plist"),
        )?;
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
    } = Cli::parse().command;
    pack(&component, &host, target, &output)
}
