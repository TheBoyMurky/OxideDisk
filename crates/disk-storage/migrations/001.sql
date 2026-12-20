CREATE TABLE device (
    row_id INTEGER PRIMARY KEY,
    identity TEXT NOT NULL UNIQUE,
    path TEXT NOT NULL,
    inventory_json TEXT NOT NULL,
    present INTEGER NOT NULL CHECK (present IN (0, 1)),
    seen INTEGER NOT NULL
) STRICT;
CREATE INDEX device_path ON device(path, present);

CREATE TABLE sample (
    row_id INTEGER PRIMARY KEY,
    device INTEGER NOT NULL REFERENCES device(row_id) ON DELETE CASCADE,
    time INTEGER NOT NULL,
    collection TEXT NOT NULL,
    health TEXT NOT NULL,
    metrics_json TEXT,
    report_json TEXT
) STRICT;
CREATE INDEX sample_device_time ON sample(device, time DESC, row_id DESC);
CREATE INDEX sample_time ON sample(time);

CREATE TABLE alert (
    device INTEGER NOT NULL REFERENCES device(row_id) ON DELETE CASCADE,
    rule TEXT NOT NULL,
    severity TEXT NOT NULL,
    active INTEGER NOT NULL CHECK (active IN (0, 1)),
    notified INTEGER NOT NULL CHECK (notified IN (0, 1)),
    last_raised INTEGER,
    PRIMARY KEY(device, rule)
) STRICT;

CREATE TABLE alert_event (
    row_id INTEGER PRIMARY KEY,
    device INTEGER NOT NULL REFERENCES device(row_id) ON DELETE CASCADE,
    time INTEGER NOT NULL,
    rule TEXT NOT NULL,
    severity TEXT NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('raised', 'recovered'))
) STRICT;
CREATE INDEX alert_event_time ON alert_event(time, row_id);

CREATE TABLE scheduled_test (
    row_id INTEGER PRIMARY KEY,
    device INTEGER NOT NULL REFERENCES device(row_id) ON DELETE CASCADE,
    due INTEGER NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('short', 'extended')),
    identity_json TEXT NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('queued','dispatching','running','complete','cancelled','rejected','uncertain')),
    updated INTEGER NOT NULL,
    baseline_json TEXT,
    outcome TEXT
) STRICT;
CREATE INDEX schedule_state_due ON scheduled_test(state, due);
CREATE UNIQUE INDEX one_active_schedule ON scheduled_test(device) WHERE state IN ('queued','dispatching','running');

CREATE TABLE config_change (
    row_id INTEGER PRIMARY KEY,
    time INTEGER NOT NULL,
    config_json TEXT NOT NULL
) STRICT;
CREATE INDEX config_change_time ON config_change(time);

CREATE TABLE cycle_state (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    time INTEGER NOT NULL,
    devices INTEGER NOT NULL,
    failures INTEGER NOT NULL,
    skipped INTEGER NOT NULL
) STRICT;
