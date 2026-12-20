mod bench_ui;
mod views;

use disk_core::{Device, Discovery, Error, Health, Protocol, Report, TestRequest};
use disk_diagnostics::scan::{Options, Report as SurfaceReport};
use disk_discovery::LinuxDiscovery;
use disk_gui::{catalog::Catalog, model::History, service};
use disk_health::Policy;
use disk_security::self_test::Backend;
use disk_smart::Smartctl;
use gtk::{gio, glib, prelude::*};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc,
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use views::{body, card, label, page, scroll};

enum Reply {
    Inventory(Vec<Device>),
    BenchHistory(Vec<serde_json::Value>),
    BenchResult(
        Box<disk_benchmark::Report>,
        Vec<serde_json::Value>,
        Option<String>,
    ),
    Inspection(Box<Report>, StoredHistory),
    Scan(SurfaceReport),
    Test {
        request: TestRequest,
        estimated_seconds: Option<u64>,
    },
}

type RecordedHistory = Vec<(u64, disk_core::monitoring::Metrics)>;

#[derive(Default)]
struct StoredHistory {
    samples: RecordedHistory,
    error: Option<String>,
}

struct Ui {
    language: Catalog,
    window: gtk::ApplicationWindow,
    sidebar: gtk::ListBox,
    notebook: gtk::Notebook,
    refresh: gtk::Button,
    inspect: gtk::Button,
    status: gtk::Label,
    progress: gtk::ProgressBar,
    stop: gtk::Button,
    inventory: RefCell<Vec<Device>>,
    selection: RefCell<Option<Device>>,
    report: RefCell<Option<Rc<Report>>>,
    scan_report: RefCell<Option<Rc<SurfaceReport>>>,
    history: RefCell<History>,
    bench_history: RefCell<Vec<serde_json::Value>>,
    bench_result: RefCell<Option<Box<disk_benchmark::Report>>>,
    bench_error: RefCell<Option<String>>,
    use_system_service: Cell<bool>,
    recorded: RefCell<StoredHistory>,
    busy: Cell<bool>,
    rebuilding: Cell<bool>,
    temperature: Cell<i64>,
    endurance: Cell<u64>,
    theme: Cell<u32>,
    default_dark: bool,
    tracking: Cell<bool>,
    tracking_since: Cell<Option<Instant>>,
    cancellation: RefCell<Option<Arc<AtomicBool>>>,
}

impl Ui {
    fn policy(&self) -> Policy {
        Policy {
            temperature_warning_celsius: self.temperature.get(),
            endurance_warning_percent: self.endurance.get(),
            ..Policy::default()
        }
    }

    fn set_status(&self, text: &str) {
        self.status.set_text(text);
        self.status.set_tooltip_text(Some(text));
    }

    fn set_busy(&self, busy: bool, scan: bool) {
        self.busy.set(busy);
        self.refresh.set_sensitive(!busy);
        self.inspect
            .set_sensitive(!busy && self.selection.borrow().is_some());
        self.sidebar.set_sensitive(!busy);
        self.notebook.set_sensitive(!busy);
        self.progress.set_visible(busy);
        self.stop.set_visible(busy && scan);
    }

    fn run_job(
        self: &Rc<Self>,
        title: &str,
        scan: bool,
        job: impl FnOnce(Arc<AtomicBool>, Arc<AtomicU64>) -> Result<Reply, Error> + Send + 'static,
    ) {
        if self.busy.get() {
            return;
        }
        self.progress.set_fraction(0.0);
        self.set_status(self.language.text(title));
        self.set_busy(true, scan);
        let cancelled = Arc::new(AtomicBool::new(false));
        let percentage = Arc::new(AtomicU64::new(0));
        *self.cancellation.borrow_mut() = Some(cancelled.clone());
        let meter = percentage.clone();
        let (send, receive) = mpsc::sync_channel(1);
        if let Err(error) = std::thread::Builder::new()
            .name("desktop-diagnostics".into())
            .spawn(move || {
                let _ = send.send(job(cancelled, meter));
            })
        {
            self.cancellation.borrow_mut().take();
            self.set_busy(false, scan);
            self.set_status(&error.to_string());
            return;
        }
        let weak = Rc::downgrade(self);
        glib::timeout_add_local(Duration::from_millis(100), move || {
            let Some(ui) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            match receive.try_recv() {
                Ok(result) => {
                    ui.cancellation.borrow_mut().take();
                    ui.set_busy(false, scan);
                    ui.receive(result);
                    glib::ControlFlow::Break
                }
                Err(mpsc::TryRecvError::Empty) => {
                    if scan {
                        ui.progress
                            .set_fraction(percentage.load(Ordering::Relaxed) as f64 / 1000.0);
                    } else {
                        ui.progress.pulse();
                    }
                    glib::ControlFlow::Continue
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    ui.cancellation.borrow_mut().take();
                    ui.set_busy(false, scan);
                    ui.set_status(ui.language.text("Diagnostic worker stopped unexpectedly."));
                    glib::ControlFlow::Break
                }
            }
        });
    }

