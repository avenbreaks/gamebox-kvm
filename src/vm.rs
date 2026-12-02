use crate::{
    config::{Aio, Paths, Vm, firmware, on_path},
    host::{Pci, kvm_open},
    qmp::{Qmp, SOCKET},
};
use anyhow::{Context, Result, bail, ensure};
use std::{
    fs::{self, File, OpenOptions},
    os::unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

const QEMU: &str = "qemu-system-x86_64";
const TPM_SOCKET: &str = "tpm.sock";
const TPM_STATE: &str = "tpm-state";
const TPM_LOG: &str = "swtpm.log";

#[derive(Debug)]
pub struct NvramMismatch(String);

impl std::fmt::Display for NvramMismatch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Asal NVRAM OVMF tidak diketahui atau tidak cocok dengan konfigurasi firmware. \
             Pulihkan konfigurasi sebelumnya atau cadangkan NVRAM dan jalankan gamebox start {} --reset-nvram.",
            self.0
        )
    }
}

impl std::error::Error for NvramMismatch {}

struct Launch<'a> {
    name: &'a str,
    paths: &'a Paths,
    vm: &'a Vm,
    code: PathBuf,
    vars: PathBuf,
    tcg: bool,
    headless: bool,
}

impl<'a> Launch<'a> {
    fn new(name: &'a str, paths: &'a Paths, vm: &'a Vm, tcg: bool, headless: bool) -> Result<Self> {
        ensure!(
            !tcg || vm.gpu.is_empty(),
            "VFIO tidak didukung dengan --tcg"
        );
        let (code, vars) = vm
            .firmware_code
            .clone()
            .zip(vm.firmware_vars.clone())
            .or_else(|| firmware(vm.secure_boot))
            .context(
                "OVMF tidak ditemukan; instal OVMF atau isi firmware_code dan firmware_vars",
            )?;
        Ok(Self {
            name,
            paths,
            vm,
            code,
            vars,
            tcg,
            headless,
        })
    }

