//! Narrow system-bus interface for authorized OxideDisk diagnostics.
use disk_core::{Device, DeviceKind, Diagnostics, Error, Snapshot, TestRequest, resolve_device};
use disk_diagnostics::self_test::prepare;
use disk_discovery::MonitoringDiscovery;
use disk_health::Policy;
use disk_smart::Smartctl;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Arc,
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::sync::{Semaphore, SemaphorePermit};
use zbus::{Connection, fdo, message::Header, wire::Variant};

pub const BUS: &str = "io.github.theboymurky.OxideDisk1";
pub const INTERFACE: &str = "io.github.theboymurky.OxideDisk1.Diagnostics";
pub const OBJECT: &str = "/io/github/theboymurky/OxideDisk1/Diagnostics";
const INSPECT: &str = "io.github.theboymurky.oxidedisk.inspect";
const SELF_TEST: &str = "io.github.theboymurky.oxidedisk.self-test";

pub struct Service {
    pending_authorizations: Semaphore,
    disk_operations: Arc<Semaphore>,
    next_authorization: AtomicU64,
    audit: PathBuf,
}

#[derive(Clone, Copy)]
enum Action {
    Inspect,
    Test(TestRequest),
}

impl Action {
    fn policy(self) -> &'static str {
        match self {
            Self::Inspect => INSPECT,
            Self::Test(_) => SELF_TEST,
        }
    }
    fn operation(self) -> &'static str {
        match self {
            Self::Inspect => "inspect",
            Self::Test(TestRequest::Short) => "start_short",
            Self::Test(TestRequest::Extended) => "start_extended",
            Self::Test(TestRequest::Cancel) => "cancel",
            Self::Test(_) => "unsupported",
        }
    }
}

enum Diagnostic {
    Data(String, u8),
    TestAccepted,
}

impl Service {
    pub fn new(audit: PathBuf) -> Result<Self, disk_storage::Error> {
        disk_storage::Store::open(&audit, 32 * 1024 * 1024)?;
        Ok(Self {
            pending_authorizations: Semaphore::new(8),
            disk_operations: Arc::new(Semaphore::new(1)),
            next_authorization: AtomicU64::new(1),
            audit,
        })
    }

    async fn authorize(
        &self,
        sender: &zbus::names::UniqueName<'_>,
        connection: &Connection,
        action: Action,
        interactive: bool,
    ) -> fdo::Result<u32> {
        let _slot = acquire(&self.pending_authorizations)?;
        let allow_interaction = u32::from(interactive);
        let id = format!(
            "oxidedisk-{}-{}",
            std::process::id(),
            self.next_authorization.fetch_add(1, Ordering::Relaxed)
        );
        let authority = zbus::Proxy::new(
            connection,
            "org.freedesktop.PolicyKit1",
            "/org/freedesktop/PolicyKit1/Authority",
            "org.freedesktop.PolicyKit1.Authority",
        );
        let authority = tokio::time::timeout(Duration::from_secs(5), authority)
            .await
            .map_err(|_| denied())?
            .map_err(|_| denied())?;
        let details: HashMap<&str, &str> = HashMap::new();
        let subject = (
            "system-bus-name",
            HashMap::from([("name", Variant::from(sender.as_str()))]),
        );
        let args = (
            subject,
            action.policy(),
            details,
            allow_interaction,
            id.as_str(),
        );
        let check = authority
            .call::<_, _, (bool, bool, HashMap<String, String>)>("CheckAuthorization", &args);
        match tokio::time::timeout(Duration::from_secs(45), check).await {
            Ok(Ok((true, _, _))) => {}
            Err(_) => {
                let _ = tokio::time::timeout(
                    Duration::from_secs(1),
                    authority.call::<_, _, ()>("CancelCheckAuthorization", &(id.as_str(),)),
                )
                .await;
                return Err(denied());
            }
            _ => return Err(denied()),
        }
        let lookup = async {
            fdo::DBusProxy::new(connection)
                .await?
                .get_connection_unix_user(sender.clone().into())
                .await
        };
        tokio::time::timeout(Duration::from_secs(3), lookup)
            .await
            .map_err(|_| denied())?
            .map_err(|_| denied())
    }

