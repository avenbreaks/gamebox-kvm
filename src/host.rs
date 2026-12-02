use crate::config::{firmware, on_path, valid_bdf};
use anyhow::{Context, Result, ensure};
use std::{
    fs::{self, OpenOptions},
    path::{Path, PathBuf},
    process::Command,
};

pub fn kvm_open() -> std::io::Result<fs::File> {
    OpenOptions::new().read(true).write(true).open("/dev/kvm")
}

pub fn doctor() {
    for check in doctor_checks() {
        println!("{check}");
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum CheckLevel {
    Pass,
    Warn,
    Fail,
    Info,
}

impl CheckLevel {
    pub fn label(self) -> &'static str {
        match self {
            Self::Pass => "PASS",
            Self::Warn => "WARN",
            Self::Fail => "FAIL",
            Self::Info => "INFO",
        }
    }
}

pub struct HostCheck {
    pub level: CheckLevel,
    pub label: String,
    pub hint: Option<&'static str>,
}

impl std::fmt::Display for HostCheck {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "[{}] {}", self.level.label(), self.label)?;
        if let Some(hint) = self.hint {
            write!(f, " — {hint}")?;
        }
        Ok(())
    }
}

pub fn doctor_checks() -> Vec<HostCheck> {
    use CheckLevel::{Fail, Info, Pass, Warn};
    let mut checks = Vec::new();
    let cpuinfo = fs::read_to_string("/proc/cpuinfo").unwrap_or_default();
    let flags = cpuinfo.lines().find_map(|line| {
        let (key, values) = line.split_once(':')?;
        (key.trim() == "flags").then_some(values)
    });
    let virtualization =
        flags.is_some_and(|s| s.split_whitespace().any(|f| f == "vmx" || f == "svm"));
    check(
        &mut checks,
        virtualization,
        Fail,
        "Virtualisasi CPU (vmx/svm)",
        "Aktifkan Intel VT-x atau AMD SVM di BIOS/UEFI",
    );
    checks.push(match kvm_open() {
        Ok(_) => HostCheck {
            level: Pass,
            label: "/dev/kvm bisa dibuka".into(),
            hint: None,
        },
        Err(err) => HostCheck {
            level: Fail,
            label: format!("/dev/kvm: {err}"),
            hint: Some("muat modul KVM dan pastikan pengguna bisa mengakses grup kvm"),
        },
    });
    let cmdline = fs::read_to_string("/proc/cmdline").unwrap_or_default();
    let iommu_args: Vec<_> = cmdline
        .split_whitespace()
        .filter(|arg| {
            arg.starts_with("intel_iommu=")
                || arg.starts_with("amd_iommu=")
                || arg.starts_with("iommu=")
        })
        .collect();
    let parameters = if iommu_args.is_empty() {
        "(default kernel)".into()
    } else {
        iommu_args.join(" ")
    };
    checks.push(HostCheck {
        level: Info,
        label: format!("Parameter IOMMU: {parameters}"),
        hint: None,
    });
    let groups = fs::read_dir("/sys/kernel/iommu_groups")
        .is_ok_and(|mut entries| entries.any(|entry| entry.is_ok()));
    check(
        &mut checks,
        groups,
        Warn,
        "IOMMU memiliki grup",
        "Untuk passthrough, aktifkan VT-d/AMD-Vi dan periksa konfigurasi kernel",
    );
    for (module, hint) in [
        (
            "vfio_pci",
            "Untuk passthrough, jalankan sudo modprobe vfio-pci",
        ),
        (
            "kvmfr",
            "Opsional: instal modul kvmfr untuk Looking Glass berbasis perangkat",
        ),
    ] {
        check(
            &mut checks,
            Path::new("/sys/module").join(module).is_dir(),
            Warn,
            module,
            hint,
        );
    }
    for (tool, tier, hint) in [
        (
            "qemu-system-x86_64",
            Fail,
            "Instal QEMU x86 system emulator",
        ),
        ("qemu-img", Fail, "Instal paket qemu-utils"),
        ("swtpm", Fail, "Instal paket swtpm"),
        (
            "looking-glass-client",
            Warn,
            "Instal Looking Glass Client jika akan dipakai",
        ),
    ] {
        check(&mut checks, on_path(tool), tier, tool, hint);
    }
    check(
        &mut checks,
        firmware(false).is_some(),
        Warn,
        "Pasangan OVMF CODE/VARS",
        "Instal OVMF atau set firmware_code dan firmware_vars di vm.toml",
    );
    let meminfo = fs::read_to_string("/proc/meminfo").unwrap_or_default();
    let hugepages = meminfo
        .lines()
        .find_map(|line| line.strip_prefix("HugePages_Total:"))
        .and_then(|value| value.trim().parse::<u64>().ok())
        .unwrap_or(0);
    check(
        &mut checks,
        hugepages > 0,
        Warn,
        &format!("Hugepages disiapkan: {hugepages}"),
        "Opsional: sediakan hugepages dan mount hugetlbfs sebelum mengatur hugepages di vm.toml",
    );
    checks
}