    fn command(&self, pci: &Pci<'_>) -> Result<Command> {
        let Self {
            name,
            paths,
            vm,
            tcg,
            headless,
            ..
        } = self;
        let mut command = Command::new(QEMU);
        let (accel, cpu) = if *tcg {
            ("tcg", "max")
        } else {
            (
                "kvm",
                "host,kvm=off,hv-relaxed=on,hv-vapic=on,hv-spinlocks=0x1fff,hv-time=on,hv-vpindex=on,hv-runtime=on,hv-synic=on,hv-stimer=on,hv-tlbflush=on,hv-ipi=on",
            )
        };
        let machine = format!(
            "q35,accel={accel},vmport=off{}{}",
            if vm.hugepages.is_some() {
                ",memory-backend=mem"
            } else {
                ""
            },
            if vm.secure_boot { ",smm=on" } else { "" }
        );
        let memory = vm.memory_mib.to_string();
        let smp = format!("cpus={},sockets=1,cores={},threads=1", vm.cores, vm.cores);
        let qmp = format!("unix:{SOCKET},server=on,wait=off");
        command.current_dir(&paths.dir).args([
            "-name",
            name,
            "-machine",
            &machine,
            "-cpu",
            cpu,
            "-smp",
            &smp,
            "-m",
            &memory,
            "-daemonize",
            "-qmp",
            &qmp,
        ]);
        if !vm.pin_cpus.is_empty() {
            command.arg("-S");
        }
        if vm.secure_boot {
            command.args(["-global", "driver=cfi.pflash01,property=secure,value=on"]);
        }
        let display_passthrough = pci.has_display_device(&vm.gpu);
        if *headless || display_passthrough {
            command.args(["-display", "none"]);
        }
        if display_passthrough {
            command.args(["-vga", "none"]);
        }
        if let Some(path) = &vm.hugepages {
            command.args([
                "-object",
                &format!(
                    "memory-backend-file,id=mem,size={}M,mem-path={},prealloc=on",
                    vm.memory_mib,
                    qemu_path(path)?
                ),
            ]);
        }
        command
            .arg("-drive")
            .arg(format!(
                "if=pflash,unit=0,format=raw,readonly=on,file={}",
                qemu_path(&self.code)?
            ))
            .arg("-drive")
            .arg(format!(
                "if=pflash,unit=1,format=raw,file={}",
                qemu_path(&paths.vars())?
            ))
            .args(["-object", "iothread,id=io0", "-drive"])
            .arg(format!(
                "if=none,id=osdisk,file={},format=qcow2,cache=none,aio={}",
                qemu_path(&paths.disk())?,
                match vm.aio {
                    Aio::Native => "native",
                    Aio::IoUring => "io_uring",
                }
            ))
            .args([
                "-device",
                "virtio-blk-pci,drive=osdisk,iothread=io0,bootindex=1",
                "-netdev",
                "user,id=net0",
                "-device",
                "virtio-net-pci,netdev=net0",
            ]);
        if vm.tpm {
            command.args([
                "-chardev",
                &format!("socket,id=chrtpm,path={TPM_SOCKET}"),
                "-tpmdev",
                "emulator,id=tpm0,chardev=chrtpm",
                "-device",
                "tpm-tis,tpmdev=tpm0",
            ]);
        }
        for (id, iso, bus, boot) in [
            ("windows", &vm.windows_iso, "ide.0", ",bootindex=2"),
            ("virtio", &vm.virtio_iso, "ide.1", ""),
        ] {
            if let Some(iso) = iso {
                command.args([
                    "-drive",
                    &format!(
                        "if=none,id={id},format=raw,media=cdrom,file={}",
                        qemu_path(iso)?
                    ),
                    "-device",
                    &format!("ide-cd,drive={id},bus={bus}{boot}"),
                ]);
            }
        }
        for bdf in &vm.gpu {
            command.args(["-device", &format!("vfio-pci,host={bdf}")]);
        }
        if let Some(lg) = &vm.looking_glass {
            command.args([
                "-object",
                &format!(
                    "memory-backend-file,id=lg,mem-path={},size={}M,share=on",
                    qemu_path(&lg.path)?,
                    lg.size_mib()?
                ),
                "-device",
                "ivshmem-plain,memdev=lg",
            ]);
        }
        for (id, path, options) in [
            (
                "keyboard",
                &vm.keyboard,
                ",grab_all=on,repeat=on,grab-toggle=ctrl-ctrl",
            ),
            ("mouse", &vm.mouse, ""),
        ] {
            if let Some(path) = path {
                command.args([
                    "-object",
                    &format!("input-linux,id={id},evdev={}{options}", qemu_path(path)?),
                ]);
            }
        }
        Ok(command)
    }

    fn prepare(&self, reset_nvram: bool) -> Result<()> {
        for path in [&self.code, &self.vars, &self.paths.disk()]
            .into_iter()
            .chain(
                [&self.vm.windows_iso, &self.vm.virtio_iso]
                    .into_iter()
                    .flatten(),
            )
        {
            ensure!(path.is_file(), "Berkas tidak ditemukan: {}", path.display());
        }
        if !self.tcg {
            kvm_open().context("KVM tidak dapat diakses; jalankan gamebox doctor")?;
        }
        ensure!(on_path(QEMU), "{QEMU} tidak ditemukan di PATH");
        ensure!(
            !self.vm.tpm || on_path("swtpm"),
            "swtpm tidak ditemukan di PATH"
        );
        validate_host_cpus(&self.vm.pin_cpus)?;
        if let Some(lg) = &self.vm.looking_glass {
            if lg.path.starts_with("/dev/shm") {
                prepare_shm(
                    &lg.path,
                    unsafe { libc::geteuid() },
                    lg.size_mib()? * 1024 * 1024,
                )?;
            } else {
                ensure!(
                    fs::metadata(&lg.path).is_ok_and(|m| m.file_type().is_char_device()),
                    "Perangkat Looking Glass tidak ditemukan atau bukan perangkat karakter: {}",
                    lg.path.display()
                );
            }
        }
        self.prepare_nvram(reset_nvram)?;
        Ok(())
    }