    async fn dispatch(
        &self,
        action: Action,
        selector: &str,
        sequence: u64,
        interactive: bool,
        header: Header<'_>,
        connection: &Connection,
    ) -> fdo::Result<Diagnostic> {
        validate_selector(selector, sequence)?;
        let sender = header
            .sender()
            .filter(|sender| sender.as_str().starts_with(':'))
            .ok_or_else(denied)?;
        let uid = match self
            .authorize(sender, connection, action, interactive)
            .await
        {
            Ok(uid) => uid,
            Err(error) => {
                tracing::warn!(
                    operation = action.operation(),
                    "D-Bus authorization rejected"
                );
                return Err(error);
            }
        };
        self.admit_authorized(action, selector, sequence, uid).await
    }

    async fn admit_authorized(
        &self,
        action: Action,
        selector: &str,
        sequence: u64,
        uid: u32,
    ) -> fdo::Result<Diagnostic> {
        // An owned permit stays with any blocking task even if its client disconnects.
        let slot = self
            .disk_operations
            .clone()
            .try_acquire_owned()
            .map_err(|_| fdo::Error::LimitsExceeded("diagnostic service busy".into()))?;
        let selector = selector.to_owned();
        let audit = self.audit.clone();
        tokio::task::spawn_blocking(move || {
            let _slot = slot;
            operate(&audit, action, &selector, sequence, uid)
        })
        .await
        .map_err(|_| fdo::Error::Failed("diagnostic worker failed".into()))?
    }
}

#[zbus::interface(name = "io.github.theboymurky.OxideDisk1.Diagnostics")]
impl Service {
    async fn inspect(
        &self,
        selector: &str,
        sequence: u64,
        interactive: bool,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &Connection,
    ) -> fdo::Result<(String, u8)> {
        match self
            .dispatch(
                Action::Inspect,
                selector,
                sequence,
                interactive,
                header,
                connection,
            )
            .await?
        {
            Diagnostic::Data(raw, status) => Ok((raw, status)),
            Diagnostic::TestAccepted => {
                Err(fdo::Error::Failed("unexpected diagnostic response".into()))
            }
        }
    }

    async fn start_self_test(
        &self,
        selector: &str,
        sequence: u64,
        extended: bool,
        interactive: bool,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &Connection,
    ) -> fdo::Result<()> {
        let request = if extended {
            TestRequest::Extended
        } else {
            TestRequest::Short
        };
        self.dispatch(
            Action::Test(request),
            selector,
            sequence,
            interactive,
            header,
            connection,
        )
        .await
        .map(|_| ())
    }

    async fn cancel_self_test(
        &self,
        selector: &str,
        sequence: u64,
        interactive: bool,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &Connection,
    ) -> fdo::Result<()> {
        self.dispatch(
            Action::Test(TestRequest::Cancel),
            selector,
            sequence,
            interactive,
            header,
            connection,
        )
        .await
        .map(|_| ())
    }
}

fn acquire(semaphore: &Semaphore) -> fdo::Result<SemaphorePermit<'_>> {
    semaphore
        .try_acquire()
        .map_err(|_| fdo::Error::LimitsExceeded("diagnostic service busy".into()))
}

fn denied() -> fdo::Error {
    fdo::Error::AccessDenied("Polkit authorization required".into())
}

fn validate_selector(selector: &str, sequence: u64) -> fdo::Result<()> {
    if sequence == 0
        || selector.len() > 512
        || selector.chars().any(char::is_control)
        || !["wwn:", "serial:", "kernel:"].iter().any(|prefix| {
            selector
                .strip_prefix(prefix)
                .is_some_and(|key| !key.is_empty())
        })
    {
        return Err(fdo::Error::InvalidArgs(
            "expected an OxideDisk inventory ID and disk sequence".into(),
        ));
    }
    Ok(())
}

fn timestamp() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|time| time.as_secs().try_into().ok())
        .unwrap_or(0)
}

