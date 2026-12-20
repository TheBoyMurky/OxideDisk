use disk_core::{Action, Collection, Confidence, Device, Health, Report, TestOutcome};
use disk_diagnostics::scan::{CellState, Report as SurfaceReport};
use disk_gui::{
    catalog::Catalog,
    model::{self, History, Metric},
};
use gtk::{Align, Box as Row, Label, Orientation, prelude::*};
use std::rc::Rc;

pub fn label(text: &str, class: &str) -> Label {
    let label = Label::new(Some(text));
    label.set_xalign(0.0);
    if !class.is_empty() {
        label.add_css_class(class);
    }
    label
}

pub fn body(text: &str) -> Label {
    let label = label(text, "");
    label.set_wrap(true);
    label.set_selectable(true);
    label.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    label
}

pub fn page() -> Row {
    let page = Row::new(Orientation::Vertical, 15);
    page.set_margin_top(22);
    page.set_margin_bottom(22);
    page.set_margin_start(24);
    page.set_margin_end(24);
    page
}

pub fn scroll(widget: &impl IsA<gtk::Widget>) -> gtk::ScrolledWindow {
    gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vexpand(true)
        .child(widget)
        .build()
}

pub fn card() -> Row {
    let panel = Row::new(Orientation::Vertical, 8);
    panel.add_css_class("card");
    panel
}

pub fn bytes(value: Option<u64>) -> String {
    let Some(value) = value else {
        return "—".into();
    };
    let mut size = value as f64;
    let mut unit = "B";
    for next in ["KiB", "MiB", "GiB", "TiB", "PiB"] {
        if size < 1024.0 {
            break;
        }
        size /= 1024.0;
        unit = next;
    }
    if unit == "B" {
        format!("{value} {unit}")
    } else {
        format!("{size:.1} {unit}")
    }
}

pub fn optional(value: Option<impl std::fmt::Display>) -> String {
    value.map_or_else(|| "—".into(), |value| value.to_string())
}

pub fn health_name(value: Health) -> &'static str {
    match value {
        Health::Healthy => "Healthy",
        Health::Warning => "Warning",
        Health::Degraded => "Degraded",
        Health::Critical => "Critical",
        Health::Failed => "Failed",
        Health::Unknown => "Unknown",
        Health::Unsupported => "Unsupported",
    }
}

pub fn health_class(value: Health) -> &'static str {
    match value {
        Health::Healthy => "health-good",
        Health::Warning | Health::Degraded => "health-warn",
        Health::Critical | Health::Failed => "health-bad",
        _ => "muted",
    }
}

fn collection_name(value: Collection) -> &'static str {
    match value {
        Collection::Complete => "Complete",
        Collection::Partial => "Partial",
        Collection::Unavailable => "Unavailable",
        Collection::Unsupported => "Unsupported",
    }
}

fn action_name(action: Action) -> &'static str {
    match action {
        Action::Backup => "Back up important data",
        Action::Replace => "Replace the drive",
        Action::InspectCable => "Inspect the cable and connections",
        Action::Monitor => "Continue monitoring",
        Action::InspectCooling => "Inspect cooling",
        Action::AdditionalDiagnostics => "Run additional diagnostics",
        Action::ProfessionalRecovery => "Consider professional data recovery",
    }
}

fn section(parent: &Row, title: &str) -> Row {
    let panel = card();
    panel.append(&label(title, "panel-title"));
    parent.append(&panel);
    panel
}

fn field(panel: &Row, title: &str, text: &str) {
    let line = Row::new(Orientation::Horizontal, 14);
    let key = label(title, "muted");
    key.set_width_chars(17);
    let value = body(text);
    value.set_hexpand(true);
    line.append(&key);
    line.append(&value);
    panel.append(&line);
}