    fn prepare_nvram(&self, reset: bool) -> Result<()> {
        #[derive(serde::Serialize)]
        struct Source<'a> {
            code: &'a Path,
            template: &'a Path,
            secure_boot: bool,
        }

        let source = toml::to_string(&Source {
            code: &self.code,
            template: &self.vars,
            secure_boot: self.vm.secure_boot,
        })?;
        let vars = self.paths.vars();
        let marker = self.paths.dir.join("OVMF_VARS.source.toml");
        if vars.try_exists()? && !reset {
            let matches = match fs::read(&marker) {
                Ok(previous) => previous == source.as_bytes(),
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => false,
                Err(err) => return Err(err).context("Gagal membaca asal NVRAM OVMF"),
            };
            if !matches {
                return Err(NvramMismatch(self.name.into()).into());
            }
            return Ok(());
        }

        let staged_vars = self.paths.dir.join("OVMF_VARS.fd.new");
        let staged_marker = self.paths.dir.join("OVMF_VARS.source.toml.new");
        fs::copy(&self.vars, &staged_vars).context("Gagal menyalin template OVMF VARS")?;
        fs::write(&staged_marker, source).context("Gagal menyiapkan catatan asal NVRAM")?;
        match fs::remove_file(&marker) {
            Ok(()) => (),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => (),
            Err(err) => return Err(err).context("Gagal menghapus catatan asal NVRAM lama"),
        }
        fs::rename(staged_vars, vars).context("Gagal memasang NVRAM OVMF")?;
        fs::rename(staged_marker, marker).context("Gagal mencatat asal NVRAM OVMF")?;
        Ok(())
    }
}