    fn receive(self: &Rc<Self>, result: Result<Reply, Error>) {
        match result {
            Err(error) => {
                if matches!(error, Error::DeviceChanged | Error::InvalidDevice(_)) {
                    self.report.borrow_mut().take();
                    self.recorded.replace(StoredHistory::default());
                    self.scan_report.borrow_mut().take();
                    self.tracking.set(false);
                    self.render();
                }
                self.set_status(&error.to_string());
            }
            Ok(Reply::BenchHistory(rows)) => {
                self.bench_history.replace(rows);
                self.bench_error.replace(None);
                self.set_status(self.language.text("Ready"));
                self.render();
            }
            Ok(Reply::BenchResult(report, rows, error)) => {
                self.bench_result.replace(Some(report));
                self.bench_history.replace(rows);
                self.bench_error.replace(error);
                self.set_status(self.language.text("Benchmark finished"));
                self.render();
            }
            Ok(Reply::Inventory(devices)) => self.populate(devices),
            Ok(Reply::Inspection(report, recorded)) => {
                self.recorded.replace(recorded);
                let previous_running =
                    self.report.borrow().as_ref().is_some_and(|report| {
                        report.diagnostics.test_execution.running == Some(true)
                    });
                let observed_running = report.diagnostics.test_execution.running;
                let now = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map_or(0, |time| time.as_secs());
                self.history.borrow_mut().record(&report, now);
                *self.report.borrow_mut() = Some(Rc::from(report));
                if self.tracking.get() && previous_running && observed_running == Some(false) {
                    self.tracking.set(false);
                    self.set_status(
                        self.language.text(
                            "Device self-test finished. See firmware history for the outcome.",
                        ),
                    );
                } else {
                    if !previous_running
                        && observed_running != Some(true)
                        && self
                            .tracking_since
                            .get()
                            .is_some_and(|time| time.elapsed() > Duration::from_secs(60))
                    {
                        self.tracking.set(false);
                    }
                    self.set_status(self.language.text("Ready"));
                }
                self.render();
            }
            Ok(Reply::Scan(report)) => {
                let status = match report.stop {
                    disk_diagnostics::scan::Stop::Complete => "Scan finished",
                    disk_diagnostics::scan::Stop::Cancelled => "Scan stopped",
                    disk_diagnostics::scan::Stop::Timeout => "Scan timed out",
                    _ => "Scan interrupted",
                };
                *self.scan_report.borrow_mut() = Some(Rc::new(report));
                self.set_status(self.language.text(status));
                self.render();
            }
            Ok(Reply::Test {
                request,
                estimated_seconds,
            }) => {
                let label = self.language.text(if request == TestRequest::Cancel {
                    "Abort requested."
                } else {
                    "Test command accepted."
                });
                let message = estimated_seconds.map_or_else(
                    || label.to_owned(),
                    |seconds| {
                        format!(
                            "{label}  {} · {seconds}s",
                            self.language.text("Estimated duration")
                        )
                    },
                );
                self.set_status(&message);
                if request != TestRequest::Offline {
                    self.tracking.set(true);
                    self.tracking_since.set(Some(Instant::now()));
                }
            }
        }
    }

    fn populate(self: &Rc<Self>, devices: Vec<Device>) {
        let previous = self.selection.borrow().clone();
        let mut selected = None;
        self.rebuilding.set(true);
        while let Some(child) = self.sidebar.first_child() {
            self.sidebar.remove(&child);
        }
        let count = devices
            .iter()
            .filter(|device| service::is_whole_disk(device))
            .count();
        for (index, device) in devices
            .iter()
            .enumerate()
            .filter(|(_, device)| service::is_whole_disk(device))
        {
            let row = gtk::ListBoxRow::new();
            row.set_widget_name(&index.to_string());
            let line = gtk::Box::new(gtk::Orientation::Horizontal, 9);
            let icon = gtk::Image::from_icon_name(if device.transport.as_deref() == Some("usb") {
                "drive-removable-media-symbolic"
            } else {
                "drive-harddisk-symbolic"
            });
            icon.add_css_class("device-icon");
            line.append(&icon);
            let labels = gtk::Box::new(gtk::Orientation::Vertical, 4);
            let model = label(
                device.model.as_deref().unwrap_or(&device.kernel_name),
                "device-model",
            );
            model.set_ellipsize(gtk::pango::EllipsizeMode::End);
            model.set_max_width_chars(25);
            labels.append(&model);
            labels.append(&label(
                &format!(
                    "{}  ·  {}",
                    device.path.display(),
                    views::bytes(device.capacity_bytes)
                ),
                "muted",
            ));
            line.append(&labels);
            row.set_child(Some(&line));
            self.sidebar.append(&row);
            if previous
                .as_ref()
                .is_some_and(|old| service::same_attachment(old, device))
            {
                selected = Some(row);
            }
        }
        *self.inventory.borrow_mut() = devices;
        if selected.is_none() {
            selected = self.sidebar.row_at_index(0);
            self.selection.borrow_mut().take();
        }
        self.sidebar.select_row(selected.as_ref());
        self.rebuilding.set(false);
        self.select(selected.as_ref());
        self.set_status(self.language.text(if count == 0 {
            "No devices found"
        } else {
            "Ready"
        }));
    }