pub fn dashboard(
    language: Catalog,
    device: Option<&Device>,
    report: Option<&Report>,
    related: &[Device],
) -> Row {
    let content = page();
    let Some(device) = device else {
        content.append(&label(
            language.text("Select a device"),
            "inspector-heading",
        ));
        content.append(&body(
            language.text("Select a disk to view its inventory and inspect its health."),
        ));
        return content;
    };
    let top = Row::new(Orientation::Horizontal, 14);
    let description = Row::new(Orientation::Vertical, 5);
    description.set_hexpand(true);
    let title = label(
        device
            .model
            .as_deref()
            .unwrap_or(device.kernel_name.as_str()),
        "inspector-heading",
    );
    title.set_wrap(true);
    description.append(&title);
    description.append(&label(
        &format!(
            "{}  ·  {}",
            device.path.display(),
            device
                .transport
                .as_deref()
                .unwrap_or("—")
                .to_ascii_uppercase()
        ),
        "mono",
    ));
    top.append(&description);
    content.append(&top);

    let hero = Row::new(Orientation::Vertical, 6);
    hero.add_css_class("hero");
    hero.append(&label(language.text("Health"), "muted"));
    let health = report.map_or(Health::Unknown, |report| report.assessment.health);
    let value = label(language.text(health_name(health)), "health-value");
    value.add_css_class(health_class(health));
    hero.append(&value);
    if let Some(report) = report {
        let confidence = match report.assessment.confidence {
            Confidence::High => "High",
            Confidence::Medium => "Medium",
            Confidence::Low => "Low",
        };
        hero.append(&body(&format!(
            "{} · {}    |    {} · {}",
            language.text("Confidence"),
            language.text(confidence),
            language.text("Collection"),
            language.text(collection_name(report.diagnostics.collection))
        )));
    } else {
        hero.append(&body(language.text("Inspect to collect SMART data.")));
    }
    content.append(&hero);

    let stats = Row::new(Orientation::Horizontal, 10);
    stats.set_homogeneous(true);
    let temperature = report
        .and_then(|report| report.diagnostics.temperature_celsius)
        .map(|value| format!("{value} °C"));
    let usage = device.filesystem_used_bytes.or_else(|| {
        // A single directly attached mounted filesystem gives an unambiguous usage figure.
        let mut measured = related
            .iter()
            .filter_map(|child| child.filesystem_used_bytes);
        measured.next().filter(|_| measured.next().is_none())
    });
    for (caption, number) in [
        ("Temperature", optional(temperature)),
        ("Capacity", bytes(device.capacity_bytes)),
        ("Used space", bytes(usage)),
    ] {
        let cell = card();
        cell.append(&label(language.text(caption), "stat-label"));
        cell.append(&label(&number, "stat-value"));
        stats.append(&cell);
    }
    content.append(&stats);
    if let Some(report) = report {
        content.append(&findings(language, report));
        if !report.assessment.recommendations.is_empty() {
            let panel = section(&content, language.text("Recommendations"));
            for action in &report.assessment.recommendations {
                panel.append(&body(language.text(action_name(*action))));
            }
        }
    }
    content
}

pub fn findings(language: Catalog, report: &Report) -> Row {
    let panel = card();
    panel.append(&label(
        language.text("Current device findings"),
        "panel-title",
    ));
    if report.assessment.findings.is_empty() {
        panel.append(&body(language.text("No findings in this inspection")));
    }
    for finding in &report.assessment.findings {
        let line = Row::new(Orientation::Horizontal, 10);
        let tone = label(
            language.text(health_name(finding.severity)),
            health_class(finding.severity),
        );
        tone.set_width_chars(9);
        let evidence = finding.value.map_or_else(
            || finding.description.to_owned(),
            |value| format!("{} ({value})", finding.description),
        );
        line.append(&tone);
        line.append(&body(&evidence));
        panel.append(&line);
    }
    if !report.diagnostics.messages.is_empty() {
        panel.append(&label(language.text("Diagnostic messages"), "panel-title"));
        for message in &report.diagnostics.messages {
            panel.append(&body(message));
        }
    }
    panel
}

