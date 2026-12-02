use crate::{
    app::{Action, Dialog, Entry, Manager},
    theme::*,
};
use eframe::egui::{self, Align, Color32, Context, Layout, RichText, Ui, vec2};
use gamebox::{config::Vm, host::CheckLevel, vm::State};
use std::path::Path;

fn status(entry: &Entry) -> (&str, Color32) {
    match &entry.state {
        Ok(State::Stopped) => ("Mati", MUTED),
        Ok(State::Active(status)) if status == "running" => ("Berjalan", GREEN),
        Ok(State::Active(status)) if status == "paused" => ("Dijeda", ORANGE),
        Ok(State::Active(status)) => (status, ORANGE),
        Err(_) => ("Tidak diketahui", ORANGE),
    }
}

pub fn main(app: &mut Manager, ctx: &Context) {
    egui::TopBottomPanel::top("header")
        .frame(
            egui::Frame::new()
                .fill(TOP)
                .inner_margin(egui::Margin::symmetric(24, 15)),
        )
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                egui::Frame::new()
                    .fill(PRIMARY)
                    .corner_radius(9)
                    .inner_margin(8)
                    .show(ui, |ui| {
                        ui.label(RichText::new("GB").size(17.0).strong());
                    });
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    title(ui, "GameBox", 23.0);
                    label(ui, "Manajer mesin virtual", 12.0, MUTED);
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.button("Periksa host").clicked() {
                        app.open_doctor(ctx);
                    }
                    pill(ui, "QEMU / KVM", BLUE);
                });
            });
        });

    egui::TopBottomPanel::bottom("footer")
        .frame(
            egui::Frame::new()
                .fill(TOP)
                .inner_margin(egui::Margin::symmetric(24, 10)),
        )
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                let ready = if app.busy {
                    "Sedang memproses…"
                } else if app.notice.is_empty() {
                    "Siap"
                } else {
                    &app.notice
                };
                label(ui, ready, 12.0, if app.busy { BLUE } else { MUTED });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    label(
                        ui,
                        format!("GameBox {}", env!("CARGO_PKG_VERSION")),
                        12.0,
                        MUTED,
                    );
                });
            });
        });

    egui::SidePanel::left("machine-list")
        .resizable(false)
        .exact_width(257.0)
        .frame(egui::Frame::new().fill(SIDE).inner_margin(20))
        .show(ctx, |ui| {
            ui.add_space(4.0);
            kicker(ui, "KOLEKSI");
            title(ui, "Pustaka VM", 24.0);
            label(
                ui,
                format!("{} mesin virtual", app.entries.len()),
                13.0,
                MUTED,
            );
            ui.add_space(10.0);
            if ui
                .add_enabled(
                    !app.busy && app.limits.is_some(),
                    primary("+ VM baru").min_size(vec2(ui.available_width(), 36.0)),
                )
                .clicked()
            {
                app.open_wizard(ctx);
            }
            ui.add_space(12.0);
            ui.separator();
            ui.add_space(6.0);
            egui::ScrollArea::vertical().show(ui, |ui| {
                if app.entries.is_empty() {
                    label(
                        ui,
                        if app.loading {
                            "Memuat pustaka…"
                        } else {
                            "VM yang dibuat akan muncul di sini."
                        },
                        13.0,
                        MUTED,
                    );
                }
                for entry in &app.entries {
                    let (state, color) = status(entry);
                    let selected = app.selected.as_ref() == Some(&entry.name);
                    let width = ui.available_width();
                    let response = ui
                        .scope(|ui| {
                            ui.spacing_mut().button_padding.x = 24.0;
                            ui.add(
                                egui::Button::new(
                                    RichText::new(format!("{}\n{state}", entry.name)).size(14.0),
                                )
                                .min_size(vec2(width, 52.0))
                                .fill(if selected {
                                    Color32::from_rgb(33, 52, 88)
                                } else {
                                    SURFACE
                                })
                                .stroke(egui::Stroke::new(
                                    1.0_f32,
                                    if selected { BLUE } else { LINE },
                                )),
                            )
                        })
                        .inner;
                    let r = response.rect;
                    ui.painter()
                        .circle_filled(r.left_center() + vec2(12.0, 0.0), 3.2, color);
                    if response.clicked() {
                        app.selected = Some(entry.name.clone());
                    }
                }
            });
        });

    egui::CentralPanel::default()
        .frame(egui::Frame::new().fill(BG).inner_margin(26))
        .show(ctx, |ui| {
            if let Some(err) = &app.scan_error {
                label(ui, format!("Gagal membaca pustaka VM: {err}"), 15.0, RED);
            }
            let entry = app.entries.iter().find(|entry| Some(&entry.name) == app.selected.as_ref());
            if let Some(entry) = entry {
                let name = entry.name.clone();
                let action = toolbar(ui, entry, app.busy, app.client, app.viewing);
                ui.add_space(9.0);
                ui.separator();
                ui.add_space(8.0);
                egui::ScrollArea::vertical().show(ui, |ui| details(ui, entry));
                if let Some(action) = action {
                    if matches!(action, Action::Delete | Action::Stop { force: true }) {
                        app.dialog = Some(Dialog::Confirm { name, action });
                    } else {
                        app.perform(ctx, name, action);
                    }
                }
            } else {
                kicker(ui, "RUANG KERJA");
                title(ui, "Mesin virtual", 28.0);
                label(ui, "Buat, jalankan, dan kelola VM Windows di Linux.", 15.0, MUTED);
                ui.add_space(22.0);
                let create = frame(TOP, 27).show(ui, |ui| {
                    ui.set_min_size(vec2(ui.available_width(), ui.available_height().clamp(270.0, 470.0)));
                    ui.vertical_centered(|ui| {
                        ui.add_space(42.0);
                        monitor(ui);
                        ui.add_space(8.0);
                        title(ui, if app.loading { "Memuat mesin virtual…" } else { "Belum ada VM — buat VM baru" }, 29.0);
                        label(ui, "Mulai dengan ISO Windows dan pilih perangkat keras untuk mesin virtual Anda.", 15.0, MUTED);
                        ui.add_space(13.0);
                        ui.add_enabled(!app.busy && app.limits.is_some(), primary("+ Buat VM baru")).clicked()
                    }).inner
                }).inner;
                if create { app.open_wizard(ctx); }
            }
        });
}