    fn select(self: &Rc<Self>, row: Option<&gtk::ListBoxRow>) {
        if self.rebuilding.get() {
            return;
        }
        let selected = row
            .and_then(|row| row.widget_name().parse::<usize>().ok())
            .and_then(|index| self.inventory.borrow().get(index).cloned());
        let changed = match (selected.as_ref(), self.selection.borrow().as_ref()) {
            (Some(left), Some(right)) => !service::same_attachment(left, right),
            _ => true,
        };
        *self.selection.borrow_mut() = selected;
        if changed {
            self.report.borrow_mut().take();
            self.recorded.replace(StoredHistory::default());
            self.scan_report.borrow_mut().take();
            self.tracking.set(false);
            self.set_status(self.language.text("No inspection yet"));
        }
        self.inspect
            .set_sensitive(self.selection.borrow().is_some());
        self.render();
    }

    fn refresh(self: &Rc<Self>) {
        self.run_job("Refreshing devices…", false, |_, _| {
            LinuxDiscovery.discover().map(Reply::Inventory)
        });
    }

    fn inspect(self: &Rc<Self>) {
        let Some(device) = self.selection.borrow().clone() else {
            return;
        };
        let policy = self.policy();
        let use_service = self.use_system_service.get();
        self.run_job("Inspecting device…", false, move |_, _| {
            let report = if use_service {
                service::inspect(
                    LinuxDiscovery,
                    disk_ipc::SystemDiagnostics { interactive: true },
                    policy,
                    &device,
                )?
            } else {
                service::inspect(LinuxDiscovery, Smartctl, policy, &device)?
            };
            let recorded = match service::recorded_history(&device) {
                Ok(samples) => StoredHistory {
                    samples,
                    error: None,
                },
                Err(error) => StoredHistory {
                    samples: Vec::new(),
                    error: Some(error.to_string()),
                },
            };
            Ok(Reply::Inspection(Box::new(report), recorded))
        });
    }

    fn confirm(self: &Rc<Self>, action: impl FnOnce(bool) + 'static) {
        let critical = self.report.borrow().as_ref().is_some_and(|report| {
            matches!(report.assessment.health, Health::Critical | Health::Failed)
        });
        if !critical {
            action(false);
            return;
        }
        let dialog = gtk::MessageDialog::builder()
            .transient_for(&self.window)
            .modal(true)
            .message_type(gtk::MessageType::Warning)
            .text(self.language.text("Device is critically unhealthy"))
            .secondary_text(
                self.language
                    .text("Back up important data before adding diagnostic load to this device."),
            )
            .build();
        dialog.add_button(self.language.text("Cancel"), gtk::ResponseType::Cancel);
        dialog.add_button(self.language.text("Continue"), gtk::ResponseType::Accept);
        dialog.set_default_response(gtk::ResponseType::Cancel);
        let action = RefCell::new(Some(action));
        dialog.connect_response(move |dialog, response| {
            dialog.close();
            if response == gtk::ResponseType::Accept
                && let Some(action) = action.borrow_mut().take()
            {
                action(true);
            }
        });
        dialog.present();
    }

    fn issue_test(self: &Rc<Self>, request: TestRequest, confirmed: bool) {
        let Some(device) = self.selection.borrow().clone() else {
            return;
        };
        let policy = self.policy();
        let use_service = self.use_system_service.get();
        self.run_job("Sending self-test command…", false, move |_, _| {
            let estimated_seconds = if use_service {
                disk_ipc::system_self_test(&device, request, true)?;
                None
            } else {
                service::issue_test(&device, &policy, request, confirmed)?.estimated_seconds
            };
            Ok(Reply::Test {
                request,
                estimated_seconds,
            })
        });
    }

    fn surface(self: &Rc<Self>, options: Options, confirmed: bool) {
        let Some(device) = self.selection.borrow().clone() else {
            return;
        };
        let policy = self.policy();
        self.run_job(
            "Surface scan in progress…",
            true,
            move |cancelled, progress| {
                service::surface_scan(
                    &device,
                    &policy,
                    &options,
                    confirmed,
                    || cancelled.load(Ordering::Relaxed),
                    |p| {
                        let tenths = (u128::from(p.attempted) * 1000 / u128::from(p.total)) as u64;
                        progress.store(tenths, Ordering::Relaxed);
                    },
                )
                .map(Reply::Scan)
            },
        );
    }

    fn append_tab(&self, name: &str, content: &gtk::Box) {
        self.notebook
            .append_page(&scroll(content), Some(&label(self.language.text(name), "")));
    }