pub fn information(
    language: Catalog,
    device: &Device,
    report: Option<&Report>,
    related: &[Device],
) -> Row {
    let content = page();
    let panel = section(&content, language.text("Identity"));
    let summary = [
        ("Device path", device.path.display().to_string()),
        ("Identifier", device.id.clone()),
        ("Manufacturer", optional(device.manufacturer.as_deref())),
        ("Model", optional(device.model.as_deref())),
        ("Serial number", optional(device.serial.as_deref())),
        ("WWN", optional(device.wwn.as_deref())),
        ("Firmware", optional(device.firmware.as_deref())),
        ("Transport", optional(device.transport.as_deref())),
        (
            "Logical sector",
            bytes(device.logical_sector_bytes.map(u64::from)),
        ),
        (
            "Physical sector",
            bytes(device.physical_sector_bytes.map(u64::from)),
        ),
        (
            "Partition table",
            optional(device.partition_table.as_deref()),
        ),
        (
            "Access",
            device
                .read_only
                .map_or("—", |read_only| {
                    language.text(if read_only {
                        "Read only"
                    } else {
                        "Read and write"
                    })
                })
                .into(),
        ),
        (
            "Mount points",
            if device.mount_points.is_empty() {
                "—".into()
            } else {
                device.mount_points.join(", ")
            },
        ),
    ];
    for (title, value) in summary {
        field(&panel, language.text(title), &value);
    }
    if let Some(report) = report {
        if let Some(rpm) = report.diagnostics.rotation_rpm {
            field(
                &panel,
                language.text("Rotation speed"),
                &format!("{rpm} RPM"),
            );
        }
        if let Some(rate) = report.diagnostics.negotiated_speed_bits_per_second {
            field(
                &panel,
                language.text("Negotiated speed"),
                &format!("{:.2} Gb/s", rate as f64 / 1e9),
            );
        }
    }
    for child in related {
        let panel = section(&content, &child.path.display().to_string());
        field(
            &panel,
            language.text("Mount points"),
            &child.mount_points.join(", "),
        );
        field(
            &panel,
            language.text("Capacity"),
            &bytes(child.filesystem_size_bytes.or(child.capacity_bytes)),
        );
        field(
            &panel,
            language.text("Used space"),
            &bytes(child.filesystem_used_bytes),
        );
    }
    content
}

