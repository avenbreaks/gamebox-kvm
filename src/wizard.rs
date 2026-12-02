use crate::config::{Vm, validate_name};
use anyhow::{Result, ensure};
use std::{
    ffi::CString,
    fs,
    path::{Path, PathBuf},
};

pub const VIRTIO_URL: &str =
    "https://fedorapeople.org/groups/virt/virtio-win/direct-downloads/stable-virtio/";

#[derive(Clone, Copy)]
pub struct Limits {
    pub cores: u16,
    pub memory_mib: u32,
    pub disk_gib: u32,
}

impl Limits {
    pub fn detect(root: &Path) -> Self {
        let cores = std::thread::available_parallelism().map_or(1, |n| n.get().min(255)) as u16;
        let memory = fs::read_to_string("/proc/meminfo")
            .ok()
            .and_then(|s| {
                s.lines().find_map(|line| {
                    line.strip_prefix("MemTotal:")?
                        .split_whitespace()
                        .next()?
                        .parse::<u64>()
                        .ok()
                })
            })
            .and_then(|kib| u32::try_from(kib / 1024).ok())
            .unwrap_or(4096);
        let memory_mib = memory
            .saturating_sub((memory / 4).clamp(512, 2048))
            .max(512);
        let disk_gib = root
            .ancestors()
            .find(|p| p.is_dir())
            .and_then(free_disk_gib)
            .unwrap_or(80);
        Self {
            cores,
            memory_mib,
            disk_gib,
        }
    }
}

fn free_disk_gib(path: &Path) -> Option<u32> {
    let path = CString::new(path.as_os_str().as_encoded_bytes()).ok()?;
    let mut stats = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    if unsafe { libc::statvfs(path.as_ptr(), stats.as_mut_ptr()) } != 0 {
        return None;
    }
    let stats = unsafe { stats.assume_init() };
    let bytes = u128::from(stats.f_bavail) * u128::from(stats.f_frsize);
    Some((bytes / (1024 * 1024 * 1024)).min(u128::from(u32::MAX)) as u32)
}

pub const STEPS: [&str; 6] = [
    "Nama VM",
    "Media instalasi",
    "Perangkat keras",
    "GPU passthrough",
    "Keamanan",
    "Ringkasan",
];

#[derive(Clone)]
pub struct Draft {
    pub name: String,
    pub windows_iso: String,
    pub virtio_iso: String,
    pub vm: Vm,
    pub limits: Limits,
}

impl Draft {
    pub fn new(limits: Limits) -> Self {
        Self {
            name: String::new(),
            windows_iso: String::new(),
            virtio_iso: String::new(),
            vm: Vm {
                cores: limits.cores.min(4),
                memory_mib: limits.memory_mib.min(8192),
                disk_gib: limits.disk_gib.clamp(1, 80),
                secure_boot: true,
                ..Vm::default()
            },
            limits,
        }
    }

    pub fn validate_step(&self, step: usize, names: &[String]) -> Result<()> {
        match step {
            0 => {
                validate_name(&self.name)?;
                ensure!(!names.contains(&self.name), "Nama VM ini sudah digunakan");
            }
            1 => {
                iso(&self.windows_iso, "Windows")?;
                ensure!(
                    !self.virtio_iso.trim().is_empty(),
                    "ISO virtio-win wajib agar installer Windows dapat memuat driver dan melihat disk virtual"
                );
                iso(&self.virtio_iso, "virtio-win")?;
            }
            2 => {
                ensure!(
                    (1..=self.limits.cores).contains(&self.vm.cores),
                    "vCPU harus 1–{}",
                    self.limits.cores
                );
                ensure!(
                    (512..=self.limits.memory_mib).contains(&self.vm.memory_mib),
                    "RAM harus 512–{} MiB",
                    self.limits.memory_mib
                );
                ensure!(
                    (1..=self.limits.disk_gib).contains(&self.vm.disk_gib),
                    "Kapasitas disk harus 1–{} GiB (ruang bebas host)",
                    self.limits.disk_gib
                );
            }
            _ => {}
        }
        Ok(())
    }

    pub fn finish(mut self, names: &[String]) -> Result<(String, Vm)> {
        for step in 0..STEPS.len() {
            self.validate_step(step, names)?;
        }
        self.vm.windows_iso = Some(iso(&self.windows_iso, "Windows")?);
        self.vm.virtio_iso = Some(iso(&self.virtio_iso, "virtio-win")?);
        self.vm.validate()?;
        Ok((self.name, self.vm))
    }
}

fn iso(value: &str, label: &str) -> Result<PathBuf> {
    let path = PathBuf::from(value.trim());
    ensure!(
        path.is_absolute() && path.is_file(),
        "Pilih berkas ISO {label} yang tersedia (path absolut)"
    );
    ensure!(
        path.extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("iso")),
        "Media {label} harus berupa berkas .iso"
    );
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn limits() -> Limits {
        Limits {
            cores: 2,
            memory_mib: 2048,
            disk_gib: 16,
        }
    }

    #[test]
    fn limits_defaults_and_validates_host_capacity() {
        let mut draft = Draft::new(limits());
        assert_eq!(
            (draft.vm.cores, draft.vm.memory_mib, draft.vm.disk_gib),
            (2, 2048, 16)
        );
        assert!(draft.validate_step(2, &[]).is_ok());
        draft.vm.disk_gib = 17;
        assert!(draft.validate_step(2, &[]).is_err());
    }

    #[test]
    fn validates_identity_and_installation_media() -> Result<()> {
        let mut draft = Draft::new(limits());
        draft.name = "win11".into();
        assert!(draft.validate_step(0, &["win11".into()]).is_err());
        assert!(draft.validate_step(1, &[]).is_err());
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("windows.ISO");
        fs::write(&path, "fixture")?;
        draft.windows_iso = path.display().to_string();
        draft.virtio_iso = "/missing.iso".into();
        assert!(draft.validate_step(1, &[]).is_err());
        draft.virtio_iso.clear();
        assert!(
            draft
                .validate_step(1, &[])
                .unwrap_err()
                .to_string()
                .contains("melihat disk virtual")
        );
        let drivers = dir.path().join("virtio-win.iso");
        fs::write(&drivers, "fixture")?;
        draft.virtio_iso = drivers.display().to_string();
        let (name, vm) = draft.finish(&[])?;
        assert_eq!(name, "win11");
        assert_eq!(vm.windows_iso.as_deref(), Some(path.as_path()));
        assert_eq!(vm.virtio_iso.as_deref(), Some(drivers.as_path()));
        assert!(vm.secure_boot && vm.tpm);
        Ok(())
    }
}