fn operate(
    audit: &Path,
    action: Action,
    selector: &str,
    sequence: u64,
    uid: u32,
) -> fdo::Result<Diagnostic> {
    let store = disk_storage::Store::open_existing(audit)
        .map_err(|_| fdo::Error::Failed("operation audit database unavailable".into()))?;
    let log = |phase, operation_id| {
        store.audit_operation(timestamp(), uid, action.operation(), phase, operation_id)
    };
    let operation_id = log("admitted", None)
        .map_err(|_| fdo::Error::Failed("cannot record operation intent".into()))?;
    let result = perform(action, selector, sequence);
    let phase = if result.is_ok() {
        "completed"
    } else {
        "failed"
    };
    if log(phase, Some(operation_id)).is_err() {
        tracing::error!(
            operation = action.operation(),
            phase,
            "operation audit update failed"
        );
    }
    tracing::info!(
        operation = action.operation(),
        phase,
        uid,
        "authorized D-Bus diagnostic"
    );
    result.map_err(|error| {
        let message = match error {
            Error::DeviceChanged | Error::InvalidDevice(_) => {
                "the device attachment changed or no longer exists"
            }
            Error::MissingTool(_) => "system diagnostic tool is missing",
            _ => "diagnostic unavailable; inspect local service logs and device capabilities",
        };
        fdo::Error::Failed(message.into())
    })
}

fn perform(action: Action, selector: &str, sequence: u64) -> Result<Diagnostic, Error> {
    let device = resolve_device(&MonitoringDiscovery, selector)?;
    if device.disk_sequence != Some(sequence)
        || !matches!(device.kind, DeviceKind::Physical | DeviceKind::UnknownDisk)
    {
        return Err(Error::DeviceChanged);
    }
    match action {
        Action::Inspect => {
            let snapshot = Smartctl.collect(&device)?;
            let raw = snapshot
                .raw_json
                .ok_or_else(|| Error::Process("no diagnostic output".into()))?;
            let status = snapshot
                .exit_mask
                .ok_or_else(|| Error::Process("no diagnostic exit status".into()))?;
            Ok(Diagnostic::Data(raw, status))
        }
        Action::Test(request) => {
            let prepared = prepare(&device, &Smartctl, &Policy::default(), request, false)?;
            let output = prepared.execute()?;
            let raw = String::from_utf8(output.stdout)
                .map_err(|_| Error::InvalidData("invalid diagnostic output".into()))?;
            disk_smart::parse(raw, output.status)?;
            if output.status & 7 != 0 {
                return Err(Error::Process("device rejected self-test command".into()));
            }
            Ok(Diagnostic::TestAccepted)
        }
    }
}

/// Adapts an explicit authorized inspection to the existing application port.
pub struct SystemDiagnostics {
    pub interactive: bool,
}

impl Diagnostics for SystemDiagnostics {
    fn collect(&self, device: &Device) -> Result<Snapshot, Error> {
        let sequence = device.disk_sequence.ok_or(Error::DeviceChanged)?;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        runtime.block_on(async {
            let operation = async {
                let connection = Connection::system().await?;
                let proxy = zbus::Proxy::new(&connection, BUS, OBJECT, INTERFACE).await?;
                proxy
                    .call::<_, _, (String, u8)>(
                        "Inspect",
                        &(device.id.as_str(), sequence, self.interactive),
                    )
                    .await
            };
            let (raw, status) = tokio::time::timeout(Duration::from_secs(80), operation)
                .await
                .map_err(|_| Error::Process("system diagnostic request timed out".into()))?
                .map_err(|error| {
                    Error::Process(format!("system diagnostic request failed: {error}"))
                })?;
            disk_smart::parse(raw, status)
        })
    }
}

