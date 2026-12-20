//! Sequential read verification using a bounded logical-address map.
use disk_core::{Device, Error};
use disk_security::block::ReadOnlyBlock;
use serde::Serialize;
use std::{
    io,
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

const MAX_READ_BYTES: usize = 8 * 1024 * 1024;
const MAX_MAP_CELLS: u64 = 1024;

pub struct Options {
    pub start_lba: u64,
    pub sector_count: Option<u64>,
    pub block_size: usize,
    pub slow: Duration,
    pub severe: Duration,
    pub read_timeout: Duration,
    pub total_timeout: Duration,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CellState {
    Untested,
    Read,
    Slow,
    Delayed,
    Failure,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Stop {
    Complete,
    Cancelled,
    Timeout,
    Disconnected,
    IoError,
}

#[derive(Debug, Serialize)]
pub struct Cell {
    pub start_lba: u64,
    pub sector_count: u64,
    pub attempted_sectors: u64,
    pub readable_sectors: u64,
    pub worst_latency_micros: u64,
    pub state: CellState,
}

#[derive(Debug, Serialize)]
pub struct Report {
    pub schema_version: u8,
    pub device_id: String,
    pub logical_sector_bytes: u32,
    pub start_lba: u64,
    pub requested_sectors: u64,
    pub attempted_sectors: u64,
    pub readable_sectors: u64,
    pub failed_reads: u64,
    pub first_failed_range_lba: Option<u64>,
    pub last_failed_range_lba: Option<u64>,
    pub elapsed_millis: u64,
    pub stop: Stop,
    pub error: Option<String>,
    pub map: Vec<Cell>,
}

pub struct Progress {
    pub attempted: u64,
    pub total: u64,
    pub elapsed: Duration,
}

pub enum ReadResult {
    Complete(Duration),
    Failed(Duration),
    Stop(Stop, Option<String>),
}

pub trait ReadBackend {
    fn geometry(&self) -> (u32, u64);
    fn read(
        &mut self,
        offset: u64,
        bytes: usize,
        deadline: Instant,
        cancelled: &dyn Fn() -> bool,
    ) -> ReadResult;
}

pub struct LinuxReader {
    sector_size: u32,
    capacity: u64,
    block_size: usize,
    requests: mpsc::SyncSender<(u64, usize)>,
    responses: mpsc::Receiver<ReadResult>,
}

impl LinuxReader {
    pub fn open(device: &Device, block_size: usize) -> Result<Self, Error> {
        if !(1..=MAX_READ_BYTES).contains(&block_size) {
            return Err(Error::InvalidData(
                "scan block size must be between 1 byte and 8 MiB".into(),
            ));
        }
        let disk = ReadOnlyBlock::open_direct(device)?;
        let sector_size = disk.logical_sector_bytes;
        let capacity = disk.capacity_bytes;
        // A larger alignment than the logical sector also meets the common page alignment requirements.
        let alignment = (sector_size as usize).max(64 * 1024);
        if alignment > MAX_READ_BYTES {
            return Err(Error::InvalidData(
                "unsupported direct I/O alignment".into(),
            ));
        }
        let (requests, incoming) = mpsc::sync_channel(1);
        let (outgoing, responses) = mpsc::sync_channel(1);
        let attachment = device.clone();
        thread::Builder::new()
            .name("surface-scan-io".into())
            .spawn(move || {
                let mut buffer = vec![0; block_size + alignment];
                let padding = buffer.as_ptr().align_offset(alignment);
                while let Ok((offset, bytes)) = incoming.recv() {
                    let start = Instant::now();
                    let read = loop {
                        match disk.read_at(&mut buffer[padding..padding + bytes], offset) {
                            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                            result => break result,
                        }
                    };
                    let elapsed = start.elapsed();
                    let result = match read {
                        Ok(count) if count == bytes => ReadResult::Complete(elapsed),
                        Ok(_) if !disk.attachment_available(&attachment) => {
                            ReadResult::Stop(Stop::Disconnected, None)
                        }
                        Ok(_) => ReadResult::Failed(elapsed),
                        Err(error) if !disk.attachment_available(&attachment) => {
                            ReadResult::Stop(Stop::Disconnected, Some(error.to_string()))
                        }
                        Err(error) => match error.raw_os_error() {
                            Some(libc::EIO) => ReadResult::Failed(elapsed),
                            Some(libc::ENODEV | libc::ENXIO) => {
                                ReadResult::Stop(Stop::Disconnected, Some(error.to_string()))
                            }
                            _ => ReadResult::Stop(Stop::IoError, Some(error.to_string())),
                        },
                    };
                    if outgoing.send(result).is_err() {
                        break;
                    }
                }
            })?;
        Ok(Self {
            sector_size,
            capacity,
            block_size,
            requests,
            responses,
        })
    }
}

impl ReadBackend for LinuxReader {
    fn geometry(&self) -> (u32, u64) {
        (self.sector_size, self.capacity)
    }

    fn read(
        &mut self,
        offset: u64,
        bytes: usize,
        deadline: Instant,
        cancelled: &dyn Fn() -> bool,
    ) -> ReadResult {
        if bytes == 0 || bytes > self.block_size {
            return ReadResult::Stop(Stop::IoError, Some("invalid scan read size".into()));
        }
        if self.requests.try_send((offset, bytes)).is_err() {
            return ReadResult::Stop(Stop::IoError, Some("scan worker unavailable".into()));
        }
        loop {
            if cancelled() {
                return ReadResult::Stop(Stop::Cancelled, None);
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return ReadResult::Stop(Stop::Timeout, None);
            }
            match self
                .responses
                .recv_timeout(remaining.min(Duration::from_millis(50)))
            {
                Ok(result) => return result,
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return ReadResult::Stop(Stop::IoError, Some("scan worker exited".into()));
                }
            }
        }
    }
}

pub fn scan(
    device_id: String,
    reader: &mut impl ReadBackend,
    options: &Options,
    cancelled: impl Fn() -> bool,
    mut progress: impl FnMut(Progress),
) -> Result<Report, Error> {
    let (sector_bytes, capacity) = reader.geometry();
    let sector = u64::from(sector_bytes);
    let block = options.block_size as u64;
    if sector == 0
        || !capacity.is_multiple_of(sector)
        || block < sector
        || !block.is_multiple_of(sector)
        || options.block_size > MAX_READ_BYTES
        || options.slow.is_zero()
        || options.severe <= options.slow
        || options.read_timeout.is_zero()
        || options.total_timeout.is_zero()
    {
        return Err(Error::InvalidData(
            "invalid scan geometry, block size, or thresholds".into(),
        ));
    }
    let remaining = (capacity / sector).saturating_sub(options.start_lba);
    let total = options.sector_count.unwrap_or(remaining);
    if total == 0 || total > remaining {
        return Err(Error::InvalidData(
            "scan range is outside the device".into(),
        ));
    }
    let cell_span = total.div_ceil(MAX_MAP_CELLS);
    // Keep cells on read boundaries so a latency sample belongs to one cell.
    let sectors_per_read = block / sector;
    let cell_span = cell_span
        .div_ceil(sectors_per_read)
        .checked_mul(sectors_per_read)
        .ok_or_else(|| Error::InvalidData("scan map overflow".into()))?;
    let map = (0..total.div_ceil(cell_span))
        .map(|index| {
            let relative = index * cell_span;
            Cell {
                start_lba: options.start_lba + relative,
                sector_count: cell_span.min(total - relative),
                attempted_sectors: 0,
                readable_sectors: 0,
                worst_latency_micros: 0,
                state: CellState::Untested,
            }
        })
        .collect();
    let mut report = Report {
        schema_version: 1,
        device_id,
        logical_sector_bytes: sector_bytes,
        start_lba: options.start_lba,
        requested_sectors: total,
        attempted_sectors: 0,
        readable_sectors: 0,
        failed_reads: 0,
        first_failed_range_lba: None,
        last_failed_range_lba: None,
        elapsed_millis: 0,
        stop: Stop::Complete,
        error: None,
        map,
    };
    let start = Instant::now();
    let deadline = start
        .checked_add(options.total_timeout)
        .ok_or_else(|| Error::InvalidData("scan duration overflow".into()))?;
    while report.attempted_sectors < total {
        if cancelled() {
            report.stop = Stop::Cancelled;
            break;
        }
        let now = Instant::now();
        if now >= deadline {
            report.stop = Stop::Timeout;
            break;
        }
        let relative = report.attempted_sectors;
        let lba = options.start_lba + relative;
        let count = sectors_per_read.min(total - relative);
        let read_deadline = now
            .checked_add(options.read_timeout)
            .map_or(deadline, |value| value.min(deadline));
        let (state, latency) = match reader.read(
            lba * sector,
            (count * sector) as usize,
            read_deadline,
            &cancelled,
        ) {
            ReadResult::Complete(elapsed) => {
                report.readable_sectors += count;
                let state = if elapsed >= options.severe {
                    CellState::Delayed
                } else if elapsed >= options.slow {
                    CellState::Slow
                } else {
                    CellState::Read
                };
                (state, elapsed)
            }
            ReadResult::Failed(elapsed) => {
                report.failed_reads += 1;
                report.first_failed_range_lba.get_or_insert(lba);
                report.last_failed_range_lba = Some(lba + count - 1);
                (CellState::Failure, elapsed)
            }
            ReadResult::Stop(stop, error) => {
                report.stop = stop;
                report.error = error;
                break;
            }
        };
        let cell = &mut report.map[(relative / cell_span) as usize];
        cell.state = cell.state.max(state);
        cell.attempted_sectors += count;
        if state != CellState::Failure {
            cell.readable_sectors += count;
        }
        cell.worst_latency_micros = cell
            .worst_latency_micros
            .max(latency.as_micros().try_into().unwrap_or(u64::MAX));
        report.attempted_sectors += count;
        progress(Progress {
            attempted: report.attempted_sectors,
            total,
            elapsed: start.elapsed(),
        });
    }
    report.elapsed_millis = start.elapsed().as_millis().try_into().unwrap_or(u64::MAX);
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    struct Reader {
        responses: VecDeque<ReadResult>,
        requests: Vec<(u64, usize)>,
    }

    impl ReadBackend for Reader {
        fn geometry(&self) -> (u32, u64) {
            (4096, 16 * 4096)
        }

        fn read(
            &mut self,
            offset: u64,
            bytes: usize,
            _: Instant,
            _: &dyn Fn() -> bool,
        ) -> ReadResult {
            self.requests.push((offset, bytes));
            self.responses.pop_front().unwrap()
        }
    }

    fn options() -> Options {
        Options {
            start_lba: 3,
            sector_count: Some(7),
            block_size: 8192,
            slow: Duration::from_millis(20),
            severe: Duration::from_millis(50),
            read_timeout: Duration::from_secs(5),
            total_timeout: Duration::from_secs(30),
        }
    }

    #[test]
    fn scans_4kn_offsets_and_preserves_the_failed_range() {
        let ms = Duration::from_millis;
        let mut reader = Reader {
            requests: vec![],
            responses: [
                ReadResult::Complete(ms(2)),
                ReadResult::Complete(ms(20)),
                ReadResult::Failed(ms(80)),
                ReadResult::Complete(ms(50)),
            ]
            .into(),
        };
        let mut progress = vec![];
        let report = scan(
            "fixture".into(),
            &mut reader,
            &options(),
            || false,
            |p| progress.push(p.attempted),
        )
        .unwrap();
        assert_eq!(
            reader.requests,
            [
                (3 * 4096, 8192),
                (5 * 4096, 8192),
                (7 * 4096, 8192),
                (9 * 4096, 4096)
            ]
        );
        assert_eq!(progress, [2, 4, 6, 7]);
        assert_eq!(report.stop, Stop::Complete);
        assert_eq!(report.readable_sectors, 5);
        assert_eq!(report.failed_reads, 1);
        assert_eq!(
            (report.first_failed_range_lba, report.last_failed_range_lba),
            (Some(7), Some(8))
        );
        assert_eq!(
            report.map.iter().map(|cell| cell.state).collect::<Vec<_>>(),
            [
                CellState::Read,
                CellState::Slow,
                CellState::Failure,
                CellState::Delayed
            ]
        );
    }

    #[test]
    fn cancellation_returns_a_partial_map() {
        let mut reader = Reader {
            requests: vec![],
            responses: [ReadResult::Complete(Duration::ZERO)].into(),
        };
        let cancelled = std::cell::Cell::new(false);
        let report = scan(
            "fixture".into(),
            &mut reader,
            &options(),
            || cancelled.get(),
            |_| cancelled.set(true),
        )
        .unwrap();
        assert_eq!(report.stop, Stop::Cancelled);
        assert_eq!(report.attempted_sectors, 2);
        assert_eq!(report.map[1].state, CellState::Untested);
    }

    #[test]
    fn read_timeout_is_not_a_media_failure() {
        let mut reader = Reader {
            requests: vec![],
            responses: [ReadResult::Stop(Stop::Timeout, None)].into(),
        };
        let report = scan("fixture".into(), &mut reader, &options(), || false, |_| {}).unwrap();
        assert_eq!(report.stop, Stop::Timeout);
        assert_eq!(report.failed_reads, 0);
        assert_eq!(report.attempted_sectors, 0);
        assert_eq!(report.map[0].state, CellState::Untested);
    }

    #[test]
    fn invalid_range_and_unaligned_reads_are_rejected_before_io() {
        let mut reader = Reader {
            requests: vec![],
            responses: VecDeque::new(),
        };
        let mut options = options();
        options.block_size = 512;
        assert!(scan("fixture".into(), &mut reader, &options, || false, |_| {}).is_err());
        options.block_size = 4096;
        options.start_lba = 15;
        assert!(scan("fixture".into(), &mut reader, &options, || false, |_| {}).is_err());
        assert!(reader.requests.is_empty());
    }
}
