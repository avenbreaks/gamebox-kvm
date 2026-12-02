# gamebox-kvm

GameBox adalah pengelola VM berbasis Rust untuk menjalankan Windows di Linux tanpa dual-boot. GameBox menggunakan QEMU/KVM, bukan menulis ulang hypervisor VirtualBox. Versi awal ini berbentuk CLI: mulai dari jendela QEMU biasa, lalu aktifkan passthrough GPU dan Looking Glass jika perangkat kerasnya mendukung.

## Instalasi

Host: Linux x86_64, Rust 1.89+, QEMU, OVMF, dan swtpm. Contoh untuk Debian/Ubuntu:

```sh
sudo apt install qemu-system-x86 qemu-system-gui qemu-utils ovmf swtpm
git clone https://github.com/avenbreaks/gamebox-kvm.git
cd gamebox-kvm
cargo install --locked --path .
gamebox doctor
```

Pastikan `~/.cargo/bin` ada di `PATH`. Aktifkan VT-x/SVM di BIOS/UEFI dan pastikan pengguna dapat membaca dan menulis `/dev/kvm` (biasanya melalui grup `kvm`; login ulang setelah mengubah grup). Jalankan VM sebagai pengguna biasa, bukan root.

## Manajer desktop

`cargo install --locked --path .` memasang dua program: `gamebox` (CLI) dan `gamebox-gui` (manajer desktop untuk X11/Wayland). Jalankan `gamebox-gui` dari terminal. GUI dan CLI memakai pustaka VM dan konfigurasi yang sama.

1. Klik **Periksa host** untuk melihat diagnostik KVM/QEMU yang sama dengan `gamebox doctor`.
2. Klik **VM baru**. Beri nama, pilih **ISO Windows** dan ISO **virtio-win**, lalu atur CPU, RAM, disk, GPU opsional, Secure Boot, dan TPM. Untuk instalasi pertama, biarkan GPU passthrough kosong. Pemilih berkas memakai portal desktop atau Zenity; jika pemilih tidak terbuka, masukkan path absolut ke ISO di kolom.
3. Klik **Buat VM**, pilih VM dari daftar, lalu klik **Mulai**. Jendela QEMU yang terpisah menampilkan installer Windows. Di installer, muat driver **viostor** dari ISO virtio-win agar disk virtual terlihat. Klik **Matikan** untuk meminta sistem tamu berhenti lewat ACPI. **Lihat** hanya aktif jika Looking Glass telah dikonfigurasi dan kliennya terpasang.

Ini memasang Windows baru pada disk virtual; belum ada fitur untuk mengimpor disk Windows dari dual-boot atau VM VirtualBox.

Agar GameBox muncul di menu aplikasi:

```sh
install -Dm644 assets/io.github.avenbreaks.gamebox.desktop \
  ~/.local/share/applications/io.github.avenbreaks.gamebox.desktop
```

Jika menu aplikasi tidak menemukan `gamebox-gui`, buka berkas launcher yang dipasang dan ganti `Exec=gamebox-gui` dengan path absolut ke binary (`~/.cargo/bin/gamebox-gui` pada instalasi Cargo biasa; tulis path lengkap, bukan `~`). Untuk instalasi CLI saja, gunakan `cargo install --locked --path . --no-default-features`.

## Coba Windows dulu tanpa passthrough