pub fn system_self_test(
    device: &Device,
    request: TestRequest,
    interactive: bool,
) -> Result<(), Error> {
    let sequence = device.disk_sequence.ok_or(Error::DeviceChanged)?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async {
        let operation = async {
            let connection = Connection::system().await?;
            let proxy = zbus::Proxy::new(&connection, BUS, OBJECT, INTERFACE).await?;
            match request {
                TestRequest::Short | TestRequest::Extended => {
                    proxy
                        .call::<_, _, ()>(
                            "StartSelfTest",
                            &(
                                device.id.as_str(),
                                sequence,
                                request == TestRequest::Extended,
                                interactive,
                            ),
                        )
                        .await
                }
                TestRequest::Cancel => {
                    proxy
                        .call::<_, _, ()>(
                            "CancelSelfTest",
                            &(device.id.as_str(), sequence, interactive),
                        )
                        .await
                }
                _ => Err(zbus::Error::Failure(
                    "test unsupported over the system service".into(),
                )),
            }
        };
        tokio::time::timeout(Duration::from_secs(105), operation)
            .await
            .map_err(|_| Error::Process("system self-test request timed out".into()))?
            .map_err(|error| Error::Process(format!("system self-test request failed: {error}")))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inventory_envelope_rejects_paths_options_and_missing_generations() {
        assert!(validate_selector("wwn:0x123", 10).is_ok());
        assert!(validate_selector("/dev/sda", 10).is_err());
        assert!(validate_selector("kernel:sda\n", 10).is_err());
        assert!(validate_selector("serial:", 10).is_err());
        assert!(validate_selector("kernel:sda", 0).is_err());
        assert_eq!(Action::Inspect.policy(), INSPECT);
        assert_eq!(Action::Test(TestRequest::Cancel).policy(), SELF_TEST);
    }

    #[test]
    fn diagnostic_limit_rejects_a_second_operation() {
        let gate = Semaphore::new(1);
        let first = acquire(&gate).unwrap();
        assert!(acquire(&gate).is_err());
        drop(first);
        assert!(acquire(&gate).is_ok());
    }
}

#[cfg(test)]
mod bus_tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    struct Authority {
        observed: Arc<Mutex<Vec<(String, String)>>>,
        allowed: Arc<std::sync::atomic::AtomicBool>,
    }

    #[zbus::interface(name = "org.freedesktop.PolicyKit1.Authority")]
    impl Authority {
        async fn check_authorization(
            &self,
            subject: (String, HashMap<String, zbus::wire::OwnedVariant>),
            action: String,
            _details: HashMap<String, String>,
            _flags: u32,
            _id: String,
        ) -> (bool, bool, HashMap<String, String>) {
            assert_eq!(subject.0, "system-bus-name");
            let sender = <&str>::try_from(&subject.1["name"]).unwrap().to_owned();
            self.observed.lock().unwrap().push((sender, action));
            (self.allowed.load(Ordering::Relaxed), false, HashMap::new())
        }
    }

    #[tokio::test]
    #[ignore = "requires dbus-run-session"]
    async fn authenticated_sender_is_authorized_and_denials_do_not_dispatch() {
        let directory = tempfile::tempdir().unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let audit = directory.path().join("audit.sqlite3");
        let observed = Arc::new(Mutex::new(Vec::new()));
        let allowed = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let _authority = zbus::connection::Builder::session()
            .name("org.freedesktop.PolicyKit1")
            .serve_at(
                "/org/freedesktop/PolicyKit1/Authority",
                Authority {
                    observed: observed.clone(),
                    allowed: allowed.clone(),
                },
            )
            .build()
            .await
            .unwrap();
        let _service = zbus::connection::Builder::session()
            .name(BUS)
            .serve_at(OBJECT, Service::new(audit.clone()).unwrap())
            .build()
            .await
            .unwrap();
        let caller = Connection::session().await.unwrap();
        let proxy = zbus::Proxy::new(&caller, BUS, OBJECT, INTERFACE)
            .await
            .unwrap();
        let args = ("kernel:oxidedisk-test-fixture", 123_u64, false);
        let error = proxy
            .call::<_, _, (String, u8)>("Inspect", &args)
            .await
            .unwrap_err();
        assert!(
            matches!(&error,zbus::Error::FDO(inner) if matches!(inner.as_ref(),fdo::Error::AccessDenied(_))),
            "unexpected authorization reply: {error:?}"
        );
        let store = disk_storage::Store::read_only(&audit).unwrap();
        assert!(store.audit_history(10).unwrap().is_empty());
        assert_eq!(
            observed.lock().unwrap().as_slice(),
            &[(
                caller.unique_name().unwrap().as_str().into(),
                INSPECT.into()
            )]
        );

        allowed.store(true, Ordering::Relaxed);
        let error = proxy
            .call::<_, _, (String, u8)>("Inspect", &args)
            .await
            .unwrap_err();
        assert!(
            matches!(&error,zbus::Error::FDO(inner) if matches!(inner.as_ref(),fdo::Error::Failed(_))),
            "unexpected diagnostic reply: {error:?}"
        );
        let rows = store.audit_history(10).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0]["phase"], "failed");
        assert_eq!(rows[1]["phase"], "admitted");
        assert_eq!(rows[0]["operation_id"], rows[1]["operation_id"]);
    }
}