    fn render(self: &Rc<Self>) {
        let selected_page = self.notebook.current_page().unwrap_or(0);
        while self.notebook.n_pages() > 0 {
            self.notebook.remove_page(Some(0));
        }
        let device = self.selection.borrow().clone();
        let report = self.report.borrow().clone();
        let related: Vec<_> = self
            .inventory
            .borrow()
            .iter()
            .filter(|candidate| {
                device
                    .as_ref()
                    .is_some_and(|disk| candidate.parent.as_deref() == Some(&disk.kernel_name))
            })
            .cloned()
            .collect();
        let dashboard =
            views::dashboard(self.language, device.as_ref(), report.as_deref(), &related);
        self.append_tab("Dashboard", &dashboard);
        if let Some(device) = &device {
            self.append_tab(
                "Device information",
                &views::information(self.language, device, report.as_deref(), &related),
            );
            if let Some(report) = report.as_ref() {
                self.append_tab(
                    "SMART attributes",
                    &views::attributes(self.language, report.clone(), &self.history.borrow()),
                );
                self.append_tab("Error logs", &views::errors(self.language, report));
                self.append_tab("Self-tests", &self.test_page(report));
                self.append_tab("Surface analysis", &self.scan_page());
                self.append_tab(
                    "History",
                    &views::history(
                        self.language,
                        report,
                        &self.history.borrow(),
                        &self.recorded.borrow(),
                    ),
                );
                let alerts = page();
                alerts.append(&views::findings(self.language, report));
                self.append_tab("Alerts", &alerts);
                self.append_tab("Reports", &self.reports(report));
            }
        }
        self.append_tab("Benchmark", &bench_ui::build(self));
        self.append_tab("Settings", &self.settings());
        self.notebook
            .set_current_page(Some(selected_page.min(self.notebook.n_pages() - 1)));
    }

    fn test_page(self: &Rc<Self>, report: &Report) -> gtk::Box {
        let content = page();
        let actions = card();
        let snapshot = &report.diagnostics;
        let execution = &snapshot.test_execution;
        let active = execution.running == Some(true) || execution.offline_running == Some(true);
        if active {
            actions
                .append(&body(self.language.text(
                    "Wait for the active test to finish or cancel it if supported.",
                )));
            if let Some(progress) = snapshot.test_completed_percent {
                let bar = gtk::ProgressBar::builder()
                    .show_text(true)
                    .fraction(f64::from(progress) / 100.0)
                    .text(format!("{progress}%"))
                    .build();
                actions.append(&bar);
            }
        }
        let command_backend =
            Backend::from_probe(snapshot.protocol, snapshot.smartctl_device_type.as_deref())
                .is_some();
        if command_backend
            && (execution.running == Some(true)
                || execution.offline_running == Some(true)
                    && execution.offline_abort_supported == Some(true))
        {
            let stop = gtk::Button::with_label(self.language.text("Cancel test"));
            stop.set_halign(gtk::Align::Start);
            let weak = Rc::downgrade(self);
            stop.connect_clicked(move |_| {
                if let Some(ui) = weak.upgrade() {
                    ui.issue_test(TestRequest::Cancel, false);
                }
            });
            actions.append(&stop);
        }
        let tests: Vec<_> = [
            (
                "Short",
                snapshot.test_capabilities.short,
                TestRequest::Short,
                execution
                    .short_minutes
                    .and_then(|mins| mins.checked_mul(60)),
            ),
            (
                "Extended",
                snapshot.test_capabilities.extended,
                TestRequest::Extended,
                execution
                    .extended_minutes
                    .and_then(|mins| mins.checked_mul(60)),
            ),
            (
                "Conveyance",
                snapshot.test_capabilities.conveyance,
                TestRequest::Conveyance,
                execution
                    .conveyance_minutes
                    .and_then(|mins| mins.checked_mul(60)),
            ),
            (
                "Selective",
                snapshot.test_capabilities.selective,
                TestRequest::Selective {
                    first_lba: 0,
                    last_lba: 0,
                },
                None,
            ),
            (
                "Offline",
                snapshot.test_capabilities.offline,
                TestRequest::Offline,
                execution.offline_seconds,
            ),
        ]
        .into_iter()
        .filter(|(_, supported, request, _)| {
            *supported == Some(true)
                && (!self.use_system_service.get()
                    || matches!(request, TestRequest::Short | TestRequest::Extended))
        })
        .collect();
        let idle = execution.running == Some(false)
            && (snapshot.protocol != Protocol::Ata || execution.offline_running == Some(false));
        if command_backend && idle && !tests.is_empty() {
            let names: Vec<_> = tests
                .iter()
                .map(|(name, _, _, _)| self.language.text(name))
                .collect();
            let picker = gtk::DropDown::from_strings(&names);
            picker.update_property(&[gtk::accessible::Property::Label(
                self.language.text("Test type"),
            )]);
            let start = gtk::Button::with_label(self.language.text("Start test"));
            start.add_css_class("suggested-action");
            let controls = gtk::Box::new(gtk::Orientation::Horizontal, 8);
            controls.append(&picker);
            controls.append(&start);
            actions.append(&controls);
            let estimate = label("", "muted");
            actions.append(&estimate);
            let first = number_entry(self.language.text("First LBA"), "0");
            let last = number_entry(self.language.text("Last LBA"), "0");
            let range = gtk::Box::new(gtk::Orientation::Horizontal, 8);
            for (title, entry) in [("First LBA", &first), ("Last LBA", &last)] {
                let field = gtk::Box::new(gtk::Orientation::Vertical, 5);
                field.append(&label(self.language.text(title), "muted"));
                field.append(entry);
                range.append(&field);
            }
            actions.append(&range);
            let tests = Rc::new(tests);
            let update = {
                let language = self.language;
                let tests = tests.clone();
                move |picker: &gtk::DropDown| {
                    if let Some((_, _, request, seconds)) = tests.get(picker.selected() as usize) {
                        range.set_visible(matches!(request, TestRequest::Selective { .. }));
                        estimate.set_text(&format!(
                            "{} · {}",
                            language.text("Estimated duration"),
                            views::optional(seconds.map(|seconds| format!("{seconds}s")))
                        ));
                    }
                }
            };
            update(&picker);
            picker.connect_selected_notify(update);
            let weak = Rc::downgrade(self);
            start.connect_clicked(move |_| {
                let Some(ui) = weak.upgrade() else {
                    return;
                };
                let Some((_, _, mut request, _)) = tests.get(picker.selected() as usize).copied()
                else {
                    return;
                };
                if matches!(request, TestRequest::Selective { .. }) {
                    let range = first
                        .text()
                        .parse::<u64>()
                        .ok()
                        .zip(last.text().parse::<u64>().ok());
                    let Some((first_lba, last_lba)) = range.filter(|(first, last)| first <= last)
                    else {
                        ui.set_status(ui.language.text("Invalid logical block range."));
                        return;
                    };
                    request = TestRequest::Selective {
                        first_lba,
                        last_lba,
                    };
                }
                if request == TestRequest::Offline {
                    ui.tracking.set(false);
                }
                let weak = Rc::downgrade(&ui);
                ui.confirm(move |confirmed| {
                    if let Some(ui) = weak.upgrade() {
                        ui.issue_test(request, confirmed);
                    }
                });
            });
        } else if !active {
            actions.append(&body(
                self.language
                    .text("No controllable tests were confirmed for this device."),
            ));
        }
        content.append(&actions);
        views::test_history(self.language, &content, report);
        content
    }