pub fn attributes(language: Catalog, report: Rc<Report>, history: &History) -> Row {
    let content = page();
    if report.diagnostics.attributes.is_empty() {
        content.append(&body(language.text("No attribute data is available.")));
        return content;
    }
    let toolbar = Row::new(Orientation::Horizontal, 8);
    let search = gtk::SearchEntry::builder()
        .placeholder_text(language.text("Search name or attribute ID"))
        .hexpand(true)
        .build();
    search.update_property(&[gtk::accessible::Property::Label(
        language.text("Search name or attribute ID"),
    )]);
    let sort = gtk::DropDown::from_strings(&[
        "ID",
        language.text("Name"),
        language.text("Raw"),
        language.text("Severity"),
    ]);
    sort.update_property(&[gtk::accessible::Property::Label(
        language.text("Sort attributes"),
    )]);
    let filter = gtk::DropDown::from_strings(&[
        language.text("All severities"),
        language.text("Critical"),
        language.text("Degraded"),
        language.text("Warning"),
        language.text("No finding"),
    ]);
    filter.update_property(&[gtk::accessible::Property::Label(language.text("Severity"))]);
    toolbar.append(&search);
    toolbar.append(&filter);
    toolbar.append(&sort);
    content.append(&toolbar);

    let titles = [
        "ID",
        "Name",
        "Raw",
        "Normalized",
        "Worst",
        "Threshold",
        "Previous",
        "Trend",
    ];
    content.append(&attribute_line(
        titles.map(|title| language.text(title).into()),
        true,
    ));
    let rows = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::Single)
        .css_classes(["attribute-table"])
        .build();
    let table_scroll = scroll(&rows);
    table_scroll.set_min_content_height(225);
    content.append(&table_scroll);
    let detail = section(&content, language.text("Attribute details"));
    let explanation = body(language.text("Select an attribute to see its interpretation."));
    detail.append(&explanation);
    let prior = history.previous_attributes(&report);
    let render = {
        let rows = rows.clone();
        let report = report.clone();
        Rc::new(move |query: &str, filter: u32, sort: u32| {
            while let Some(child) = rows.first_child() {
                rows.remove(&child);
            }
            let query = query.to_lowercase();
            let mut attributes: Vec<_> = report
                .diagnostics
                .attributes
                .iter()
                .filter(|attribute| {
                    let severity = model::severity(&report, attribute.id);
                    model::matches_attribute(attribute, &query)
                        && match filter {
                            1 => matches!(severity, Some(Health::Critical | Health::Failed)),
                            2 => severity == Some(Health::Degraded),
                            3 => severity == Some(Health::Warning),
                            4 => severity.is_none(),
                            _ => true,
                        }
                })
                .collect();
            match sort {
                1 => attributes.sort_by(|left, right| left.name.cmp(&right.name)),
                2 => attributes.sort_by_key(|row| std::cmp::Reverse(row.raw_value)),
                3 => attributes.sort_by_key(|row| match model::severity(&report, row.id) {
                    Some(Health::Critical | Health::Failed) => 0,
                    Some(Health::Degraded) => 1,
                    Some(Health::Warning) => 2,
                    _ => 3,
                }),
                _ => attributes.sort_by_key(|row| row.id),
            }
            for attribute in attributes.into_iter().take(256) {
                let previous = prior.get(&attribute.id).copied();
                let trend = match attribute.raw_value.zip(previous) {
                    Some((new, old)) if new > old => language.text("Increased"),
                    Some((new, old)) if new < old => language.text("Decreased"),
                    Some(_) => language.text("Unchanged"),
                    None => "—",
                };
                let values = [
                    attribute.id.to_string(),
                    attribute.name.clone(),
                    attribute
                        .raw_display
                        .clone()
                        .unwrap_or_else(|| optional(attribute.raw_value)),
                    optional(attribute.normalized),
                    optional(attribute.worst),
                    optional(attribute.threshold),
                    optional(previous),
                    trend.into(),
                ];
                let row = gtk::ListBoxRow::new();
                row.set_widget_name(&attribute.id.to_string());
                if let Some(severity) = model::severity(&report, attribute.id) {
                    row.set_tooltip_text(Some(language.text(health_name(severity))));
                    row.add_css_class(health_class(severity));
                }
                row.set_child(Some(&attribute_line(values, false)));
                rows.append(&row);
            }
        })
    };
    let update = {
        let search = search.downgrade();
        let filter = filter.downgrade();
        let sort = sort.downgrade();
        move || {
            if let (Some(search), Some(filter), Some(sort)) =
                (search.upgrade(), filter.upgrade(), sort.upgrade())
            {
                render(search.text().as_str(), filter.selected(), sort.selected());
            }
        }
    };
    update();
    let callback = update.clone();
    search.connect_search_changed(move |_| callback());
    let callback = update.clone();
    filter.connect_selected_notify(move |_| callback());
    sort.connect_selected_notify(move |_| update());
    rows.connect_row_selected(move |_, row| {
        let attr = row
            .and_then(|row| row.widget_name().parse::<u8>().ok())
            .and_then(|id| {
                report
                    .diagnostics
                    .attributes
                    .iter()
                    .find(|entry| entry.id == id)
            });
        if let Some(attr) = attr {
            explanation.set_text(&format!(
                "{} · {}\n{}",
                attr.id,
                attr.name,
                language.text(
                    attr.interpretation
                        .unwrap_or("Vendor-specific interpretation is unavailable.")
                )
            ));
        } else {
            explanation.set_text(language.text("Select an attribute to see its interpretation."));
        }
    });
    content
}

