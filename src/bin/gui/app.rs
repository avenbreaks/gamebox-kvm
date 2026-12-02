use crate::{layout, wizard_view};
use anyhow::Result;
use eframe::egui;
use gamebox::{
    config::{Store, Vm, on_path},
    host::{self, GpuDevice, HostCheck},
    vm::{self, NvramMismatch, State},
    wizard::{Draft, Limits},
};
use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex,
        mpsc::{self, Receiver, Sender},
    },
    thread,
    time::{Duration, Instant},
};

pub struct Entry {
    pub name: String,
    pub config: Result<Vm, String>,
    pub state: Result<State, String>,
}

struct Snapshot {
    entries: Vec<Entry>,
    client: bool,
    limits: Limits,
}

impl Snapshot {
    fn load(store: &Store) -> Result<Self> {
        let mut entries = Vec::new();
        for name in store.names()? {
            let paths = store.paths(&name)?;
            entries.push(Entry {
                name,
                config: paths.load().map_err(|err| format!("{err:#}")),
                state: vm::state(&paths).map_err(|err| format!("{err:#}")),
            });
        }
        Ok(Self {
            entries,
            client: on_path("looking-glass-client"),
            limits: Limits::detect(&store.0),
        })
    }
}

#[derive(Clone, Copy)]
pub enum Action {
    Start { reset: bool },
    Stop { force: bool },
    Delete,
    View,
}

impl Action {
    fn run(self, store: &Store, name: &str) -> Result<()> {
        let paths = store.paths(name)?;
        match self {
            Self::Start { reset } => vm::start(name, &paths, false, false, false, reset),
            Self::Stop { force } => vm::stop(&paths, force),
            Self::Delete => vm::delete(&paths),
            Self::View => vm::view(&paths),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Start { reset: false } => "Mulai",
            Self::Start { reset: true } => "Reset NVRAM & mulai",
            Self::Stop { force: false } => "Matikan",
            Self::Stop { force: true } => "Paksa mati",
            Self::Delete => "Hapus",
            Self::View => "Lihat",
        }
    }
}

pub enum Dialog {
    Doctor(Option<Vec<HostCheck>>),
    Error {
        title: String,
        detail: String,
        reset_for: Option<String>,
    },
    Confirm {
        name: String,
        action: Action,
    },
}

pub struct Wizard {
    pub draft: Draft,
    pub step: usize,
    pub error: Option<String>,
    pub devices: Option<Result<Vec<GpuDevice>, String>>,
    pub picking: bool,
    pub checking: bool,
}

#[derive(Clone, Copy)]
pub enum Media {
    Windows,
    Virtio,
}

enum Update {
    Snapshot(Result<Snapshot>),
    Doctor(Vec<HostCheck>),
    Devices(Result<Vec<GpuDevice>, String>),
    Picked(Media, Option<PathBuf>),
    MediaValidated(Result<()>),
    Created(String, Result<()>),
    Action(String, Action, Result<()>),
}

pub struct Manager {
    store: Option<Store>,
    pub entries: Vec<Entry>,
    pub selected: Option<String>,
    pub limits: Option<Limits>,
    pub busy: bool,
    pub viewing: bool,
    pub loading: bool,
    pub client: bool,
    pub dialog: Option<Dialog>,
    pub wizard: Option<Wizard>,
    pub notice: String,
    pub scan_error: Option<String>,
    next_poll: Instant,
    poll_in_flight: bool,
    vm_access: Arc<Mutex<()>>,
    tx: Sender<Update>,
    rx: Receiver<Update>,
}

impl Manager {
    pub fn new() -> Self {
        let (tx, rx) = mpsc::channel();
        let (store, dialog) = match Store::open() {
            Ok(store) => (Some(store), None),
            Err(err) => (
                None,
                Some(Dialog::Error {
                    title: "Penyimpanan VM tidak tersedia".into(),
                    detail: format!("{err:#}"),
                    reset_for: None,
                }),
            ),
        };
        Self {
            store,
            entries: Vec::new(),
            selected: None,
            limits: None,
            busy: false,
            viewing: false,
            loading: true,
            client: false,
            dialog,
            wizard: None,
            notice: String::new(),
            scan_error: None,
            next_poll: Instant::now(),
            poll_in_flight: false,
            vm_access: Arc::new(Mutex::new(())),
            tx,
            rx,
        }
    }

    fn submit(&self, ctx: &egui::Context, job: impl FnOnce() -> Update + Send + 'static) {
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        thread::spawn(move || {
            let _ = tx.send(job());
            ctx.request_repaint();
        });
    }

    fn submit_vm(&self, ctx: &egui::Context, job: impl FnOnce() -> Update + Send + 'static) {
        let access = Arc::clone(&self.vm_access);
        self.submit(ctx, move || {
            let _guard = access
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            job()
        });
    }

    pub fn open_doctor(&mut self, ctx: &egui::Context) {
        self.dialog = Some(Dialog::Doctor(None));
        self.submit(ctx, || Update::Doctor(host::doctor_checks()));
    }

    pub fn open_wizard(&mut self, ctx: &egui::Context) {
        let Some(limits) = self.limits else { return };
        self.wizard = Some(Wizard {
            draft: Draft::new(limits),
            step: 0,
            error: None,
            devices: None,
            picking: false,
            checking: false,
        });
        self.submit(ctx, || {
            Update::Devices(host::gpu_inventory().map_err(|err| format!("{err:#}")))
        });
    }

