use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::{
    env,
    ffi::OsStr,
    fs::{self, File, OpenOptions},
    os::unix::fs::DirBuilderExt,
    path::{Path, PathBuf},
    process::Command,
};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Vm {
    pub cores: u16,
    pub memory_mib: u32,
    pub disk_gib: u32,
    pub windows_iso: Option<PathBuf>,
    pub virtio_iso: Option<PathBuf>,
    pub gpu: Vec<String>,
    pub firmware_code: Option<PathBuf>,
    pub firmware_vars: Option<PathBuf>,
    pub secure_boot: bool,
    #[serde(skip_serializing_if = "enabled")]
    pub tpm: bool,
    pub looking_glass: Option<LookingGlass>,
    pub keyboard: Option<PathBuf>,
    pub mouse: Option<PathBuf>,
    pub hugepages: Option<PathBuf>,
    pub pin_cpus: Vec<usize>,
    pub aio: Aio,
}

impl Default for Vm {
    fn default() -> Self {
        Self {
            cores: 4,
            memory_mib: 8192,
            disk_gib: 80,
            windows_iso: None,
            virtio_iso: None,
            gpu: Vec::new(),
            firmware_code: None,
            firmware_vars: None,
            secure_boot: false,
            tpm: true,
            looking_glass: None,
            keyboard: None,
            mouse: None,
            hugepages: None,
            pin_cpus: Vec::new(),
            aio: Aio::Native,
        }
    }
}

fn enabled(value: &bool) -> bool {
    *value
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Aio {
    #[default]
    Native,
    IoUring,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct LookingGlass {
    pub width: u32,
    pub height: u32,
    #[serde(default)]
    pub hdr: bool,
    pub path: PathBuf,
}

impl LookingGlass {
    pub fn size_mib(&self) -> Result<u64> {
        ensure!(
            (1..=16384).contains(&self.width) && (1..=16384).contains(&self.height),
            "Resolusi Looking Glass harus 1–16384 piksel per dimensi"
        );
        let frame_bytes =
            u64::from(self.width) * u64::from(self.height) * if self.hdr { 8 } else { 4 };
        Ok((frame_bytes * 2 + 10 * 1024 * 1024).next_power_of_two() / (1024 * 1024))
    }
}

impl Vm {
    pub fn validate(&self) -> Result<()> {
        ensure!((1..=255).contains(&self.cores), "Jumlah core harus 1–255");
        ensure!(self.memory_mib >= 512, "RAM minimal 512 MiB");
        ensure!(self.disk_gib > 0, "Ukuran disk harus lebih dari 0");
        let mut devices = std::collections::HashSet::new();
        for bdf in &self.gpu {
            ensure!(valid_bdf(bdf), "PCI BDF tidak valid: {bdf}");
            ensure!(devices.insert(bdf), "PCI BDF duplikat: {bdf}");
        }
        ensure!(
            self.firmware_code.is_some() == self.firmware_vars.is_some(),
            "Isi firmware_code dan firmware_vars bersama-sama"
        );
        ensure!(
            self.pin_cpus.is_empty() || self.pin_cpus.len() == usize::from(self.cores),
            "pin_cpus harus berisi satu CPU host per core VM"
        );
        ensure!(
            self.mouse.is_none() || self.keyboard.is_some(),
            "mouse evdev memerlukan keyboard evdev untuk melepaskan grab dengan kedua tombol Ctrl"
        );
        for path in [
            &self.windows_iso,
            &self.virtio_iso,
            &self.firmware_code,
            &self.firmware_vars,
            &self.keyboard,
            &self.mouse,
            &self.hugepages,
        ]
        .into_iter()
        .flatten()
        {
            validate_path(path)?;
        }
        if let Some(lg) = &self.looking_glass {
            validate_path(&lg.path)?;
            ensure!(
                lg.path.parent() == Some(Path::new("/dev/shm"))
                    || lg
                        .path
                        .to_str()
                        .and_then(|p| p.strip_prefix("/dev/kvmfr"))
                        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())),
                "Path Looking Glass harus berupa /dev/shm/NAMA atau /dev/kvmfrN"
            );
            lg.size_mib()?;
        }
        Ok(())
    }
}