fn attribute_line(values: [String; 8], header: bool) -> Row {
    let line = Row::new(Orientation::Horizontal, 5);
    for (index, text) in values.into_iter().enumerate() {
        let entry = label(&text, if header { "muted" } else { "" });
        entry.set_width_chars([4, 22, 10, 10, 5, 9, 8, 9][index]);
        entry.set_max_width_chars([4, 23, 15, 10, 5, 9, 11, 10][index]);
        entry.set_ellipsize(gtk::pango::EllipsizeMode::End);
        entry.set_hexpand(index == 1);
        entry.set_tooltip_text(Some(&text));
        line.append(&entry);
    }
    line
}

pub fn errors(language: Catalog, report: &Report) -> Row {
    let content = page();
    let logs = &report.diagnostics.logs;
    let parts = [
        logs.ata_summary.as_ref(),
        logs.ata_extended.as_ref(),
        logs.scsi_counters.as_ref(),
        logs.nvme_error_log.as_ref(),
    ];
    if parts.iter().all(|part| part.is_none()) {
        content.append(&body(language.text("No error log was collected.")));
    }
    for (title, part) in ["ATA", "ATA extended", "SCSI", "NVMe"]
        .into_iter()
        .zip(parts)
    {
        if let Some(part) = part {
            let panel = section(
                &content,
                &format!("{} · {title}", language.text("Device error log")),
            );
            let buffer = gtk::TextBuffer::new(None);
            buffer.set_text(&serde_json::to_string_pretty(part).unwrap_or_default());
            let code = gtk::TextView::builder()
                .buffer(&buffer)
                .editable(false)
                .monospace(true)
                .wrap_mode(gtk::WrapMode::WordChar)
                .build();
            panel.append(&code);
        }
    }
    content
}

pub fn test_history(language: Catalog, content: &Row, report: &Report) {
    let panel = section(content, language.text("Firmware test history"));
    if report.diagnostics.self_tests.is_empty() {
        panel.append(&body(
            language.text("No firmware test history was collected."),
        ));
    }
    for test in &report.diagnostics.self_tests {
        let outcome = match test.outcome {
            TestOutcome::Passed => "Passed",
            TestOutcome::ReadFailure => "Read failure",
            TestOutcome::ElectricalFailure => "Electrical failure",
            TestOutcome::MechanicalFailure => "Mechanical failure",
            TestOutcome::OtherFailure => "Other failure",
            TestOutcome::Aborted => "Aborted",
            TestOutcome::Interrupted => "Interrupted",
            TestOutcome::InProgress => "In progress",
            TestOutcome::Unknown => "Unknown",
        };
        panel.append(&body(&format!(
            "{}   ·   {} {}   ·   {} {}",
            language.text(outcome),
            language.text("Power-on hours"),
            optional(test.power_on_hours),
            language.text("First error LBA"),
            optional(test.first_error_lba)
        )));
    }
}