fn toolbar(ui: &mut Ui, entry: &Entry, busy: bool, client: bool, viewing: bool) -> Option<Action> {
    let stopped = matches!(entry.state, Ok(State::Stopped));
    let active = matches!(entry.state, Ok(State::Active(_)));
    let configured = entry
        .config
        .as_ref()
        .is_ok_and(|config| config.looking_glass.is_some());
    let mut selection = None;
    ui.horizontal_wrapped(|ui| {
        if ui
            .add_enabled(!busy && stopped && entry.config.is_ok(), primary("Mulai"))
            .on_disabled_hover_text("VM harus mati dan konfigurasinya valid.")
            .clicked()
        {
            selection = Some(Action::Start { reset: false });
        }
        for (label, action, enabled, explanation) in [
            (
                "Matikan",
                Action::Stop { force: false },
                active,
                "Tersedia saat VM berjalan (ACPI).",
            ),
            (
                "Paksa mati",
                Action::Stop { force: true },
                active,
                "Tersedia saat VM berjalan.",
            ),
            (
                "Lihat",
                Action::View,
                active && configured && client && !viewing,
                if !configured {
                    "Looking Glass belum dikonfigurasi di vm.toml."
                } else if !client {
                    "Instal looking-glass-client di Linux."
                } else if viewing {
                    "Looking Glass Client sudah terbuka."
                } else {
                    "Jalankan VM terlebih dahulu."
                },
            ),
            (
                "Hapus",
                Action::Delete,
                stopped,
                "Matikan VM sebelum menghapusnya.",
            ),
        ] {
            let response = ui
                .add_enabled(
                    !busy && enabled,
                    egui::Button::new(label).min_size(vec2(78.0, 34.0)),
                )
                .on_disabled_hover_text(explanation);
            if response.clicked() {
                selection = Some(action);
            }
        }
    });
    selection
}

fn details(ui: &mut Ui, entry: &Entry) {
    kicker(ui, "MESIN VIRTUAL");
    ui.horizontal(|ui| {
        title(ui, &entry.name, 34.0);
        let (name, color) = status(entry);
        pill(ui, name, color);
    });
    if let Err(err) = &entry.state {
        label(
            ui,
            format!("Status QMP tidak tersedia: {err}"),
            13.0,
            ORANGE,
        );
    }
    let vm = match &entry.config {
        Ok(vm) => vm,
        Err(err) => {
            label(ui, format!("Konfigurasi tidak valid: {err}"), 15.0, RED);
            return;
        }
    };
    label(ui, "Konfigurasi mesin QEMU / KVM", 14.0, MUTED);
    ui.add_space(10.0);
    metrics(ui, vm);
    ui.add_space(14.0);
    frame(TOP, 17).show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        title(ui, "Konfigurasi", 18.0);
        ui.add_space(4.0);
        egui::Grid::new("vm-details")
            .num_columns(2)
            .min_row_height(22.0)
            .spacing(vec2(18.0, 8.0))
            .show(ui, |ui| {
                row(ui, "ISO Windows", path(vm.windows_iso.as_deref()));
                row(ui, "ISO virtio-win", path(vm.virtio_iso.as_deref()));
                row(
                    ui,
                    "GPU / audio",
                    if vm.gpu.is_empty() {
                        "Tampilan virtual QEMU".into()
                    } else {
                        vm.gpu.join(", ")
                    },
                );
                row(ui, "Secure Boot", enabled(vm.secure_boot));
                row(ui, "TPM 2.0", enabled(vm.tpm));
                row(
                    ui,
                    "Looking Glass",
                    vm.looking_glass.as_ref().map_or_else(
                        || "Tidak dikonfigurasi".into(),
                        |lg| format!("{} × {} · {}", lg.width, lg.height, lg.path.display()),
                    ),
                );
                row(ui, "Keyboard evdev", path(vm.keyboard.as_deref()));
                row(ui, "Mouse evdev", path(vm.mouse.as_deref()));
            });
    });
}