    fn scan_page(self: &Rc<Self>) -> gtk::Box {
        let content = page();
        let panel = card();
        panel
            .append(&body(self.language.text(
                "Logical block addresses, not physical platter positions.",
            )));
        let fields = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let first = number_entry(self.language.text("Starting LBA"), "0");
        let count = number_entry(self.language.text("Sector count"), "");
        count.set_placeholder_text(Some(self.language.text("To end of device")));
        let block = gtk::SpinButton::with_range(1.0, 8192.0, 1.0);
        block.set_value(1024.0);
        block.update_property(&[gtk::accessible::Property::Label(
            self.language.text("Block size (KiB)"),
        )]);
        for (title, widget) in [
            ("Starting LBA", first.clone().upcast::<gtk::Widget>()),
            ("Sector count", count.clone().upcast()),
            ("Block size (KiB)", block.clone().upcast()),
        ] {
            let field = gtk::Box::new(gtk::Orientation::Vertical, 5);
            field.append(&label(self.language.text(title), "muted"));
            field.append(&widget);
            fields.append(&field);
        }
        panel.append(&fields);
        let start = gtk::Button::with_label(self.language.text("Start read-only scan"));
        start.set_halign(gtk::Align::Start);
        start.add_css_class("suggested-action");
        panel.append(&start);
        content.append(&panel);
        let weak = Rc::downgrade(self);
        start.connect_clicked(move |_| {
            let Some(ui) = weak.upgrade() else {
                return;
            };
            let start = first.text().parse::<u64>();
            let count = count.text();
            let count = if count.is_empty() {
                Ok(None)
            } else {
                count.parse::<u64>().map(Some)
            };
            let (Ok(start_lba), Ok(sector_count)) = (start, count) else {
                ui.set_status(ui.language.text("Invalid logical block range."));
                return;
            };
            let options = Options {
                start_lba,
                sector_count,
                block_size: block.value_as_int() as usize * 1024,
                slow: Duration::from_millis(50),
                severe: Duration::from_millis(250),
                read_timeout: Duration::from_secs(30),
                total_timeout: Duration::from_secs(86400),
            };
            let weak = Rc::downgrade(&ui);
            ui.confirm(move |confirmed| {
                if let Some(ui) = weak.upgrade() {
                    ui.surface(options, confirmed);
                }
            });
        });
        if let Some(report) = self.scan_report.borrow().as_ref() {
            content.append(&views::surface_map(self.language, report));
        } else {
            content.append(&body(self.language.text("No scan report yet.")));
        }
        content
    }