fn validate_path(path: &Path) -> Result<()> {
    ensure!(path.is_absolute(), "Path harus absolut: {}", path.display());
    ensure!(
        path.to_str().is_some(),
        "Path harus berupa UTF-8: {}",
        path.display()
    );
    Ok(())
}

pub fn valid_bdf(bdf: &str) -> bool {
    let b = bdf.as_bytes();
    b.len() == 12
        && b[4] == b':'
        && b[7] == b':'
        && b[10] == b'.'
        && b[11].is_ascii_digit()
        && b[11] <= b'7'
        && [&b[..4], &b[5..7], &b[8..10]]
            .into_iter()
            .flatten()
            .all(|x| x.is_ascii_hexdigit() && !x.is_ascii_uppercase())
        && u8::from_str_radix(&bdf[8..10], 16).is_ok_and(|slot| slot <= 31)
}

pub fn validate_name(name: &str) -> Result<()> {
    ensure!(
        !name.is_empty()
            && name.len() <= 40
            && name.as_bytes()[0].is_ascii_alphanumeric()
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b)),
        "Nama VM harus 1–40 karakter: huruf/angka, tanda '-' atau '_'"
    );
    Ok(())
}

#[derive(Clone)]
pub struct Store(pub PathBuf);

pub struct Paths {
    pub dir: PathBuf,
}

impl Store {
    pub fn open() -> Result<Self> {
        let base = env::var_os("XDG_CONFIG_HOME")
            .filter(|p| Path::new(p).is_absolute())
            .map(PathBuf::from)
            .or_else(|| {
                env::var_os("HOME")
                    .filter(|p| Path::new(p).is_absolute())
                    .map(|p| PathBuf::from(p).join(".config"))
            })
            .context("HOME tidak tersedia")?;
        Ok(Self(base.join("gamebox/vms")))
    }

    pub fn paths(&self, name: &str) -> Result<Paths> {
        validate_name(name)?;
        Ok(Paths {
            dir: self.0.join(name),
        })
    }

    pub fn names(&self) -> Result<Vec<String>> {
        let entries = match fs::read_dir(&self.0) {
            Ok(entries) => entries,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(err) => return Err(err.into()),
        };
        let mut names = Vec::new();
        for entry in entries {
            let entry = entry?;
            if entry.file_type()?.is_dir()
                && entry.path().join("vm.toml").is_file()
                && let Ok(name) = entry.file_name().into_string()
                && validate_name(&name).is_ok()
            {
                names.push(name);
            }
        }
        names.sort_unstable();
        Ok(names)
    }

    pub fn create(&self, name: &str, vm: &Vm) -> Result<Paths> {
        vm.validate()?;
        let paths = self.paths(name)?;
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&self.0)?;
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&paths.dir)
            .with_context(|| format!("Tidak bisa membuat direktori VM {}", paths.dir.display()))?;
        let result = (|| {
            let status = Command::new("qemu-img")
                .args(["create", "-f", "qcow2"])
                .arg(paths.disk())
                .arg(format!("{}G", vm.disk_gib))
                .status()
                .context("Gagal menjalankan qemu-img; instal paket qemu-utils")?;
            ensure!(status.success(), "qemu-img gagal: {status}");
            fs::write(paths.config(), toml::to_string_pretty(vm)?)?;
            Ok(())
        })();
        if result.is_err() {
            let _ = fs::remove_dir_all(&paths.dir);
        }
        result.map(|()| paths)
    }
}

impl Paths {
    pub fn config(&self) -> PathBuf {
        self.dir.join("vm.toml")
    }

    pub fn disk(&self) -> PathBuf {
        self.dir.join("disk.qcow2")
    }

    pub fn vars(&self) -> PathBuf {
        self.dir.join("OVMF_VARS.fd")
    }

    pub fn load(&self) -> Result<Vm> {
        let path = self.config();
        let vm: Vm = toml::from_str(
            &fs::read_to_string(&path)
                .with_context(|| format!("Gagal membaca {}", path.display()))?,
        )
        .with_context(|| format!("TOML tidak valid: {}", path.display()))?;
        vm.validate()?;
        Ok(vm)
    }