pub fn enabled(value: bool) -> &'static str {
    if value { "Aktif" } else { "Nonaktif" }
}

fn path(path: Option<&Path>) -> String {
    path.map_or_else(|| "—".into(), |p| p.display().to_string())
}

pub fn row(ui: &mut Ui, name: &str, value: impl Into<String>) {
    label(ui, name, 13.0, MUTED);
    ui.add(egui::Label::new(RichText::new(value.into()).size(14.0)).wrap());
    ui.end_row();
}

fn metrics(ui: &mut Ui, vm: &Vm) {
    ui.columns(3, |columns| {
        for (ui, (name, value)) in columns.iter_mut().zip([
            ("PROSESOR", format!("{} vCPU", vm.cores)),
            ("MEMORI", format!("{} MiB", vm.memory_mib)),
            ("DISK QCOW2", format!("{} GiB", vm.disk_gib)),
        ]) {
            frame(SURFACE, 16).show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                kicker(ui, name);
                title(ui, value, 22.0);
            });
        }
    });
}

enum Answer {
    Close,
    Execute(String, Action),
    ConfirmReset(String),
}

pub fn dialog(app: &mut Manager, ctx: &Context) {
    let Some(dialog) = &app.dialog else {
        return;
    };
    let response = egui::Modal::new(egui::Id::new("manager-dialog")).frame(frame(TOP, 24)).show(ctx, |ui| {
        ui.set_width(540.0);
        match dialog {
            Dialog::Doctor(checks) => {
                kicker(ui, "DIAGNOSTIK");
                title(ui, "Kesiapan host", 27.0);
                label(ui, "Pemeriksaan Linux, KVM dan perangkat pendukung GameBox.", 14.0, MUTED);
                ui.add_space(5.0);
                if let Some(checks) = checks {
                    egui::ScrollArea::vertical().max_height(480.0).show(ui, |ui| {
                        for check in checks {
                            let color = match check.level {
                                CheckLevel::Pass => GREEN, CheckLevel::Warn => ORANGE,
                                CheckLevel::Fail => RED, CheckLevel::Info => BLUE,
                            };
                            ui.horizontal(|ui| {
                                ui.allocate_ui_with_layout(vec2(62.0, 22.0), Layout::left_to_right(Align::Center), |ui| pill(ui, check.level.label(), color));
                                ui.vertical(|ui| {
                                    title(ui, &check.label, 14.0);
                                    if let Some(hint) = check.hint { label(ui, hint, 13.0, MUTED); }
                                });
                            });
                        }
                    });
                } else { ui.spinner(); }
                ui.add_space(9.0);
                ui.add(primary("Tutup")).clicked().then_some(Answer::Close)
            }
            Dialog::Error { title: heading, detail, reset_for } => {
                pill(ui, "GALAT", RED);
                title(ui, heading, 27.0);
                egui::ScrollArea::vertical().max_height(310.0).show(ui, |ui| label(ui, detail, 15.0, MUTED));
                ui.add_space(13.0);
                ui.horizontal(|ui| {
                    if ui.button("Tutup").clicked() { return Some(Answer::Close); }
                    if let Some(name) = reset_for
                        && ui.add(primary("Opsi reset NVRAM")).clicked()
                    { return Some(Answer::ConfirmReset(name.clone())); }
                    None
                }).inner
            }
            Dialog::Confirm { name, action } => {
                pill(ui, "KONFIRMASI", ORANGE);
                title(ui, format!("{} {name}?", action.label()), 26.0);
                let text = match action {
                    Action::Delete => "Konfigurasi, disk dan data VM akan dihapus permanen.",
                    Action::Stop { force: true } => "Data yang belum disimpan bisa hilang. Gunakan hanya jika sistem tamu tidak merespons.",
                    Action::Start { reset: true } => "Cadangkan OVMF_VARS.fd terlebih dahulu. Reset mengganti pengaturan UEFI dan dapat meminta kunci pemulihan BitLocker.",
                    _ => "",
                };
                label(ui, text, 15.0, MUTED);
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    if ui.button("Batal").clicked() { return Some(Answer::Close); }
                    if ui.add(egui::Button::new(action.label()).fill(Color32::from_rgb(133, 40, 57))).clicked() {
                        return Some(Answer::Execute(name.clone(), *action));
                    }
                    None
                }).inner
            }
        }
    });
    if let Some(answer) = response.inner {
        app.dialog = None;
        match answer {
            Answer::Close => {}
            Answer::Execute(name, action) => app.perform(ctx, name, action),
            Answer::ConfirmReset(name) => {
                app.dialog = Some(Dialog::Confirm {
                    name,
                    action: Action::Start { reset: true },
                })
            }
        }
    } else if response.should_close() {
        app.dialog = None;
    }
}