fn check(checks: &mut Vec<HostCheck>, ok: bool, tier: CheckLevel, label: &str, hint: &'static str) {
    checks.push(HostCheck {
        level: if ok { CheckLevel::Pass } else { tier },
        label: label.into(),
        hint: (!ok).then_some(hint),
    });
}

pub(crate) struct Pci<'a>(pub(crate) &'a Path);

impl Pci<'static> {
    pub(crate) fn host() -> Self {
        Self(Path::new("/sys/bus/pci"))
    }
}

impl Pci<'_> {
    fn device(&self, bdf: &str) -> PathBuf {
        self.0.join("devices").join(bdf)
    }

    fn class(&self, bdf: &str) -> Result<u32> {
        let class = fs::read_to_string(self.device(bdf).join("class"))?;
        Ok(u32::from_str_radix(
            class.trim().trim_start_matches("0x"),
            16,
        )?)
    }

    pub(crate) fn has_display_device(&self, devices: &[String]) -> bool {
        devices
            .iter()
            .any(|bdf| valid_bdf(bdf) && self.class(bdf).is_ok_and(gpu_function))
    }

    fn driver(&self, bdf: &str) -> Result<Option<String>> {
        match fs::read_link(self.device(bdf).join("driver")) {
            Ok(path) => Ok(Some(
                path.file_name()
                    .context("Symlink driver tidak valid")?
                    .to_string_lossy()
                    .into_owned(),
            )),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(err) => Err(err.into()),
        }
    }

    fn group(&self, bdf: &str) -> Result<(String, Vec<String>)> {
        let path = self.device(bdf).join("iommu_group");
        let group = fs::read_link(&path)?
            .file_name()
            .context("Symlink grup IOMMU tidak valid")?
            .to_string_lossy()
            .into_owned();
        let mut endpoints = Vec::new();
        for entry in fs::read_dir(path.join("devices"))? {
            let member = entry?.file_name().to_string_lossy().into_owned();
            if self.class(&member)? >> 8 != 0x0604 {
                endpoints.push(member);
            }
        }
        endpoints.sort_unstable();
        Ok((group, endpoints))
    }
}

fn gpu_function(class: u32) -> bool {
    class >> 16 == 0x03
}

fn audio_function(class: u32) -> bool {
    class >> 8 == 0x0403 || class >> 8 == 0x0401
}

fn slot(bdf: &str) -> &str {
    &bdf[..11]
}

pub fn gpu_list() -> Result<()> {
    let devices = gpu_inventory()?;
    if devices.is_empty() {
        println!("Tidak ada GPU PCI yang terdeteksi.");
    }
    for GpuDevice {
        bdf,
        kind,
        driver,
        group,
        isolation,
        ..
    } in devices
    {
        println!("{bdf} {kind} | driver={driver} | IOMMU={group} | {isolation}");
    }
    Ok(())
}

pub struct GpuDevice {
    pub bdf: String,
    pub kind: &'static str,
    pub driver: String,
    pub group: String,
    pub isolation: String,
    pub isolated: bool,
    pub display: bool,
}

pub fn gpu_inventory() -> Result<Vec<GpuDevice>> {
    let pci = Pci::host();
    let mut devices = Vec::new();
    for entry in fs::read_dir(pci.0.join("devices"))? {
        let bdf = entry?.file_name().to_string_lossy().into_owned();
        if valid_bdf(&bdf) {
            let class = pci.class(&bdf)?;
            devices.push((bdf, class));
        }
    }
    devices.sort_unstable();
    let gpus: Vec<_> = devices
        .iter()
        .filter(|(_, class)| gpu_function(*class))
        .collect();
    let mut result = Vec::new();
    for (gpu, _) in gpus {
        let functions: Vec<_> = devices
            .iter()
            .filter(|(bdf, class)| bdf == gpu || (slot(bdf) == slot(gpu) && audio_function(*class)))
            .collect();
        for (bdf, class) in &functions {
            let (group, isolation, isolated) = match pci.group(bdf) {
                Ok((group, endpoints)) => {
                    let others: Vec<_> = endpoints
                        .iter()
                        .filter(|member| !functions.iter().any(|(bdf, _)| member == &bdf))
                        .map(String::as_str)
                        .collect();
                    let isolation = if others.is_empty() {
                        "terisolasi".into()
                    } else {
                        format!("TIDAK terisolasi (berbagi dengan {})", others.join(", "))
                    };
                    (group, isolation, others.is_empty())
                }
                Err(err) => (
                    "-".into(),
                    format!("status isolasi tidak diketahui: {err}"),
                    false,
                ),
            };
            let kind = if gpu_function(*class) { "GPU" } else { "audio" };
            let driver = pci.driver(bdf)?.unwrap_or_else(|| "-".into());
            result.push(GpuDevice {
                bdf: bdf.clone(),
                kind,
                driver,
                group,
                isolation,
                isolated,
                display: gpu_function(*class),
            });
        }
    }
    Ok(result)
}

