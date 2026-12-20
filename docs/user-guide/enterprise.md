# Metrics, benchmarks, and authorized diagnostics

## Prometheus and Grafana

Collection stays local. The metrics listener is disabled by default. Enable it on the collector's host with:

```bash
oxidedisk monitor --metrics-port 9149
curl http://127.0.0.1:9149/metrics
```

The listener binds IPv4 loopback. It serves committed monitoring observations and performs no diagnostic probes during a scrape. Disk labels are numeric IDs allocated once within the collector database. Keep the database across restarts for stable labels. Use `oxidedisk database inventory` to map them to device identities and paths from a trusted local session. Labels contain no device paths, serial numbers, model names, or WWNs.

Health uses a one-hot `state` label. Temperature, sector counts, power-on time, wear, media errors, and the last test outcome are gauges. A skipped or unsupported probe has no collection-success sample. Unknown device measurements are omitted. Pair health alerts with an exporter availability and last-poll check.

Copy the jobs you need from [Prometheus scrape configuration](../../config/prometheus/oxidedisk-scrape.example.yml) and [alert rules](../../config/prometheus/oxidedisk-rules.yml). Tune freshness for your configured polling interval. Import the [Grafana dashboard](../../config/grafana/oxidedisk-dashboard.json) and select your Prometheus data source. Forward Prometheus alerts to your Alertmanager by configuring its `alerting.alertmanagers` section. Adapt the [receiver example](../../config/prometheus/alertmanager.example.yml) for an approved webhook endpoint. Alertmanager owns webhook delivery and recovery routing. [Prometheus text exposition](https://prometheus.io/docs/instrumenting/exposition_formats/)

For a Node Exporter deployment, have the database-owning account run `oxidedisk metrics` from a scheduled systemd timer or cron job. Write to a temporary file in the textfile collector directory, then rename it to `oxidedisk.prom` in the same directory. The directory needs write access for the collector account and read access for Node Exporter. The export emits no explicit Prometheus sample timestamps. [Node Exporter textfile collector](https://github.com/prometheus/node_exporter#textfile-collector)

## File benchmarks

Install the distribution's `fio` package. Select a writable absolute filesystem directory. Benchmarks use an anonymous temporary regular file. A read workload initializes that file before timing reads. This preparation consumes writes and can take longer than the measured run. The measured workload uses direct I/O and reports decimal MB/s, IOPS, total latency, and percentile latencies. Kernel and filesystem direct-I/O support is required.

```bash
oxidedisk benchmark run /mnt/test-filesystem --workload read --size-mib 128 --seconds 10 --format json
oxidedisk benchmark run /mnt/test-filesystem --workload randwrite --block-size 4096 --queue-depth 16
oxidedisk benchmark history --format csv
```

On the GTK desktop, open **Benchmark**, select the workload and parameters, and choose a local folder. Keep I/O size, region size, duration, queue depth, and workload fixed when comparing devices. Available-space checks include headroom. Other processes can consume space during a run. Initializing the temporary file and writing benchmarks adds normal filesystem load. Benchmarks can run without SMART access. The report includes temperatures and a disk identity only when the filesystem maps unambiguously to a supported whole disk or direct partition. [fio documentation](https://fio.readthedocs.io/en/latest/fio_doc.html)

OxideDisk stores results in the local database by default. Use `--no-record` to skip history. A storage error leaves the measurement in stdout and returns exit code 3. An existing Phase 4 database needs the Phase 5 migration before recording or reporting. Open it with the new monitoring collector.

## Authorized system diagnostics

The optional system-bus service ships with a D-Bus policy, Polkit actions, and its own systemd unit. An administrator can install `oxidedisk-ipc` to `/usr/bin`, its service unit to the systemd unit directory, [the D-Bus policy](../../packaging/dbus/io.github.theboymurky.OxideDisk1.conf) to `/etc/dbus-1/system.d`, and [the Polkit action file](../../packaging/polkit/io.github.theboymurky.oxidedisk.policy) to `/usr/share/polkit-1/actions`. Reload the system manager and explicitly start `oxidedisk-ipc.service`. The service is independent of scheduled monitoring.

```bash
oxidedisk inspect /dev/sdb --via-system-service --authorize
sudo oxidedisk database audit --database /var/lib/oxidedisk-ipc/audit.sqlite3 --format json
```

The desktop **Use authorized system diagnostics** setting uses the same service. Explicit inspection and supported self-test actions may ask Polkit to authenticate an administrator. Refresh manually to check a privileged self-test. Native local inspection remains available and accepts the invoking user's permissions.

Separate Polkit actions protect inspection and changes to self-test state. Polkit identifies the client by the unique name supplied by the bus. Clients supply an inventory ID and a disk sequence number. The service revalidates both against fresh discovery and accepts only inspection, short or extended self-tests, and self-test abort. It admits one operation at a time. The audit history records the client UID and operation, linking admission and result with an operation ID. No file export, surface scan, benchmark, or arbitrary subprocess runs through this service. [Polkit authority interface](https://polkit.pages.freedesktop.org/polkit/eggdbus-interface-org.freedesktop.PolicyKit1.Authority.html)
