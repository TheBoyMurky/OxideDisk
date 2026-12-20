use super::{Reply, Ui, body, card, glib, label, page};
use disk_benchmark::{Options, Workload};
use disk_core::Error;
use gtk::prelude::*;
use serde_json::Value;
use std::rc::Rc;

fn history() -> Result<Vec<Value>, disk_storage::Error> {
    let path = disk_storage::default_path()?;
    if !path.exists() {
        return Ok(vec![]);
    }
    disk_storage::Store::read_only(&path)?.benchmarks(None, 30)
}

pub fn build(ui: &Rc<Ui>) -> gtk::Box {
    let language = ui.language;
    let content = page();
    let panel = card();
    panel.append(&label(language.text("File benchmark"), "panel-title"));
    panel.append(&body(language.text("Choose a writable folder. Every workload uses a temporary file; read tests initialize that file first.")));

    let patterns = [
        Workload::Read,
        Workload::Write,
        Workload::RandRead,
        Workload::RandWrite,
    ];
    let names = [
        "Sequential read",
        "Sequential write",
        "Random read",
        "Random write",
    ]
    .map(|name| language.text(name));
    let picker = gtk::DropDown::from_strings(&names);
    picker.update_property(&[gtk::accessible::Property::Label(language.text("Workload"))]);
    panel.append(&picker);

    let fields = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let size = spin(16.0, 4096.0, 128.0);
    let block = spin(1.0, 1024.0, 4.0);
    let depth = spin(1.0, 64.0, 4.0);
    let seconds = spin(1.0, 60.0, 10.0);
    for (title, picker) in [
        ("File size (MiB)", &size),
        ("Block size (KiB)", &block),
        ("Queue depth", &depth),
        ("Duration (seconds)", &seconds),
    ] {
        let field = gtk::Box::new(gtk::Orientation::Vertical, 5);
        field.append(&label(language.text(title), "muted"));
        picker.update_property(&[gtk::accessible::Property::Label(language.text(title))]);
        field.append(picker);
        fields.append(&field);
    }
    panel.append(&fields);
    let actions = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let run = gtk::Button::with_label(language.text("Choose folder and run"));
    run.add_css_class("suggested-action");
    let load = gtk::Button::with_label(language.text("Load benchmark history"));
    actions.append(&run);
    actions.append(&load);
    panel.append(&actions);
    content.append(&panel);

    let weak = Rc::downgrade(ui);
    load.connect_clicked(move |_| {
        if let Some(ui) = weak.upgrade() {
            ui.run_job("Loading benchmark history…", false, |_, _| {
                history()
                    .map(Reply::BenchHistory)
                    .map_err(|error| Error::Process(error.to_string()))
            });
        }
    });
    let weak = Rc::downgrade(ui);
    run.connect_clicked(move |_| {
        let Some(ui) = weak.upgrade() else {
            return;
        };
        let workload = patterns
            .get(picker.selected() as usize)
            .copied()
            .unwrap_or(Workload::Read);
        let options = Options {
            workload,
            bytes: size.value_as_int() as u64 * 1024 * 1024,
            block_size: block.value_as_int() as u32 * 1024,
            queue_depth: depth.value_as_int() as u32,
            duration_seconds: seconds.value_as_int() as u32,
        };
        let dialog = gtk::FileChooserNative::builder()
            .title(language.text("Choose a benchmark folder"))
            .action(gtk::FileChooserAction::SelectFolder)
            .transient_for(&ui.window)
            .modal(true)
            .build();
        let weak = Rc::downgrade(&ui);
        glib::spawn_future_local(async move {
            if dialog.run_future().await != gtk::ResponseType::Accept {
                return;
            }
            let Some(ui) = weak.upgrade() else {
                return;
            };
            let Some(path) = dialog.file().and_then(|file| file.path()) else {
                ui.set_status(language.text("Choose a local folder"));
                return;
            };
            ui.run_job("Running benchmark…", false, move |_, _| {
                let result = disk_benchmark::run(&path, options)?;
                let recorded = disk_storage::default_path()
                    .and_then(|path| disk_benchmark::record(&path, &result));
                let (records, error) = match recorded.and_then(|()| history()) {
                    Ok(rows) => (rows, None),
                    Err(error) => (vec![], Some(error.to_string())),
                };
                Ok(Reply::BenchResult(Box::new(result), records, error))
            });
        });
    });

    if let Some(result) = ui.bench_result.borrow().as_ref() {
        let latest = card();
        latest.append(&label(language.text("Latest result"), "panel-title"));
        latest.append(&label(
            &format!(
                "{:.2} MB/s    ·    {:.0} IOPS",
                result.throughput_mb_s, result.iops
            ),
            "stat-value",
        ));
        let p95 = result
            .p95_latency_ns
            .map(|latency| format!("{:.2} ms", latency as f64 / 1e6))
            .unwrap_or_else(|| "—".into());
        latest.append(&body(&format!(
            "{} {:.2} ms   ·   P95 {p95}   ·   {:.2} s",
            language.text("Mean latency"),
            result.mean_latency_ns / 1e6,
            result.benchmark_ms as f64 / 1000.0
        )));
        latest.append(&body(&format!(
            "{} {} → {}",
            language.text("Temperature"),
            temp(result.temperature_before_celsius),
            temp(result.temperature_after_celsius)
        )));
        content.append(&latest);
    }
    if let Some(error) = ui.bench_error.borrow().as_ref() {
        content.append(&body(&format!(
            "{} {error}",
            language.text("Unable to save or load benchmark history.")
        )));
    }
    let rows = ui.bench_history.borrow();
    if !rows.is_empty() {
        let history = card();
        history.append(&label(language.text("Benchmark history"), "panel-title"));
        for row in rows.iter() {
            let id = row["device_id"]
                .as_str()
                .unwrap_or_else(|| language.text("Unknown"));
            let pattern = row["workload"].as_str().unwrap_or("—");
            let speed = row["report"]["throughput_mb_s"].as_f64().unwrap_or(0.0);
            let iops = row["report"]["iops"].as_f64().unwrap_or(0.0);
            let size = row["report"]["block_size"].as_u64().unwrap_or(0);
            let queue = row["report"]["queue_depth"].as_u64().unwrap_or(0);
            let time = row["time"]
                .as_i64()
                .and_then(|stamp| glib::DateTime::from_unix_local(stamp).ok())
                .and_then(|date| date.format("%Y-%m-%d %H:%M").ok());
            history.append(&body(&format!("{}   ·   {id}   ·   {pattern}   ·   {} B / Q{queue}   ·   {speed:.2} MB/s / {iops:.0} IOPS",
                time.as_deref().unwrap_or("—"),size)));
        }
        content.append(&history);
    }
    content
}

fn spin(minimum: f64, maximum: f64, default: f64) -> gtk::SpinButton {
    let widget = gtk::SpinButton::with_range(minimum, maximum, 1.0);
    widget.set_value(default);
    widget
}

fn temp(value: Option<i64>) -> String {
    value.map_or_else(|| "—".into(), |value| format!("{value} °C"))
}