    fn reports(self: &Rc<Self>, report: &Rc<Report>) -> gtk::Box {
        let content = page();
        let panel = card();
        panel.append(&body(self.language.text(
            "Reports may contain serial numbers and other device identifiers.",
        )));
        let button = gtk::Button::with_label(self.language.text("Save JSON report"));
        button.set_halign(gtk::Align::Start);
        let weak = Rc::downgrade(self);
        let snapshot = report.clone();
        button.connect_clicked(move |_| {
            if let Some(ui) = weak.upgrade() {
                ui.save_report(
                    serde_json::to_vec_pretty(&snapshot.as_ref()),
                    "inspection.json",
                );
            }
        });
        panel.append(&button);
        if let Some(scan) = self.scan_report.borrow().clone() {
            let button = gtk::Button::with_label(self.language.text("Save scan report"));
            button.set_halign(gtk::Align::Start);
            let weak = Rc::downgrade(self);
            button.connect_clicked(move |_| {
                if let Some(ui) = weak.upgrade() {
                    ui.save_report(
                        serde_json::to_vec_pretty(&scan.as_ref()),
                        "surface-scan.json",
                    );
                }
            });
            panel.append(&button);
        }
        content.append(&panel);
        content
    }

    fn save_report(self: &Rc<Self>, bytes: Result<Vec<u8>, serde_json::Error>, name: &str) {
        let bytes = match bytes {
            Ok(bytes) => bytes,
            Err(error) => {
                self.set_status(&error.to_string());
                return;
            }
        };
        let dialog = gtk::FileChooserNative::builder()
            .title(self.language.text("Save JSON report"))
            .transient_for(&self.window)
            .modal(true)
            .action(gtk::FileChooserAction::Save)
            .accept_label(self.language.text("Save"))
            .cancel_label(self.language.text("Cancel"))
            .build();
        dialog.set_current_name(name);
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            if dialog.run_future().await != gtk::ResponseType::Accept {
                return;
            }
            if let Some(file) = dialog.file() {
                file.replace_contents_async(
                    bytes,
                    None,
                    false,
                    gio::FileCreateFlags::PRIVATE | gio::FileCreateFlags::REPLACE_DESTINATION,
                    gio::Cancellable::NONE,
                    move |result| {
                        if let Some(ui) = weak.upgrade() {
                            match result {
                                Ok(_) => ui.set_status(ui.language.text("Report saved")),
                                Err((_, error)) => ui.set_status(&error.to_string()),
                            }
                        }
                    },
                );
            }
            dialog.destroy();
        });
    }

    fn settings(self: &Rc<Self>) -> gtk::Box {
        let content = page();
        let panel = card();
        let theme = gtk::DropDown::from_strings(
            &["System", "Light", "Dark"].map(|name| self.language.text(name)),
        );
        theme.set_selected(self.theme.get());
        theme.update_property(&[gtk::accessible::Property::Label(
            self.language.text("Theme"),
        )]);
        let weak = Rc::downgrade(self);
        theme.connect_selected_notify(move |theme| {
            if let Some(ui) = weak.upgrade() {
                ui.theme.set(theme.selected());
                if let Some(settings) = gtk::Settings::default() {
                    settings.set_gtk_application_prefer_dark_theme(match theme.selected() {
                        1 => false,
                        2 => true,
                        _ => ui.default_dark,
                    });
                }
            }
        });
        let system =
            gtk::CheckButton::with_label(self.language.text("Use authorized system diagnostics"));
        system.set_active(self.use_system_service.get());
        let weak = Rc::downgrade(self);
        system.connect_toggled(move |switch| {
            if let Some(ui) = weak.upgrade() {
                ui.use_system_service.set(switch.is_active());
                ui.render();
            }
        });
        panel.append(&system);
        panel.append(&label(self.language.text("Theme"), "panel-title"));
        panel.append(&theme);
        for (title, minimum, maximum, value) in [
            (
                "Temperature warning (°C)",
                1.0,
                150.0,
                self.temperature.get() as f64,
            ),
            (
                "Endurance warning (%)",
                1.0,
                100.0,
                self.endurance.get() as f64,
            ),
        ] {
            let field = gtk::SpinButton::with_range(minimum, maximum, 1.0);
            field.set_value(value);
            field.set_halign(gtk::Align::Start);
            field.update_property(&[gtk::accessible::Property::Label(self.language.text(title))]);
            let weak = Rc::downgrade(self);
            field.connect_value_changed(move |field| {
                if let Some(ui) = weak.upgrade() {
                    if title == "Temperature warning (°C)" {
                        ui.temperature.set(i64::from(field.value_as_int()));
                    } else {
                        ui.endurance.set(field.value_as_int() as u64);
                    }
                }
            });
            panel.append(&label(self.language.text(title), "panel-title"));
            panel.append(&field);
        }
        panel.append(&body(
            self.language
                .text("Threshold changes apply to the next inspection."),
        ));
        content.append(&panel);
        content
    }
}

fn number_entry(name: &str, initial: &str) -> gtk::Entry {
    let entry = gtk::Entry::builder()
        .placeholder_text(name)
        .text(initial)
        .input_purpose(gtk::InputPurpose::Digits)
        .width_chars(14)
        .max_length(20)
        .build();
    entry.update_property(&[gtk::accessible::Property::Label(name)]);
    entry
}

