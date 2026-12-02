mod config;
mod host;
mod qmp;
mod vm;

use anyhow::{Result, ensure};
use clap::{Args, Parser, Subcommand};
use config::{Store, Vm, absolute};
use std::{path::PathBuf, process::ExitCode};

#[derive(Parser)]
#[command(version, about = "Kelola VM gaming Windows dengan QEMU/KVM di Linux")]
struct Cli {
    #[command(subcommand)]
    command: Action,
}

#[derive(Subcommand)]
enum Action {
    /// Periksa kesiapan host
    Doctor,
    /// Kelola GPU PCI dan driver VFIO
    Gpu {
        #[command(subcommand)]
        action: GpuAction,
    },
    /// Buat konfigurasi TOML dan disk qcow2
    Create(Create),
    /// Tampilkan daftar VM
    List,
    /// Tampilkan konfigurasi VM
    Show { name: String },
    /// Hapus VM dan seluruh data lokalnya
    Delete {
        name: String,
        /// Konfirmasi bahwa disk VM akan dihapus
        #[arg(long, required = true)]
        yes: bool,
    },
    /// Jalankan VM
    Start {
        name: String,
        /// Cetak perintah QEMU tanpa membuat berkas atau proses
        #[arg(long)]
        dry_run: bool,
        /// Gunakan emulasi CPU (hanya uji coba; bukan untuk gaming)
        #[arg(long)]
        tcg: bool,
        /// Jangan buka jendela tampilan QEMU
        #[arg(long)]
        headless: bool,
        /// Ganti NVRAM UEFI sebelum start; dapat memicu pemulihan BitLocker
        #[arg(long, conflicts_with = "dry_run")]
        reset_nvram: bool,
    },
    /// Minta Windows mati melalui ACPI
    Stop {
        name: String,
        /// Matikan segera; dapat menyebabkan kehilangan data
        #[arg(long)]
        force: bool,
    },
    /// Tampilkan status melalui QMP
    Status { name: String },
    /// Buka Looking Glass Client
    View { name: String },
}

#[derive(Subcommand)]
enum GpuAction {
    /// Daftar GPU, audio, driver dan grup IOMMU
    List,
    /// Alihkan fungsi PCI dari Linux ke vfio-pci (root)
    Bind { bdf: String },
    /// Lepaskan vfio-pci dan pindai ulang driver host (root)
    Unbind { bdf: String },
}

#[derive(Args)]
struct Create {
    name: String,
    /// Jumlah vCPU
    #[arg(long, default_value_t = Vm::default().cores)]
    cores: u16,
    /// RAM dalam MiB
    #[arg(long, default_value_t = Vm::default().memory_mib)]
    memory_mib: u32,
    /// Kapasitas disk dalam GiB
    #[arg(long, default_value_t = Vm::default().disk_gib)]
    disk_gib: u32,
    /// Path ke ISO Windows
    #[arg(long)]
    windows_iso: Option<PathBuf>,
    /// Path ke ISO driver virtio-win
    #[arg(long)]
    virtio_iso: Option<PathBuf>,
    /// Alamat PCI lengkap; ulangi untuk tiap fungsi GPU dan audio
    #[arg(long, value_name = "BDF")]
    gpu: Vec<String>,
    /// Gunakan pasangan OVMF Secure Boot, bila tersedia
    #[arg(long)]
    secure_boot: bool,
}

fn run(cli: Cli) -> Result<()> {
    match cli.command {
        Action::Doctor => host::doctor(),
        Action::Gpu { action } => match action {
            GpuAction::List => host::gpu_list()?,
            GpuAction::Bind { bdf } => host::gpu_change(&bdf, true)?,
            GpuAction::Unbind { bdf } => host::gpu_change(&bdf, false)?,
        },
        action => {
            let store = Store::open()?;
            match action {
                Action::Create(args) => {
                    let vm = Vm {
                        cores: args.cores,
                        memory_mib: args.memory_mib,
                        disk_gib: args.disk_gib,
                        windows_iso: absolute(args.windows_iso)?,
                        virtio_iso: absolute(args.virtio_iso)?,
                        gpu: args.gpu,
                        secure_boot: args.secure_boot,
                        ..Vm::default()
                    };
                    for iso in [&vm.windows_iso, &vm.virtio_iso].into_iter().flatten() {
                        ensure!(iso.is_file(), "ISO tidak ditemukan: {}", iso.display());
                    }
                    let paths = store.create(&args.name, &vm)?;
                    println!("Dibuat: {}", paths.config().display());
                }
                Action::List => {
                    for name in store.names()? {
                        println!("{name}");
                    }
                }
                Action::Show { name } => {
                    let vm = store.paths(&name)?.load()?;
                    print!("{}", toml::to_string_pretty(&vm)?);
                }
                Action::Delete { name, yes } => {
                    ensure!(yes, "Gunakan --yes untuk menghapus VM dan disknya");
                    vm::delete(&store.paths(&name)?)?;
                    println!("{name} dihapus.");
                }
                Action::Start {
                    name,
                    dry_run,
                    tcg,
                    headless,
                    reset_nvram,
                } => {
                    vm::start(
                        &name,
                        &store.paths(&name)?,
                        dry_run,
                        tcg,
                        headless,
                        reset_nvram,
                    )?;
                }
                Action::Stop { name, force } => vm::stop(&store.paths(&name)?, force)?,
                Action::Status { name } => vm::status(&store.paths(&name)?)?,
                Action::View { name } => vm::view(&store.paths(&name)?)?,
                _ => unreachable!(),
            }
        }
    }
    Ok(())
}

fn main() -> ExitCode {
    if let Err(err) = run(Cli::parse()) {
        eprintln!("Galat: {err:#}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}