Siapkan ISO Windows dari Microsoft dan ISO [virtio-win](https://fedorapeople.org/groups/virt/virtio-win/direct-downloads/stable-virtio/). Contoh di bawah memakai Secure Boot untuk Windows 11; jika OVMF distro tidak menyediakan pasangan firmware yang dikenali, atur `firmware_code` dan `firmware_vars` dengan path absolut ke pasangan Secure Boot yang cocok (termasuk kunci Microsoft di template VARS).

```sh
gamebox create win11 --cores 4 --memory-mib 8192 --disk-gib 100 \
  --windows-iso ~/Downloads/windows.iso --virtio-iso ~/Downloads/virtio-win.iso \
  --secure-boot
gamebox show win11
gamebox start win11 --dry-run
gamebox start win11
gamebox status win11
```

Di installer Windows, muat driver **viostor** dari ISO virtio-win agar disk terlihat; instal **NetKVM** untuk jaringan. Setelah terpasang, hapus baris `windows_iso` dari konfigurasi agar ISO tidak dimuat lagi. Setiap VM menyimpan `vm.toml`, disk qcow2, salinan OVMF VARS, dan status TPM 2.0 di `~/.config/gamebox/vms/<nama>/` (atau di bawah `$XDG_CONFIG_HOME`). Cadangkan disk, VARS dan direktori `tpm-state` bersama; mengganti/menghapus TPM atau VARS dapat memicu pemulihan BitLocker.

```sh
gamebox list
gamebox stop win11           # meminta Windows mati melalui ACPI
gamebox status win11         # tunggu sampai stopped
# gamebox stop win11 --force # hanya jika macet; data bisa hilang
# gamebox delete win11 --yes # menghapus konfigurasi, disk, dan state secara permanen
```

`start --headless` tidak membuka jendela QEMU. `start --tcg` memakai emulasi CPU untuk uji tanpa KVM, bukan untuk gaming atau VFIO. `--dry-run` hanya mencetak perintah QEMU; perintah itu belum menyiapkan VARS, swtpm, atau pinning yang dilakukan GameBox.

GameBox mencatat pasangan template OVMF dan status Secure Boot yang dipakai saat membuat NVRAM. Jika template atau `secure_boot` berubah, atau NVRAM lama tidak memiliki catatan asal, GameBox menolak start tanpa mengubah NVRAM. Untuk membuat ulang NVRAM, cadangkan `OVMF_VARS.fd` dan simpan kunci pemulihan BitLocker, lalu jalankan `gamebox start win11 --reset-nvram`. Ini mengganti pengaturan UEFI, bukan disk atau status TPM.

## GPU passthrough (VFIO)

1. Gunakan iGPU atau kartu terpisah untuk tampilan Linux. Aktifkan **VT-d** (Intel) atau **AMD-Vi/IOMMU** (AMD) di firmware. Pada Intel, tambahkan `intel_iommu=on` ke parameter boot jika diperlukan. Pada AMD, kernel biasanya mengaktifkan IOMMU saat firmware menyediakannya. `iommu=pt` opsional untuk perangkat host. Terapkan perubahan melalui bootloader distro, restart, lalu periksa `gamebox doctor`.
2. Jalankan `gamebox gpu list` untuk melihat alamat BDF, fungsi audio HDMI/DP, driver aktif, serta grup IOMMU-nya. Jangan lanjut jika grup berisi perangkat lain yang dibutuhkan Linux. Status “terisolasi” berarti grup tidak berisi perangkat endpoint lain di luar GPU dan fungsi audio yang ditampilkan; periksa semua fungsi sebelum melanjutkan. Jangan ikat GPU yang sedang menyediakan tampilan host.
3. Setelah menghentikan VM, ganti contoh BDF berikut dengan hasil pemeriksaan. Perintah bind melepas driver host langsung; jalankan hanya untuk GPU yang didedikasikan ke VM.

   ```sh
   sudo ~/.cargo/bin/gamebox gpu bind 0000:01:00.0
   sudo ~/.cargo/bin/gamebox gpu bind 0000:01:00.1
   gamebox gpu list
   ```

4. Tambahkan `gpu = ["0000:01:00.0", "0000:01:00.1"]` ke bagian utama `vm.toml` (atau pakai `--gpu <BDF>` berulang ketika membuat VM). Beri pengguna akses ke perangkat VFIO yang diperlukan melalui aturan udev/grup yang terbatas. Hubungkan monitor ke GPU guest terlebih dahulu: GameBox menonaktifkan tampilan virtual QEMU saat memakai VFIO.
5. Setelah VM mati, gunakan `sudo ~/.cargo/bin/gamebox gpu unbind <BDF>` pada tiap fungsi untuk melepas VFIO dan mencoba driver host. Bind manual ini tidak menetap setelah reboot; pengaturan awal boot dan pemulihan tampilan host berbeda menurut distro dan GPU.

## Looking Glass, input, dan tuning

Instal [Looking Glass Host](https://looking-glass.io/docs/) dan driver IVSHMEM di Windows serta Looking Glass Client dengan versi yang cocok di Linux. GPU guest memerlukan monitor aktif, dummy plug, atau solusi tampilan lain yang kompatibel. Sesuaikan pengaturan berikut di `vm.toml`: ganti nilai yang sudah ada, jangan menulis kunci yang sama dua kali. Letakkan bagian `[looking_glass]` setelah opsi utama TOML.

```toml
# Opsional: gunakan path dari /dev/input/by-id untuk perangkat khusus VM
keyboard = "/dev/input/by-id/usb-KEYBOARD-event-kbd"
mouse = "/dev/input/by-id/usb-MOUSE-event-mouse"

# Opsional: satu CPU host per vCPU; sesuaikan dengan CPU dan topologi host
pin_cpus = [2, 3, 4, 5]
# hugepages = "/dev/hugepages"
# aio = "io_uring"

[looking_glass]
width = 1920
height = 1080
hdr = false
path = "/dev/shm/gamebox-win11"
```

Gunakan path shared memory berbeda untuk setiap VM. GameBox membuat berkas `/dev/shm` dengan mode `0600`; jalankan QEMU dan Looking Glass Client sebagai pengguna yang sama. Jika GameBox menolak berkas lama karena izinnya, hentikan semua proses yang memakainya lalu hapus berkas tersebut agar GameBox dapat membuatnya kembali. Untuk kvmfr, muat modul sesuai panduan Looking Glass, siapkan akses pengguna, lalu ganti path dengan `/dev/kvmfr0` atau perangkat kvmfr yang dialokasikan. Ukuran dari `--dry-run` harus cocok dengan ukuran kvmfr (32 MiB untuk contoh 1080p SDR di atas). Jalankan `gamebox view win11` setelah VM menyala dan Looking Glass Host berjalan. GameBox tidak menyiapkan SPICE; input dan audio memerlukan evdev/perangkat terpisah atau keluaran audio dari GPU.

Berikan akses baca ke perangkat input yang dipilih saja. Jika mengatur `mouse`, atur juga `keyboard`: kedua tombol **Ctrl** pada keyboard itu mengalihkan grab keyboard/mouse antara Linux dan VM. Siapkan perangkat kontrol kedua pada percobaan pertama. Untuk hugepages, reservasi memori dan mount hugetlbfs sebelum mengatur path. Default disk adalah `aio = "native"` dengan `cache=none`; `io_uring` membutuhkan dukungan kernel dan QEMU. Pilih CPU pinning berdasarkan topologi host, bukan menyalin daftar di atas tanpa memeriksa.

## Belum diuji

Pada VM cloud, GameBox berhasil mem-boot Alpine Linux dengan KVM, OVMF, dan swtpm tanpa GPU passthrough. Status QMP dan pinning vCPU diperiksa pada VM itu, bukan pada sistem Windows.

- Instalasi Windows 11, Secure Boot dengan Windows, kompatibilitas game/anti-cheat, dan performa gaming nyata.
- Bind/unbind VFIO, passthrough GPU dan audio, Looking Glass (shared memory/kvmfr), evdev, serta hugepages pada PC fisik. Tidak ada jaminan semua GPU, motherboard, atau game bekerja; beberapa game menolak VM. Jangan jadikan konfigurasi awal ini pengganti cadangan atau instalasi yang diperlukan untuk bermain.

## English summary

GameBox is an early Linux x86_64 Rust desktop manager and CLI for running Windows gaming VMs on QEMU/KVM without dual boot. It manages qcow2 disks and per-VM UEFI/TPM state, controls guests through QMP, and supports optional VFIO, Looking Glass, evdev, hugepages, and vCPU affinity. Install QEMU, OVMF and swtpm, then run `cargo install --locked --path .` and open `gamebox-gui` or run `gamebox doctor`. Windows and real-hardware gaming features have not been verified.