fn build_shell(app: &gtk::Application, language: Catalog) -> Rc<Ui> {
    let window = gtk::ApplicationWindow::builder()
        .title("OxideDisk")
        .application(app)
        .default_width(1160)
        .default_height(790)
        .build();
    let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let header = gtk::Box::new(gtk::Orientation::Horizontal, 11);
    header.add_css_class("topbar");
    let icon = gtk::Image::from_icon_name("drive-harddisk-symbolic");
    icon.add_css_class("brand-mark");
    header.append(&icon);
    let title = label("OxideDisk", "brand");
    title.set_hexpand(true);
    header.append(&title);
    let refresh = gtk::Button::from_icon_name("view-refresh-symbolic");
    refresh.set_tooltip_text(Some(language.text("Refresh devices")));
    refresh.update_property(&[gtk::accessible::Property::Label(
        language.text("Refresh devices"),
    )]);
    header.append(&refresh);
    let inspect = gtk::Button::with_label(language.text("Inspect"));
    inspect.add_css_class("suggested-action");
    inspect.set_sensitive(false);
    header.append(&inspect);
    root.append(&header);

    let split = gtk::Paned::new(gtk::Orientation::Horizontal);
    split.set_position(253);
    split.set_resize_start_child(false);
    split.set_shrink_start_child(false);
    split.set_vexpand(true);
    let devices = gtk::Box::new(gtk::Orientation::Vertical, 10);
    devices.set_width_request(192);
    devices.add_css_class("sidebar");
    let sidebar_title = label(language.text("Devices"), "sidebar-heading");
    sidebar_title.set_margin_start(16);
    sidebar_title.set_margin_top(19);
    devices.append(&sidebar_title);
    let sidebar = gtk::ListBox::builder()
        .css_classes(["device-list"])
        .selection_mode(gtk::SelectionMode::Single)
        .build();
    sidebar.update_property(&[gtk::accessible::Property::Label(language.text("Devices"))]);
    devices.append(&scroll(&sidebar));
    split.set_start_child(Some(&devices));
    let notebook = gtk::Notebook::builder()
        .scrollable(true)
        .hexpand(true)
        .vexpand(true)
        .css_classes(["inspector"])
        .build();
    split.set_end_child(Some(&notebook));
    root.append(&split);

    let strip = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    strip.add_css_class("statusbar");
    let status = label(language.text("Ready"), "muted");
    status.set_ellipsize(gtk::pango::EllipsizeMode::End);
    status.set_hexpand(true);
    strip.append(&status);
    let progress = gtk::ProgressBar::builder()
        .visible(false)
        .width_request(175)
        .build();
    progress.update_property(&[gtk::accessible::Property::Label(
        language.text("Operation progress"),
    )]);
    strip.append(&progress);
    let stop = gtk::Button::with_label(language.text("Stop scan"));
    stop.set_visible(false);
    strip.append(&stop);
    root.append(&strip);
    window.set_child(Some(&root));

    let ui = Rc::new(Ui {
        language,
        window,
        sidebar,
        notebook,
        refresh,
        inspect,
        status,
        progress,
        stop,
        inventory: RefCell::default(),
        selection: RefCell::default(),
        report: RefCell::default(),
        history: RefCell::default(),
        bench_history: RefCell::default(),
        bench_result: RefCell::default(),
        bench_error: RefCell::default(),
        use_system_service: Cell::new(false),
        recorded: RefCell::default(),
        scan_report: RefCell::default(),
        busy: Cell::new(false),
        rebuilding: Cell::new(false),
        temperature: Cell::new(55),
        endurance: Cell::new(90),
        theme: Cell::new(0),
        default_dark: gtk::Settings::default()
            .is_some_and(|setting| setting.is_gtk_application_prefer_dark_theme()),
        tracking: Cell::new(false),
        tracking_since: Cell::new(None),
        cancellation: RefCell::default(),
    });
    connect_controls(app, &ui);
    ui.render();
    ui
}

fn connect_controls(app: &gtk::Application, ui: &Rc<Ui>) {
    let weak = Rc::downgrade(ui);
    ui.sidebar.connect_row_selected(move |_, row| {
        if let Some(ui) = weak.upgrade() {
            ui.select(row);
        }
    });
    let weak = Rc::downgrade(ui);
    ui.refresh.connect_clicked(move |_| {
        if let Some(ui) = weak.upgrade() {
            ui.refresh();
        }
    });
    let weak = Rc::downgrade(ui);
    ui.inspect.connect_clicked(move |_| {
        if let Some(ui) = weak.upgrade() {
            ui.inspect();
        }
    });
    let weak = Rc::downgrade(ui);
    ui.stop.connect_clicked(move |_| {
        if let Some(ui) = weak.upgrade()
            && let Some(cancelled) = ui.cancellation.borrow().as_ref()
        {
            cancelled.store(true, Ordering::Relaxed);
        }
    });
    let action = gio::SimpleAction::new("inspect", None);
    let weak = Rc::downgrade(ui);
    action.connect_activate(move |_, _| {
        if let Some(ui) = weak.upgrade() {
            ui.inspect();
        }
    });
    ui.window.add_action(&action);
    app.set_accels_for_action("win.inspect", &["F5"]);
    let weak = Rc::downgrade(ui);
    glib::timeout_add_local(Duration::from_secs(15), move || {
        let Some(ui) = weak.upgrade() else {
            return glib::ControlFlow::Break;
        };
        if ui.tracking.get() && !ui.busy.get() && !ui.use_system_service.get() {
            ui.inspect();
        }
        glib::ControlFlow::Continue
    });
}

