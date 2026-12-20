CREATE TABLE benchmark (
    row_id INTEGER PRIMARY KEY,
    time INTEGER NOT NULL,
    identity TEXT,
    workload TEXT NOT NULL CHECK (workload IN ('read', 'write', 'randread', 'randwrite')),
    report_json TEXT NOT NULL
) STRICT;
CREATE INDEX benchmark_identity_time ON benchmark(identity, time DESC, row_id DESC);
CREATE INDEX benchmark_time ON benchmark(time);

CREATE TABLE operation_audit (
    row_id INTEGER PRIMARY KEY,
    time INTEGER NOT NULL,
    actor_uid INTEGER NOT NULL,
    operation_id INTEGER,
    operation TEXT NOT NULL,
    phase TEXT NOT NULL CHECK (phase IN ('admitted','completed','failed'))
) STRICT;
CREATE INDEX operation_audit_time ON operation_audit(time, row_id);

CREATE TABLE metric_device (
    export_id INTEGER PRIMARY KEY AUTOINCREMENT,
    device INTEGER NOT NULL UNIQUE REFERENCES device(row_id) ON DELETE CASCADE
) STRICT;
INSERT INTO metric_device(device) SELECT row_id FROM device ORDER BY row_id;
CREATE TRIGGER allocate_metric_device AFTER INSERT ON device BEGIN
    INSERT INTO metric_device(device) VALUES (new.row_id);
END;
