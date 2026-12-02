use crate::{
    app::{Manager, Media, Wizard},
    layout::{enabled, row},
    theme::*,
};
use eframe::egui::{self, Align, Context, Layout, RichText, Ui, vec2};
use gamebox::wizard::{STEPS, VIRTIO_URL};

const DESCRIPTIONS: [&str; 6] = [
    "Beri nama mesin virtual baru Anda.",
    "Pilih ISO untuk memasang sistem operasi dan driver.",
    "Alokasikan sumber daya dari komputer Linux ini.",
    "Opsional: teruskan GPU fisik ke mesin virtual.",
    "Atur opsi firmware yang direkomendasikan untuk Windows 11.",
    "Tinjau pilihan sebelum GameBox membuat disk VM.",
];

enum Intent {
    Close,
    Pick(Media),
    ValidateMedia,
    Create,
}

pub fn show(app: &mut Manager, ctx: &Context) {
    if app.wizard.is_none() {
        return;
    }
    let names = app.names();
    let busy = app.busy;
    let Some(wizard) = &mut app.wizard else {
        return;
    };
    let pending = busy || wizard.picking || wizard.checking;
    let response = egui::Modal::new(egui::Id::new("vm-wizard"))
        .frame(frame(TOP, 23))
        .show(ctx, |ui| {
            ui.set_width(775.0);
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    kicker(ui, "ASISTEN PEMBUATAN");
                    title(ui, "Buat mesin virtual", 27.0);
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    pill(
                        ui,
                        &format!("LANGKAH {} / {}", wizard.step + 1, STEPS.len()),
                        BLUE,
                    );
                });
            });
            ui.add_space(6.0);
            ui.separator();
            ui.add_space(5.0);
            let intent = ui
                .horizontal_top(|ui| {
                    ui.allocate_ui_with_layout(
                        vec2(174.0, 344.0),
                        Layout::top_down(Align::Min),
                        |ui| {
                            for (index, step) in STEPS.iter().enumerate() {
                                step_indicator(ui, index, step, wizard.step);
                            }
                        },
                    );
                    ui.vertical(|ui| {
                        ui.set_min_width(580.0);
                        title(ui, STEPS[wizard.step], 22.0);
                        label(ui, DESCRIPTIONS[wizard.step], 14.0, MUTED);
                        ui.add_space(9.0);
                        ui.add_enabled_ui(!pending, |ui| {
                            egui::ScrollArea::vertical()
                                .id_salt("wizard-body")
                                .max_height(265.0)
                                .show(ui, |ui| {
                                    ui.set_min_height(225.0);
                                    step_body(ui, wizard)
                                })
                                .inner
                        })
                        .inner
                    })
                    .inner
                })
                .inner;
            if let Some(error) = &wizard.error {
                frame(BG, 10).show(ui, |ui| label(ui, error, 14.0, RED));
            }
            ui.separator();
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(!pending, egui::Button::new("Batal"))
                    .clicked()
                {
                    return Some(Intent::Close);
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let last = wizard.step + 1 == STEPS.len();
                    let label = if wizard.checking {
                        "Memeriksa…"
                    } else if last && busy {
                        "Membuat…"
                    } else if last {
                        "Buat VM"
                    } else {
                        "Lanjut"
                    };
                    if ui.add_enabled(!pending, primary(label)).clicked() {
                        if wizard.step == 1 {
                            return Some(Intent::ValidateMedia);
                        } else if let Err(err) = wizard.draft.validate_step(wizard.step, &names) {
                            wizard.error = Some(format!("{err:#}"));
                        } else if last {
                            return Some(Intent::Create);
                        } else {
                            wizard.step += 1;
                            wizard.error = None;
                        }
                    }
                    if ui
                        .add_enabled(wizard.step > 0 && !pending, egui::Button::new("Kembali"))
                        .clicked()
                    {
                        wizard.step -= 1;
                        wizard.error = None;
                    }
                    None
                })
                .inner
                .or(intent)
            })
            .inner
        });
    match response.inner {
        Some(Intent::Close) => app.wizard = None,
        Some(Intent::Pick(media)) => {
            wizard.picking = true;
            app.pick(ctx, media);
        }
        Some(Intent::ValidateMedia) => {
            wizard.checking = true;
            let draft = wizard.draft.clone();
            app.validate_media(ctx, draft);
        }
        Some(Intent::Create) => {
            let draft = wizard.draft.clone();
            app.create(ctx, draft, names);
        }
        None if response.should_close() && !pending => app.wizard = None,
        None => {}
    }
}