fn main() -> glib::ExitCode {
    let language = Catalog::environment();
    // SAFETY: geteuid reads process credentials and uses no pointers.
    if unsafe { libc::geteuid() } == 0 {
        eprintln!("{}", language.text("OxideDisk must run as a regular user."));
        return glib::ExitCode::FAILURE;
    }
    let app = gtk::Application::builder()
        .application_id("io.github.theboymurky.OxideDisk")
        .build();
    let state = Rc::new(RefCell::new(None::<Rc<Ui>>));
    app.connect_activate(move |app| {
        if let Some(ui) = state.borrow().as_ref() {
            ui.window.present();
            return;
        }
        if let Some(display) = gtk::gdk::Display::default() {
            let css = gtk::CssProvider::new();
            css.load_from_data(include_str!("desktop.css"));
            gtk::style_context_add_provider_for_display(
                &display,
                &css,
                gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
            );
        }
        let ui = build_shell(app, language);
        let weak = Rc::downgrade(&ui);
        let active = Rc::downgrade(&state);
        ui.window.connect_close_request(move |_| {
            if let Some(ui) = weak.upgrade()
                && let Some(cancelled) = ui.cancellation.borrow().as_ref()
            {
                cancelled.store(true, Ordering::Relaxed);
            }
            if let Some(active) = active.upgrade() {
                active.borrow_mut().take();
            }
            glib::Propagation::Proceed
        });
        ui.window.present();
        ui.refresh();
        *state.borrow_mut() = Some(ui);
    });
    app.run()
}

#[cfg(test)]
#[path = "../tests/support/mod.rs"]
mod test_support;

#[cfg(test)]
mod tests {
    use super::*;
    use test_support::{Inventory, SmartFixture, disk};

    fn descendants<T: IsA<gtk::Widget>>(root: &T) -> Vec<gtk::Widget> {
        let mut found = Vec::new();
        let mut next = root.first_child();
        while let Some(widget) = next {
            found.extend(descendants(&widget));
            next = widget.next_sibling();
            found.push(widget);
        }
        found
    }

    #[test]
    #[ignore = "requires an X11 or Wayland display"]
    fn native_window_renders_critical_fixture_and_filters_attributes() {
        gtk::init().unwrap();
        let app = gtk::Application::builder()
            .application_id("io.github.theboymurky.OxideDisk.GuiTest")
            .flags(gio::ApplicationFlags::NON_UNIQUE)
            .build();
        app.register(gio::Cancellable::NONE).unwrap();
        let language = Catalog::from_locale("pt_BR");
        let css = gtk::CssProvider::new();
        css.connect_parsing_error(|_, _, error| panic!("desktop CSS: {error}"));
        css.load_from_data(include_str!("desktop.css"));
        let display = gtk::gdk::Display::default().unwrap();
        gtk::style_context_add_provider_for_display(
            &display,
            &css,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
        let ui = build_shell(&app, language);
        let device = disk();
        ui.populate(vec![device.clone()]);
        assert!(ui.inspect.is_sensitive());
        let receipt = service::inspect(
            Inventory(device.clone()),
            SmartFixture,
            Policy::default(),
            &device,
        )
        .unwrap();
        ui.receive(Ok(Reply::Inspection(
            Box::new(receipt),
            StoredHistory::default(),
        )));
        assert_eq!(ui.notebook.n_pages(), 11);
        ui.window.present();
        let main = glib::MainContext::default();
        while main.pending() {
            main.iteration(false);
        }
        assert!(
            descendants(&ui.window)
                .into_iter()
                .filter_map(|widget| widget.downcast::<gtk::Label>().ok())
                .any(|label| label.text() == "Crítico")
        );
        ui.notebook.set_current_page(Some(2));
        let table = ui.notebook.nth_page(Some(2)).unwrap();
        let widgets = descendants(&table);
        let search = widgets
            .iter()
            .find_map(|widget| widget.clone().downcast::<gtk::SearchEntry>().ok())
            .unwrap();
        search.set_text("197");
        search.emit_by_name::<()>("search-changed", &[]);
        let attributes = widgets
            .iter()
            .find_map(|widget| widget.clone().downcast::<gtk::ListBox>().ok())
            .unwrap();
        assert!(attributes.row_at_index(0).is_some());
        assert!(attributes.row_at_index(1).is_none());
        let row = attributes.row_at_index(0).unwrap();
        attributes.select_row(Some(&row));
        assert!(
            descendants(&table)
                .into_iter()
                .filter_map(|widget| widget.downcast::<gtk::Label>().ok())
                .any(|label| label
                    .text()
                    .contains("Unstable sectors pending reassessment"))
        );
        ui.window.close();
    }
}