    pub fn pick(&self, ctx: &egui::Context, media: Media) {
        self.submit(ctx, move || {
            let title = match media {
                Media::Windows => "Pilih ISO Windows",
                Media::Virtio => "Pilih ISO virtio-win",
            };
            let path = rfd::FileDialog::new()
                .set_title(title)
                .add_filter("ISO", &["iso", "ISO"])
                .pick_file();
            Update::Picked(media, path)
        });
    }

    pub fn names(&self) -> Vec<String> {
        self.entries
            .iter()
            .map(|entry| entry.name.clone())
            .collect()
    }

    pub fn validate_media(&self, ctx: &egui::Context, draft: Draft) {
        self.submit(ctx, move || {
            Update::MediaValidated(draft.validate_step(1, &[]))
        });
    }

    pub fn create(&mut self, ctx: &egui::Context, draft: Draft, names: Vec<String>) {
        if let Some(store) = self.store.clone() {
            self.busy = true;
            self.submit_vm(ctx, move || {
                let name = draft.name.clone();
                let result = draft
                    .finish(&names)
                    .and_then(|(name, vm)| store.create(&name, &vm).map(|_| ()));
                Update::Created(name, result)
            });
        }
    }

    pub fn perform(&mut self, ctx: &egui::Context, name: String, action: Action) {
        if let Some(store) = self.store.clone() {
            if matches!(action, Action::View) {
                self.viewing = true;
            } else {
                self.busy = true;
            }
            let run = move || {
                let result = action.run(&store, &name);
                Update::Action(name, action, result)
            };
            if matches!(action, Action::View) {
                self.submit(ctx, run);
            } else {
                self.submit_vm(ctx, run);
            }
        }
    }

    fn receive(&mut self) {
        while let Ok(message) = self.rx.try_recv() {
            match message {
                Update::Snapshot(snapshot) => {
                    self.poll_in_flight = false;
                    self.loading = false;
                    match snapshot {
                        Ok(snapshot) => {
                            self.scan_error = None;
                            self.entries = snapshot.entries;
                            self.client = snapshot.client;
                            self.limits = Some(snapshot.limits);
                            if !self.busy
                                && self.selected.as_ref().is_none_or(|name| {
                                    !self.entries.iter().any(|entry| &entry.name == name)
                                })
                            {
                                self.selected =
                                    self.entries.first().map(|entry| entry.name.clone());
                            }
                        }
                        Err(err) => self.scan_error = Some(format!("{err:#}")),
                    }
                }
                Update::Doctor(checks) => {
                    if let Some(Dialog::Doctor(current)) = &mut self.dialog {
                        *current = Some(checks);
                    }
                }
                Update::Devices(devices) => {
                    if let Some(wizard) = &mut self.wizard {
                        wizard.devices = Some(devices);
                    }
                }
                Update::Picked(media, path) => {
                    if let Some(wizard) = &mut self.wizard {
                        wizard.picking = false;
                        if let Some(path) = path {
                            *match media {
                                Media::Windows => &mut wizard.draft.windows_iso,
                                Media::Virtio => &mut wizard.draft.virtio_iso,
                            } = path.display().to_string();
                            wizard.error = None;
                        }
                    }
                }
                Update::MediaValidated(result) => {
                    if let Some(wizard) = &mut self.wizard {
                        wizard.checking = false;
                        match result {
                            Ok(()) => {
                                wizard.step += 1;
                                wizard.error = None;
                            }
                            Err(err) => wizard.error = Some(format!("{err:#}")),
                        }
                    }
                }
                Update::Created(name, result) => {
                    self.busy = false;
                    self.next_poll = Instant::now();
                    match result {
                        Ok(()) => {
                            self.wizard = None;
                            self.selected = Some(name.clone());
                            self.notice = format!("{name} berhasil dibuat");
                        }
                        Err(err) => {
                            if let Some(wizard) = &mut self.wizard {
                                wizard.error = Some(format!("{err:#}"));
                            }
                        }
                    }
                }
                Update::Action(name, action, result) => {
                    if matches!(action, Action::View) {
                        self.viewing = false;
                    } else {
                        self.busy = false;
                    }
                    self.next_poll = Instant::now();
                    match result {
                        Ok(()) => {
                            if matches!(action, Action::Delete) {
                                self.entries.retain(|entry| entry.name != name);
                                self.selected =
                                    self.entries.first().map(|entry| entry.name.clone());
                            }
                            self.notice = match action {
                                Action::Start { .. } => format!("{name} berhasil dimulai"),
                                Action::Stop { force: false } => {
                                    "Permintaan ACPI dikirim; menunggu sistem tamu.".into()
                                }
                                Action::Stop { force: true } => {
                                    "Perintah penghentian paksa dikirim.".into()
                                }
                                Action::Delete => format!("{name} dihapus"),
                                Action::View => String::new(),
                            };
                        }
                        Err(err) => {
                            let reset_for =
                                err.downcast_ref::<NvramMismatch>().map(|_| name.clone());
                            self.dialog = Some(Dialog::Error {
                                title: format!("{} gagal", action.label()),
                                detail: format!("{err:#}"),
                                reset_for,
                            });
                        }
                    }
                }
            }
        }
    }
}

impl eframe::App for Manager {
    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        self.receive();
        if !self.poll_in_flight
            && !self.busy
            && Instant::now() >= self.next_poll
            && let Some(store) = self.store.clone()
        {
            self.poll_in_flight = true;
            self.next_poll = Instant::now() + Duration::from_secs(2);
            self.submit_vm(ctx, move || Update::Snapshot(Snapshot::load(&store)));
        }
        ctx.request_repaint_after(Duration::from_millis(350));
        layout::main(self, ctx);
        wizard_view::show(self, ctx);
        layout::dialog(self, ctx);
    }
}