fn prepare_shm(path: &Path, uid: u32, size: u64) -> Result<()> {
    let mut options = OpenOptions::new();
    options
        .read(true)
        .write(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    let (file, created) = match options.create_new(true).open(path) {
        Ok(file) => Ok((file, true)),
        Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => options
            .create_new(false)
            .open(path)
            .map(|file| (file, false)),
        Err(err) => Err(err),
    }
    .with_context(|| format!("Tidak bisa membuka shared memory: {}", path.display()))?;
    let metadata = file.metadata()?;
    ensure!(
        metadata.is_file() && metadata.uid() == uid,
        "Shared memory harus berkas biasa milik pengguna GameBox: {}",
        path.display()
    );
    if created {
        file.set_permissions(fs::Permissions::from_mode(0o600))
            .with_context(|| format!("Gagal menetapkan mode 0600 pada {}", path.display()))?;
    } else {
        ensure!(
            metadata.mode() & 0o077 == 0,
            "Shared memory tidak boleh dapat diakses grup atau pengguna lain: {}. \
             Hentikan semua proses yang memakainya dan hapus berkas lama agar GameBox membuatnya dengan mode 0600.",
            path.display()
        );
    }
    if metadata.len() < size {
        file.set_len(size)
            .with_context(|| format!("Gagal memperbesar shared memory: {}", path.display()))?;
    }
    Ok(())
}

fn qemu_path(path: &Path) -> Result<String> {
    Ok(path
        .to_str()
        .context("QEMU membutuhkan path UTF-8")?
        .replace(',', ",,"))
}

fn shell_quote(word: &str) -> String {
    if !word.is_empty()
        && word
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_./:=,+-".contains(&b))
    {
        word.into()
    } else {
        format!("'{}'", word.replace('\'', "'\\''"))
    }
}

fn validate_host_cpus(cpus: &[usize]) -> Result<()> {
    if cpus.is_empty() {
        return Ok(());
    }
    let mut available = unsafe { std::mem::zeroed::<libc::cpu_set_t>() };
    let err = unsafe { libc::sched_getaffinity(0, size_of::<libc::cpu_set_t>(), &mut available) };
    if err != 0 {
        return Err(std::io::Error::last_os_error())
            .context("Gagal membaca daftar CPU host yang tersedia");
    }
    for &cpu in cpus {
        ensure!(
            cpu < libc::CPU_SETSIZE as usize && unsafe { libc::CPU_ISSET(cpu, &available) },
            "CPU host {cpu} tidak tersedia untuk proses gamebox"
        );
    }
    Ok(())
}

fn pin(qmp: &mut Qmp, cpus: &[usize]) -> Result<()> {
    let threads = qmp.execute("query-cpus-fast")?;
    let threads = threads.as_array().context("Daftar vCPU QMP tidak valid")?;
    ensure!(
        threads.len() == cpus.len(),
        "Jumlah vCPU QMP tidak cocok dengan pin_cpus"
    );
    let mut seen = vec![false; cpus.len()];
    for thread in threads {
        let index = thread["cpu-index"]
            .as_u64()
            .and_then(|i| usize::try_from(i).ok())
            .filter(|&i| i < cpus.len())
            .context("Indeks vCPU QMP tidak valid")?;
        ensure!(!seen[index], "Indeks vCPU QMP duplikat");
        seen[index] = true;
        let tid = thread["thread-id"]
            .as_i64()
            .and_then(|id| libc::pid_t::try_from(id).ok())
            .filter(|&id| id > 0)
            .context("Thread ID vCPU QMP tidak valid")?;
        let cpu = cpus[index];
        let mut set = unsafe { std::mem::zeroed::<libc::cpu_set_t>() };
        unsafe { libc::CPU_SET(cpu, &mut set) };
        if unsafe { libc::sched_setaffinity(tid, size_of::<libc::cpu_set_t>(), &set) } != 0 {
            return Err(std::io::Error::last_os_error())
                .with_context(|| format!("Gagal pin vCPU {index} ke CPU host {cpu}"));
        }
    }
    qmp.execute("cont")?;
    Ok(())
}

fn spawn_tpm(paths: &Paths) -> Result<Child> {
    fs::create_dir_all(paths.dir.join(TPM_STATE))?;
    let mut child = Command::new("swtpm")
        .current_dir(&paths.dir)
        .args([
            "socket",
            "--tpm2",
            "--terminate",
            "--tpmstate",
            &format!("dir={TPM_STATE},mode=0600"),
            "--ctrl",
            &format!("type=unixio,path={TPM_SOCKET},mode=0600"),
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(File::create(paths.dir.join(TPM_LOG))?)
        .spawn()
        .context("Gagal menjalankan swtpm")?;
    let result = (|| {
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if let Some(status) = child.try_wait()? {
                bail!(
                    "swtpm berhenti ({status}); lihat {}",
                    paths.dir.join(TPM_LOG).display()
                );
            }
            if fs::metadata(paths.dir.join(TPM_SOCKET)).is_ok_and(|m| m.file_type().is_socket()) {
                return Ok(());
            }
            thread::sleep(Duration::from_millis(25));
        }
        bail!(
            "Soket swtpm belum siap; lihat {}",
            paths.dir.join(TPM_LOG).display()
        )
    })();
    if let Err(err) = result {
        let _ = child.kill();
        let _ = child.wait();
        return Err(err);
    }
    Ok(child)
}

fn remove_socket(path: PathBuf) -> Result<()> {
    match fs::symlink_metadata(&path) {
        Ok(m) => {
            ensure!(
                m.file_type().is_socket(),
                "Berkas runtime bukan soket: {}",
                path.display()
            );
            fs::remove_file(path)?;
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => (),
        Err(err) => return Err(err.into()),
    }
    Ok(())
}

pub fn start(
    name: &str,
    paths: &Paths,
    dry_run: bool,
    tcg: bool,
    headless: bool,
    reset_nvram: bool,
) -> Result<()> {
    let vm = paths.load()?;
    let launch = Launch::new(name, paths, &vm, tcg, headless)?;
    let mut command = launch.command(&Pci::host())?;
    if dry_run {
        let args = command
            .get_args()
            .map(|arg| shell_quote(&arg.to_string_lossy()))
            .collect::<Vec<_>>()
            .join(" ");
        println!(
            "cd {} && {QEMU} {args}",
            shell_quote(&paths.dir.to_string_lossy())
        );
        return Ok(());
    }
    let _lock = paths.lock()?;
    ensure!(Qmp::connect(&paths.dir)?.is_none(), "VM sudah berjalan");
    launch.prepare(reset_nvram)?;
    remove_socket(paths.dir.join(SOCKET))?;
    let tpm = if vm.tpm {
        remove_socket(paths.dir.join(TPM_SOCKET))?;
        let (tx, rx) = mpsc::channel::<Child>();
        thread::Builder::new()
            .name("gamebox-swtpm".into())
            .spawn(move || {
                if let Ok(mut child) = rx.recv() {
                    let _ = child.wait();
                }
            })
            .context("Gagal menyiapkan proses pemantau swtpm")?;
        Some((tx, spawn_tpm(paths)?))
    } else {
        None
    };
    let result = (|| {
        let output = command
            .stdin(Stdio::null())
            .output()
            .context("Gagal menjalankan QEMU")?;
        ensure!(
            output.status.success(),
            "QEMU gagal ({}): {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        );
        let mut qmp =
            Qmp::connect(&paths.dir)?.context("QEMU tidak menyediakan QMP setelah start")?;
        if !vm.pin_cpus.is_empty()
            && let Err(err) = pin(&mut qmp, &vm.pin_cpus)
        {
            let _ = qmp.execute("quit");
            return Err(err);
        }
        Ok(())
    })();
    if let Some((reaper, mut child)) = tpm {
        if result.is_err() {
            let _ = child.kill();
            let _ = child.wait();
        } else if let Err(mpsc::SendError(mut child)) = reaper.send(child) {
            let _ = child.wait();
        }
    }
    result?;
    println!(
        "VM {name} berjalan{}.",
        if tcg { " (TCG)" } else { " (KVM)" }
    );
    Ok(())
}

pub fn status(paths: &Paths) -> Result<()> {
    match state(paths)? {
        State::Active(status) => println!("{status}"),
        State::Stopped => println!("stopped"),
    }
    Ok(())
}

#[derive(Debug)]
pub enum State {
    Active(String),
    Stopped,
}

pub fn state(paths: &Paths) -> Result<State> {
    let _lock = paths.lock()?;
    if let Some(mut qmp) = Qmp::connect(&paths.dir)? {
        let state = qmp.execute("query-status")?;
        Ok(State::Active(
            state["status"]
                .as_str()
                .context("Status QMP tidak valid")?
                .into(),
        ))
    } else {
        Ok(State::Stopped)
    }
}

pub fn stop(paths: &Paths, force: bool) -> Result<()> {
    let _lock = paths.lock()?;
    if let Some(mut qmp) = Qmp::connect(&paths.dir)? {
        if force {
            qmp.execute("quit")?;
            println!("Perintah penghentian paksa dikirim.");
        } else {
            qmp.execute("system_powerdown")?;
            println!("Permintaan mati ACPI dikirim; periksa gamebox status.");
        }
    } else {
        println!("VM tidak berjalan.");
    }
    Ok(())
}

pub fn delete(paths: &Paths) -> Result<()> {
    let _lock = paths.lock()?;
    ensure!(
        Qmp::connect(&paths.dir)?.is_none(),
        "Matikan VM sebelum menghapusnya"
    );
    fs::remove_dir_all(&paths.dir)?;
    Ok(())
}

pub fn view(paths: &Paths) -> Result<()> {
    let vm = paths.load()?;
    let lg = vm
        .looking_glass
        .context("Tambahkan [looking_glass] di vm.toml")?;
    ensure!(
        Qmp::connect(&paths.dir)?.is_some(),
        "Jalankan VM sebelum membuka Looking Glass"
    );
    let status = Command::new("looking-glass-client")
        .arg("spice:enable=no")
        .arg("-f")
        .arg(lg.path)
        .status()
        .context("Gagal menjalankan looking-glass-client; instal Looking Glass Client")?;
    ensure!(status.success(), "Looking Glass Client gagal: {status}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::LookingGlass;
    use std::os::unix::fs::symlink;

    #[test]
    fn disables_virtual_video_only_for_display_passthrough() -> Result<()> {
        let sysfs = tempfile::tempdir()?;
        let pci = Pci(sysfs.path());
        let paths = Paths {
            dir: "/tmp/vm".into(),
        };
        let display = "0000:01:00.0";
        let audio = "0000:01:00.1";
        for (bdf, class) in [(display, "0x030200\n"), (audio, "0x040300\n")] {
            let device = sysfs.path().join("devices").join(bdf);
            fs::create_dir_all(&device)?;
            fs::write(device.join("class"), class)?;
        }
        for (devices, headless, no_display, no_vga) in [
            (vec![audio], false, false, false),
            (vec![audio], true, true, false),
            (vec![audio, display], false, true, true),
            (vec!["0000:02:00.0"], false, false, false),
        ] {
            let vm = Vm {
                gpu: devices.into_iter().map(String::from).collect(),
                firmware_code: Some("/tmp/code.fd".into()),
                firmware_vars: Some("/tmp/vars.fd".into()),
                ..Vm::default()
            };
            let command = Launch::new("win", &paths, &vm, false, headless)?.command(&pci)?;
            let args: Vec<_> = command.get_args().collect();
            assert_eq!(
                args.windows(2).any(|args| args == ["-display", "none"]),
                no_display
            );
            assert_eq!(args.windows(2).any(|args| args == ["-vga", "none"]), no_vga);
        }
        Ok(())
    }

    #[test]
    fn disables_tpm_when_requested() -> Result<()> {
        let paths = Paths {
            dir: "/tmp/vm".into(),
        };
        let vm = Vm {
            tpm: false,
            firmware_code: Some("/tmp/code.fd".into()),
            firmware_vars: Some("/tmp/vars.fd".into()),
            ..Vm::default()
        };
        let command = Launch::new("win", &paths, &vm, false, true)?.command(&Pci::host())?;
        assert!(
            !command
                .get_args()
                .any(|arg| arg == "-tpmdev" || arg == "-chardev")
        );
        assert!(!toml::to_string(&Vm::default())?.contains("tpm"));
        Ok(())
    }

    #[test]
    fn shared_memory_requires_a_regular_owned_file() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("shm");
        let uid = unsafe { libc::geteuid() };
        prepare_shm(&path, uid, 32)?;
        assert_eq!(fs::metadata(&path)?.mode() & 0o777, 0o600);
        let foreign_uid = uid.wrapping_add(1);
        assert!(
            prepare_shm(&path, foreign_uid, 64)
                .unwrap_err()
                .to_string()
                .contains("milik pengguna GameBox")
        );
        let link = dir.path().join("link");
        symlink(&path, &link)?;
        assert!(prepare_shm(&link, uid, 64).is_err());
        assert!(prepare_shm(dir.path(), uid, 64).is_err());
        assert_eq!(fs::metadata(&path)?.len(), 32);
        Ok(())
    }

    #[test]
    fn shared_memory_grows_without_truncating_existing_data() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("shm");
        let uid = unsafe { libc::geteuid() };
        prepare_shm(&path, uid, 4)?;
        fs::write(&path, b"test")?;
        prepare_shm(&path, uid, 8)?;
        assert_eq!(fs::read(&path)?, b"test\0\0\0\0");
        prepare_shm(&path, uid, 4)?;
        assert_eq!(fs::metadata(&path)?.len(), 8);
        Ok(())
    }

    #[test]
    fn shared_memory_refuses_existing_group_or_other_permissions() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("shm");
        let uid = unsafe { libc::geteuid() };
        prepare_shm(&path, uid, 4)?;
        for mode in [0o640, 0o620, 0o604] {
            fs::set_permissions(&path, fs::Permissions::from_mode(mode))?;
            assert!(
                prepare_shm(&path, uid, 8)
                    .unwrap_err()
                    .to_string()
                    .contains("grup atau pengguna lain")
            );
            assert_eq!(fs::metadata(&path)?.len(), 4);
        }
        Ok(())
    }

    #[test]
    fn nvram_is_preserved_until_template_reset_is_explicit() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let paths = Paths {
            dir: dir.path().into(),
        };
        let original_template = dir.path().join("original.fd");
        let new_template = dir.path().join("new.fd");
        fs::write(&original_template, b"original template")?;
        fs::write(&new_template, b"new template")?;
        let vm = Vm {
            firmware_code: Some(dir.path().join("code.fd")),
            firmware_vars: Some(original_template),
            ..Vm::default()
        };
        let launch = Launch::new("win", &paths, &vm, false, false)?;

        fs::write(paths.vars(), b"legacy state")?;
        assert!(launch.prepare_nvram(false).is_err());
        assert_eq!(fs::read(paths.vars())?, b"legacy state");
        fs::remove_file(paths.vars())?;
        launch.prepare_nvram(false)?;
        assert_eq!(fs::read(paths.vars())?, b"original template");
        fs::write(paths.vars(), b"guest state")?;
        launch.prepare_nvram(false)?;

        let secure_vm = Vm {
            secure_boot: true,
            ..vm
        };
        let secure_launch = Launch::new("win", &paths, &secure_vm, false, false)?;
        assert!(secure_launch.prepare_nvram(false).is_err());
        let new_vm = Vm {
            firmware_vars: Some(new_template),
            ..secure_vm
        };
        let new_launch = Launch::new("win", &paths, &new_vm, false, false)?;
        let error = new_launch.prepare_nvram(false).unwrap_err().to_string();
        assert!(error.contains("gamebox start win --reset-nvram"));
        assert_eq!(fs::read(paths.vars())?, b"guest state");
        new_launch.prepare_nvram(true)?;
        assert_eq!(fs::read(paths.vars())?, b"new template");
        new_launch.prepare_nvram(false)?;
        Ok(())
    }

    #[test]
    fn builds_kvm_command_with_optional_devices() -> Result<()> {
        let paths = Paths {
            dir: "/tmp/vm,files".into(),
        };
        let vm = Vm {
            firmware_code: Some("/tmp/fw/code.fd".into()),
            firmware_vars: Some("/tmp/fw/vars.fd".into()),
            secure_boot: true,
            windows_iso: Some("/tmp/a,b.iso".into()),
            gpu: vec!["0000:01:00.0".into(), "0000:01:00.1".into()],
            looking_glass: Some(LookingGlass {
                width: 1920,
                height: 1080,
                hdr: false,
                path: "/dev/kvmfr0".into(),
            }),
            keyboard: Some("/dev/input/by-id/my-keyboard".into()),
            mouse: Some("/dev/input/by-id/my-mouse".into()),
            hugepages: Some("/dev/hugepages".into()),
            pin_cpus: vec![0, 2, 4, 6],
            aio: Aio::IoUring,
            ..Vm::default()
        };
        let command = Launch::new("win", &paths, &vm, false, false)?.command(&Pci::host())?;
        let args: Vec<_> = command.get_args().map(|s| s.to_str().unwrap()).collect();
        for expected in [
            "q35,accel=kvm,vmport=off,memory-backend=mem,smm=on",
            "driver=cfi.pflash01,property=secure,value=on",
            "if=pflash,unit=1,format=raw,file=/tmp/vm,,files/OVMF_VARS.fd",
            "if=none,id=osdisk,file=/tmp/vm,,files/disk.qcow2,format=qcow2,cache=none,aio=io_uring",
            "tpm-tis,tpmdev=tpm0",
            "if=none,id=windows,format=raw,media=cdrom,file=/tmp/a,,b.iso",
            "vfio-pci,host=0000:01:00.0",
            "vfio-pci,host=0000:01:00.1",
            "memory-backend-file,id=lg,mem-path=/dev/kvmfr0,size=32M,share=on",
            "input-linux,id=keyboard,evdev=/dev/input/by-id/my-keyboard,grab_all=on,repeat=on,grab-toggle=ctrl-ctrl",
            "input-linux,id=mouse,evdev=/dev/input/by-id/my-mouse",
            "-S",
        ] {
            assert!(args.contains(&expected), "missing {expected}");
        }
        assert!(args.iter().any(|arg| arg.starts_with("host,kvm=off,hv-")));
        assert!(Launch::new("win", &paths, &vm, true, false).is_err());
        Ok(())
    }

    #[test]
    fn dry_run_words_quote_shell_metacharacters() {
        assert_eq!(shell_quote("no,spaces"), "no,spaces");
        assert_eq!(shell_quote("one two's"), "'one two'\\''s'");
    }
}