pub fn gpu_change(bdf: &str, bind: bool) -> Result<()> {
    ensure!(valid_bdf(bdf), "PCI BDF tidak valid: {bdf}");
    ensure!(
        unsafe { libc::geteuid() } == 0,
        "Perintah ini memerlukan root (sudo)"
    );
    let pci = Pci::host();
    let class = pci
        .class(bdf)
        .with_context(|| format!("Perangkat PCI tidak ditemukan: {bdf}"))?;
    let gpu_sibling = || {
        (0..8).any(|function| {
            pci.class(&format!("{}{function}", slot(bdf)))
                .is_ok_and(gpu_function)
        })
    };
    ensure!(
        gpu_function(class) || (audio_function(class) && gpu_sibling()),
        "BDF bukan GPU atau fungsi audio pada slot GPU: {bdf}"
    );
    let driver = pci.driver(bdf)?;
    if bind {
        let (group, _) = pci.group(bdf).context("VFIO membutuhkan grup IOMMU")?;
        if driver.as_deref() == Some("vfio-pci") {
            println!("{bdf} sudah memakai vfio-pci (grup {group}).");
            return Ok(());
        }
        eprintln!("Peringatan: melepas GPU aktif dapat mematikan tampilan Linux.");
        ensure!(
            Command::new("modprobe").arg("vfio-pci").status()?.success(),
            "modprobe vfio-pci gagal"
        );
    } else {
        ensure!(
            driver.as_deref() == Some("vfio-pci"),
            "{bdf} tidak memakai vfio-pci"
        );
    }
    let new_override = if bind { "vfio-pci\n" } else { "\n" };
    let override_path = pci.device(bdf).join("driver_override");
    let previous = fs::read_to_string(&override_path)?;
    fs::write(&override_path, new_override).context("Gagal menulis driver_override")?;
    let result = (|| {
        if driver.is_some() {
            fs::write(pci.device(bdf).join("driver/unbind"), bdf)
                .context("Gagal melepas driver sebelumnya")?;
        }
        fs::write(pci.0.join("drivers_probe"), bdf).context("Gagal memindai ulang driver PCI")?;
        let current = pci.driver(bdf)?;
        ensure!(
            !bind || current.as_deref() == Some("vfio-pci"),
            "Perangkat tidak beralih ke vfio-pci"
        );
        ensure!(
            bind || current.as_deref() != Some("vfio-pci"),
            "vfio-pci terpilih kembali; periksa opsi ids atau aturan awal boot"
        );
        println!(
            "{bdf} driver={}",
            current
                .as_deref()
                .unwrap_or("(tidak terikat; muat driver host jika perlu)")
        );
        Ok(())
    })();
    if result.is_err() {
        let previous = if previous.trim() == "(null)" {
            "\n"
        } else {
            &previous
        };
        if fs::write(override_path, previous).is_err()
            || fs::write(pci.0.join("drivers_probe"), bdf).is_err()
        {
            eprintln!("Peringatan: konfigurasi driver sebelumnya tidak dapat dipulihkan otomatis.");
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn iommu_group_retains_endpoints_but_not_pcie_bridges() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let pci = Pci(dir.path());
        let group = dir.path().join("groups/7");
        fs::create_dir_all(group.join("devices"))?;
        let gpu = "0000:01:00.0";
        let audio = "0000:01:00.1";
        let other = "0000:01:00.2";
        for (bdf, class) in [
            (gpu, "0x030000"),
            (audio, "0x040300"),
            (other, "0x0c0330"),
            ("0000:00:01.0", "0x060400"),
        ] {
            fs::create_dir_all(pci.device(bdf))?;
            fs::write(pci.device(bdf).join("class"), class)?;
            symlink(pci.device(bdf), group.join("devices").join(bdf))?;
        }
        symlink(group, pci.device(gpu).join("iommu_group"))?;
        assert!(gpu_function(pci.class(gpu)?));
        assert!(audio_function(pci.class(audio)?));
        assert_eq!(slot(gpu), slot(audio));
        assert_eq!(
            pci.group(gpu)?,
            ("7".into(), vec![gpu.into(), audio.into(), other.into()])
        );
        Ok(())
    }
}