fn step_indicator(ui: &mut Ui, index: usize, step: &str, current: usize) {
    let (fill, color) = if index == current {
        (Color32::from_rgb(32, 50, 83), BLUE)
    } else if index < current {
        (TOP, GREEN)
    } else {
        (TOP, MUTED)
    };
    egui::Frame::new()
        .fill(fill)
        .corner_radius(7)
        .inner_margin(8)
        .show(ui, |ui| {
            ui.set_min_width(146.0);
            ui.label(
                RichText::new(format!("{:02}   {step}", index + 1))
                    .size(13.0)
                    .color(color)
                    .strong(),
            );
        });
}

use eframe::egui::Color32;

fn step_body(ui: &mut Ui, wizard: &mut Wizard) -> Option<Intent> {
    let draft = &mut wizard.draft;
    match wizard.step {
        0 => {
            title(ui, "Nama mesin", 15.0);
            ui.add_sized(
                [390.0, 36.0],
                egui::TextEdit::singleline(&mut draft.name)
                    .hint_text("mis. Windows-11")
                    .char_limit(40),
            );
            label(
                ui,
                "Maksimal 40 karakter. Gunakan huruf, angka, tanda hubung, atau garis bawah.",
                13.0,
                MUTED,
            );
        }
        1 => {
            if media_row(
                ui,
                "ISO Windows",
                "Wajib · gunakan ISO instalasi dari Microsoft.",
                &mut draft.windows_iso,
            ) {
                return Some(Intent::Pick(Media::Windows));
            }
            ui.add_space(9.0);
            if media_row(
                ui,
                "ISO virtio-win",
                "Wajib · muat driver viostor agar disk terlihat saat instalasi.",
                &mut draft.virtio_iso,
            ) {
                return Some(Intent::Pick(Media::Virtio));
            }
            ui.hyperlink_to("Unduh driver virtio-win", VIRTIO_URL);
        }
        2 => {
            egui::Grid::new("resources")
                .num_columns(3)
                .spacing(vec2(16.0, 12.0))
                .show(ui, |ui| {
                    title(ui, "Prosesor", 15.0);
                    ui.add(
                        egui::DragValue::new(&mut draft.vm.cores)
                            .range(1..=draft.limits.cores)
                            .suffix(" vCPU"),
                    );
                    label(
                        ui,
                        format!("Maks. {} vCPU", draft.limits.cores),
                        13.0,
                        MUTED,
                    );
                    ui.end_row();
                    title(ui, "Memori", 15.0);
                    ui.add(
                        egui::DragValue::new(&mut draft.vm.memory_mib)
                            .range(512..=draft.limits.memory_mib)
                            .suffix(" MiB")
                            .speed(64),
                    );
                    label(
                        ui,
                        format!(
                            "Maks. {} MiB (sisakan RAM untuk host)",
                            draft.limits.memory_mib
                        ),
                        13.0,
                        MUTED,
                    );
                    ui.end_row();
                    title(ui, "Disk virtual", 15.0);
                    ui.add(
                        egui::DragValue::new(&mut draft.vm.disk_gib)
                            .range(1..=draft.limits.disk_gib.max(1))
                            .suffix(" GiB"),
                    );
                    label(
                        ui,
                        format!("{} GiB bebas di penyimpanan host", draft.limits.disk_gib),
                        13.0,
                        MUTED,
                    );
                    ui.end_row();
                });
            ui.add_space(8.0);
            label(
                ui,
                "Disk qcow2 bertambah ukurannya seiring penggunaan.",
                13.0,
                MUTED,
            );
        }
        3 => {
            frame(BG, 12).show(ui, |ui| {
                title(ui, "Tampilan virtual QEMU", 15.0);
                label(ui, "Tampilan QEMU tetap aktif kecuali Anda memilih perangkat grafis. Untuk instalasi pertama, lewati passthrough GPU.", 13.0, MUTED);
            });
            match &wizard.devices {
                Some(Ok(devices)) if devices.is_empty() => label(
                    ui,
                    "Tidak ada GPU PCI yang terdeteksi pada host ini.",
                    14.0,
                    MUTED,
                ),
                Some(Ok(devices)) => {
                    for device in devices {
                        let mut selected = draft.vm.gpu.contains(&device.bdf);
                        if ui
                            .checkbox(&mut selected, format!("{}  ·  {}", device.bdf, device.kind))
                            .changed()
                        {
                            if selected {
                                draft.vm.gpu.push(device.bdf.clone());
                            } else {
                                draft.vm.gpu.retain(|bdf| bdf != &device.bdf);
                            }
                        }
                        label(
                            ui,
                            format!(
                                "Grup {} · {} · {}",
                                device.group, device.driver, device.isolation
                            ),
                            13.0,
                            if device.isolated { MUTED } else { ORANGE },
                        );
                        if selected && device.driver != "vfio-pci" {
                            label(
                                ui,
                                "Ikat perangkat ke vfio-pci sebelum menjalankan VM.",
                                13.0,
                                ORANGE,
                            );
                        }
                        if selected && device.display {
                            label(
                                ui,
                                "Perangkat grafis ini menonaktifkan tampilan virtual QEMU.",
                                13.0,
                                ORANGE,
                            );
                        }
                    }
                }
                Some(Err(err)) => label(
                    ui,
                    format!("GPU tidak dapat diperiksa: {err}"),
                    13.0,
                    ORANGE,
                ),
                None => {
                    ui.spinner();
                }
            }
        }
        4 => {
            ui.checkbox(
                &mut draft.vm.secure_boot,
                RichText::new("Aktifkan Secure Boot").size(16.0).strong(),
            );
            label(
                ui,
                "Gunakan OVMF dengan template yang sesuai. Nonaktifkan hanya bila ISO Anda tidak mendukungnya.",
                13.0,
                MUTED,
            );
            ui.add_space(12.0);
            ui.checkbox(
                &mut draft.vm.tpm,
                RichText::new("Aktifkan TPM 2.0").size(16.0).strong(),
            );
            label(
                ui,
                "Gunakan TPM per VM melalui swtpm. Windows 11 umumnya memerlukan TPM 2.0.",
                13.0,
                MUTED,
            );
        }
        _ => {
            let vm = &draft.vm;
            egui::Grid::new("wizard-summary")
                .num_columns(2)
                .spacing(vec2(17.0, 7.0))
                .show(ui, |ui| {
                    row(ui, "Nama", &draft.name);
                    row(ui, "ISO Windows", &draft.windows_iso);
                    row(ui, "ISO virtio-win", &draft.virtio_iso);
                    row(
                        ui,
                        "Perangkat keras",
                        format!(
                            "{} vCPU · {} MiB · {} GiB",
                            vm.cores, vm.memory_mib, vm.disk_gib
                        ),
                    );
                    let display_passthrough = wizard.devices.as_ref().is_some_and(|devices| {
                        devices.as_ref().is_ok_and(|devices| {
                            devices
                                .iter()
                                .any(|device| device.display && vm.gpu.contains(&device.bdf))
                        })
                    });
                    row(
                        ui,
                        "Tampilan / GPU",
                        if display_passthrough {
                            vm.gpu.join(", ")
                        } else if vm.gpu.is_empty() {
                            "Tampilan virtual QEMU".into()
                        } else {
                            format!("Tampilan virtual QEMU · {}", vm.gpu.join(", "))
                        },
                    );
                    row(
                        ui,
                        "Secure Boot / TPM",
                        format!("{} / {}", enabled(vm.secure_boot), enabled(vm.tpm)),
                    );
                });
        }
    }
    None
}

fn media_row(ui: &mut Ui, title_text: &str, hint: &str, value: &mut String) -> bool {
    title(ui, title_text, 15.0);
    label(ui, hint, 13.0, MUTED);
    ui.horizontal(|ui| {
        ui.add_sized(
            [440.0, 34.0],
            egui::TextEdit::singleline(value)
                .hint_text(RichText::new("/home/anda/Unduhan/installer.iso").color(MUTED)),
        );
        ui.button("Pilih ISO…").clicked()
    })
    .inner
}