pub(crate) fn history(
    language: Catalog,
    report: &Report,
    history: &History,
    recorded: &crate::StoredHistory,
) -> Row {
    let content = page();
    let title = if recorded.samples.is_empty() {
        "History from this session"
    } else {
        "Monitoring and session history"
    };
    content.append(&label(language.text(title), "panel-title"));
    if let Some(error) = &recorded.error {
        content.append(&body(&format!(
            "{} {error}",
            language.text("Unable to read monitoring history.")
        )));
    }
    if history.samples(report).count() + recorded.samples.len() < 2 {
        content.append(&body(
            language.text("Collect multiple inspections to plot a trend."),
        ));
    }
    for metric in Metric::ALL {
        let mut points: Vec<_> = recorded
            .samples
            .iter()
            .map(|(time, values)| (*time, metric.recorded(values)))
            .chain(
                history
                    .samples(report)
                    .map(|sample| (sample.unix_seconds, sample.value(metric))),
            )
            .collect();
        points.sort_by_key(|point| point.0);
        points.dedup();
        let values: Vec<_> = points.iter().filter_map(|(_, value)| *value).collect();
        let panel = section(&content, language.text(metric.label()));
        let current = values.last().map(|value| format!("{value:.0}"));
        panel.append(&label(&optional(current), "stat-value"));
        if points.len() >= 2 && values.len() >= 2 {
            let min = values.iter().copied().fold(f64::INFINITY, f64::min);
            let max = values.iter().copied().fold(f64::NEG_INFINITY, f64::max);
            let accessible = format!("{} · {:.0}–{:.0}", language.text(metric.label()), min, max);
            let plot = gtk::DrawingArea::builder()
                .height_request(76)
                .hexpand(true)
                .build();
            plot.update_property(&[gtk::accessible::Property::Label(&accessible)]);
            plot.set_draw_func(move |_, cr, width, height| {
                let (w, h) = (f64::from(width) - 12.0, f64::from(height) - 16.0);
                let first_time = points[0].0;
                let span = points[points.len() - 1].0.saturating_sub(first_time);
                cr.set_line_width(2.0);
                cr.set_source_rgb(0.18, 0.53, 0.73);
                let mut previous = false;
                for (index, (time, value)) in points.iter().enumerate() {
                    let Some(value) = value else {
                        previous = false;
                        continue;
                    };
                    let x = 6.0
                        + w * if span > 0 {
                            time.saturating_sub(first_time) as f64 / span as f64
                        } else {
                            index as f64 / (points.len() - 1) as f64
                        };
                    let y = 8.0
                        + h * if max > min {
                            (max - value) / (max - min)
                        } else {
                            0.5
                        };
                    if previous {
                        cr.line_to(x, y);
                    } else {
                        cr.move_to(x, y);
                    }
                    previous = true;
                }
                let _ = cr.stroke();
            });
            panel.append(&plot);
            panel.append(&label(&accessible, "muted"));
        }
    }
    content
}

pub fn surface_map(language: Catalog, report: &SurfaceReport) -> Row {
    let panel = card();
    panel.append(&body(&format!(
        "{:?}  ·  {} / {} LBA  ·  {} {}",
        report.stop,
        report.attempted_sectors,
        report.requested_sectors,
        report.failed_reads,
        language.text("Read failure")
    )));
    let legend = format!(
        "{}  ·  {}  ·  {}  ·  {}  ·  {}",
        language.text("Read"),
        language.text("Slow"),
        language.text("Delayed"),
        language.text("Read failure"),
        language.text("Untested")
    );
    let states: Vec<_> = report.map.iter().map(|cell| cell.state).collect();
    let total_rows = states.len().div_ceil(48).max(1);
    let map = gtk::DrawingArea::builder()
        .height_request((total_rows * 12) as i32)
        .hexpand(true)
        .halign(Align::Fill)
        .build();
    map.update_property(&[gtk::accessible::Property::Label(&legend)]);
    map.set_draw_func(move |_, cr, width, _| {
        let size = f64::from(width) / 48.0;
        for (index, state) in states.iter().enumerate() {
            let color = match state {
                CellState::Read => (0.25, 0.63, 0.43),
                CellState::Slow => (0.78, 0.63, 0.18),
                CellState::Delayed => (0.83, 0.40, 0.13),
                CellState::Failure => (0.82, 0.24, 0.28),
                CellState::Untested => (0.49, 0.52, 0.55),
            };
            cr.set_source_rgb(color.0, color.1, color.2);
            cr.rectangle(
                (index % 48) as f64 * size,
                (index / 48) as f64 * 12.0,
                (size - 2.0).max(1.0),
                9.0,
            );
            let _ = cr.fill();
        }
    });
    panel.append(&map);
    panel.append(&body(&legend));
    panel
}