    pub fn lock(&self) -> Result<File> {
        let file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.dir.join("lock"))?;
        file.try_lock()
            .context("VM sedang diproses oleh gamebox lain")?;
        if !self.config().is_file() {
            bail!(
                "Konfigurasi VM tidak ditemukan: {}",
                self.config().display()
            );
        }
        Ok(file)
    }
}

pub fn absolute(path: Option<PathBuf>) -> Result<Option<PathBuf>> {
    path.map(std::path::absolute)
        .transpose()
        .map_err(Into::into)
}

pub fn on_path(name: &str) -> bool {
    use std::os::unix::fs::PermissionsExt;
    env::var_os("PATH").is_some_and(|path| {
        env::split_paths(&path).any(|dir| {
            fs::metadata(dir.join(OsStr::new(name)))
                .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        })
    })
}

pub fn firmware(secure_boot: bool) -> Option<(PathBuf, PathBuf)> {
    let pairs: &[(&str, &str)] = if secure_boot {
        &[
            (
                "/usr/share/OVMF/OVMF_CODE_4M.secboot.fd",
                "/usr/share/OVMF/OVMF_VARS_4M.ms.fd",
            ),
            (
                "/usr/share/OVMF/OVMF_CODE.secboot.fd",
                "/usr/share/OVMF/OVMF_VARS.ms.fd",
            ),
        ]
    } else {
        &[
            (
                "/usr/share/OVMF/OVMF_CODE_4M.fd",
                "/usr/share/OVMF/OVMF_VARS_4M.fd",
            ),
            (
                "/usr/share/OVMF/OVMF_CODE.fd",
                "/usr/share/OVMF/OVMF_VARS.fd",
            ),
            (
                "/usr/share/edk2/ovmf/OVMF_CODE.4m.fd",
                "/usr/share/edk2/ovmf/OVMF_VARS.4m.fd",
            ),
            (
                "/usr/share/edk2-ovmf/x64/OVMF_CODE.4m.fd",
                "/usr/share/edk2-ovmf/x64/OVMF_VARS.4m.fd",
            ),
            (
                "/usr/share/edk2/ovmf/OVMF_CODE.fd",
                "/usr/share/edk2/ovmf/OVMF_VARS.fd",
            ),
        ]
    };
    pairs
        .iter()
        .map(|(code, vars)| (PathBuf::from(code), PathBuf::from(vars)))
        .find(|(code, vars)| code.is_file() && vars.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn configuration_round_trips_and_rejects_typos() -> Result<()> {
        let vm = Vm {
            gpu: vec!["0000:01:00.0".into()],
            ..Vm::default()
        };
        assert_eq!(vm, toml::from_str(&toml::to_string(&vm)?)?);
        assert!(toml::from_str::<Vm>("core = 4").is_err());
        assert!(
            Vm {
                pin_cpus: vec![0],
                ..Vm::default()
            }
            .validate()
            .is_err()
        );
        Ok(())
    }

    #[test]
    fn validates_names_and_bdfs() {
        assert!(validate_name("Win-11_2").is_ok());
        for name in ["../vm", ".", "/foo", "", "vm name"] {
            assert!(validate_name(name).is_err());
        }
        assert!(valid_bdf("0000:0a:1f.7"));
        for bdf in ["../../etc", "0000:0a:ff.0", "0000:0a:00.8", "0000:0A:00.0"] {
            assert!(!valid_bdf(bdf));
        }
    }

    #[test]
    fn mouse_requires_keyboard_for_the_grab_toggle() -> Result<()> {
        let mut vm: Vm = toml::from_str("mouse = '/dev/input/event1'")?;
        assert!(
            vm.validate()
                .unwrap_err()
                .to_string()
                .contains("mouse evdev memerlukan keyboard evdev")
        );
        vm.keyboard = Some("/dev/input/event2".into());
        vm.validate()?;
        vm.mouse = None;
        vm.validate()
    }

    #[test]
    fn sizes_looking_glass_memory() -> Result<()> {
        let mut lg = LookingGlass {
            width: 1920,
            height: 1080,
            hdr: false,
            path: "/dev/shm/gamebox".into(),
        };
        assert_eq!(lg.size_mib()?, 32);
        lg.width = 3840;
        lg.height = 2160;
        assert_eq!(lg.size_mib()?, 128);
        lg.hdr = true;
        assert_eq!(lg.size_mib()?, 256);
        Ok(())
    }
}
