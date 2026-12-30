//! Bounded authoritative receiver and isolated analytical projection worker.
use admission_kernel::telemetry::{elastic_can_admit, elastic_lease_return};

#[cfg(test)]
mod acceptance_tests;
pub mod alert_inbox;
pub mod alert_journal;
mod config;
mod dispatch;
pub mod engine;
mod handshake;
mod handshake_io;
pub mod issuer_config;
pub mod ledger;
mod plan_cursor;
mod scaling;
mod segment_ticket;
mod self_observation;
mod worker_pool;
use config::{Auth, ServeConfig, matches, secret};
pub use config::{Config, DecisionWriterGrant, NodeGrant};
#[cfg(test)]
use dispatch::handle;
use dispatch::respond;
#[cfg(test)]
use fabric::canonical::{
    ProjectionReadiness, ProjectionReadyRequest, ProjectionReason, ProjectionStatus, Response,
};
#[cfg(test)]
use fabric::query::QueryRequest;
use fabric::{
    canonical::{self, Request},
    observation, resources,
};
#[cfg(test)]
use fabric_core::scaling::CalculusEvent;
use fabric_core::scaling::{CalculusConfig, CalculusTracker, ResourceBudget};
use fabric_query::{Projection, ProjectionTuning};
use ledger::Ledger;
use parking_lot::{FairMutex, FairMutexGuard};
use scaling::{CALCULUS_SAMPLE_INTERVAL, probe_host_envelope};
use self_observation::{REPORT_INTERVAL, ReportState, ServerTelemetry};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    io::Write,
    mem::DropGuard,
    net::{SocketAddr, TcpListener},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, RwLock, TryLockError,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
#[cfg(test)]
use std::{fs, os::unix::fs::PermissionsExt};
pub(crate) struct QuerySlot {
    pub(crate) active: bool,
    pub(crate) id: String,
    pub(crate) cancel: Arc<AtomicBool>,
}
pub(crate) struct QueryGuard(Arc<Mutex<QuerySlot>>);
impl Drop for QueryGuard {
    fn drop(&mut self) {
        if let Ok(mut s) = self.0.lock() {
            s.active = false;
            s.id.clear();
        }
    }
}
pub(crate) struct ReadState {
    pub(crate) pressure: AtomicBool,
    pub(crate) canonical_active: AtomicUsize,
    pub(crate) canonical_activity_generation: AtomicU64,
    pub(crate) queries: Arc<Mutex<QuerySlot>>,
    pub(crate) admission: FairMutex<()>,
    pub(crate) reader: Mutex<ledger::Reader>,
    pub(crate) authority: String,
    pub(crate) ticket_key: [u8; 32],
    pub(crate) ticket_epoch: Instant,
    pub(crate) frontiers: RwLock<BTreeMap<String, u64>>,
    pub(crate) engine: Option<engine::Greptime>,
    pub(crate) telemetry: Option<ServerTelemetry>,
    pub(crate) plan_hints: Mutex<plan_cursor::Hints>,
    pub(crate) alert_inbox: Option<alert_inbox::Runtime>,
}
pub struct Server {
    listener: TcpListener,
    ledger: Arc<Mutex<Ledger>>,
    projection: Arc<Mutex<Projection>>,
    auth: Arc<Auth>,
    stop: Arc<AtomicBool>,
    max_connections: usize,
    projection_error: Arc<Mutex<Option<String>>>,
    reads: Arc<ReadState>,
    budget: ResourceBudget,
    storage_dir: PathBuf,
    projection_dir: PathBuf,
    canonical_quota_bytes: u64,
    projection_quota_bytes: u64,
    enrolled_origins: usize,
}
enum ServerProfile {
    Default,
    AlertInbox(alert_inbox::AlertInboxConfig),
    #[cfg(test)]
    Issuer(issuer_config::IssuerProvision),
}
impl Server {
    pub fn open(config: Config) -> Result<Self, String> {
        Self::open_inner(config, ServerProfile::Default)
    }
    // Activate only inside the qualification harness until reservations are measured.
    #[cfg(test)]
    fn open_with_issuer(
        config: Config,
        issuer: issuer_config::IssuerProvision,
    ) -> Result<Self, String> {
        Self::open_inner(config, ServerProfile::Issuer(issuer))
    }
    fn open_inner(config: Config, profile: ServerProfile) -> Result<Self, String> {
        let (inbox, issuer): (_, Option<issuer_config::IssuerProvision>) = match profile {
            ServerProfile::Default => (None, None),
            ServerProfile::AlertInbox(inbox) => (Some(inbox), None),
            #[cfg(test)]
            ServerProfile::Issuer(issuer) => (None, Some(issuer)),
        };
        if issuer.is_some() && config.engine_endpoint.is_some() {
            return Err("issuer profile requires native receiver".into());
        }
        let address: SocketAddr = config
            .listen
            .parse()
            .map_err(|_| "invalid listen address")?;
        if !address.ip().is_loopback()
            || !(1..=resources::MAX_RECEIVER_CONNECTIONS).contains(&config.max_connections)
            || config.nodes.is_empty()
            || config.nodes.len() > 32
            || !config.storage.is_absolute()
            || !config.projection.is_absolute()
        {
            return Err("invalid receiver limits/paths".into());
        }
        let reader = secret(&config.reader_credential_file)?;
        let mut nodes = BTreeMap::new();
        for node in &config.nodes {
            if node.origin.is_empty() || node.origin.len() > 128 || nodes.contains_key(&node.origin)
            {
                return Err("invalid/duplicate node origin".into());
            }
            let token = secret(&node.credential_file)?;
            if matches(&reader, &token) || nodes.values().any(|s: &String| matches(s, &token)) {
                return Err("credentials must have disjoint grants".into());
            }
            nodes.insert(node.origin.clone(), token);
        }
        let mut writers = BTreeMap::new();
        let mut writer_bindings = BTreeMap::new();
        let mut scopes = std::collections::BTreeSet::new();
        let valid = |s: &str| {
            !s.is_empty()
                && s.len() <= 128
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':'))
        };
        if config.decision_writers.len() > 16 {
            return Err("too many decision writers".into());
        }
        for grant in &config.decision_writers {
            if !valid(&grant.writer)
                || !valid(&grant.scope)
                || !valid(&grant.producer)
                || !nodes.contains_key(&grant.origin)
                || writers.contains_key(&grant.writer)
                || !scopes.insert(grant.scope.clone())
            {
                return Err("invalid decision writer grant".into());
            }
            let token = secret(&grant.credential_file)?;
            if matches(&reader, &token)
                || nodes
                    .values()
                    .chain(writers.values())
                    .any(|s| matches(s, &token))
            {
                return Err("credentials must have disjoint grants".into());
            }
            writers.insert(grant.writer.clone(), token);
            writer_bindings.insert(
                grant.writer.clone(),
                handshake::WriterBinding {
                    writer: grant.writer.clone(),
                    scope: grant.scope.clone(),
                    origin: grant.origin.clone(),
                    producer: grant.producer.clone(),
                },
            );
        }
        let mut issuer_secrets = BTreeMap::new();
        if let Some(profile) = &issuer {
            if profile.scopes.is_empty()
                || profile.scopes.len() > 32
                || profile.aggregate_bytes == 0
                || profile.physical_reserve_bytes == 0
                || profile.policy_sha256 == [0; 32]
            {
                return Err("invalid issuer profile".into());
            }
            let mut issuer_scopes = std::collections::BTreeSet::new();
            let mut principal_names = std::collections::BTreeSet::new();
            let mut total = 0u64;
            for scope in &profile.scopes {
                if !valid(&scope.name)
                    || !issuer_scopes.insert(scope.name.clone())
                    || !nodes.contains_key(&scope.allowed_origin)
                    || scope.max_bytes == 0
                    || scope.max_rows == 0
                    || scope.principals.is_empty()
                    || scope.principals.len() > 32
                {
                    return Err("invalid issuer scope".into());
                }
                total = total
                    .checked_add(scope.max_bytes)
                    .ok_or("issuer quota overflow")?;
                for principal in &scope.principals {
                    if 1 + nodes.len() + writers.len() + issuer_secrets.len()
                        >= canonical::MAX_SERVER_PROOFS
                    {
                        return Err("server credential proof limit exceeded".into());
                    }
                    if !valid(&principal.name) || !principal_names.insert(principal.name.clone()) {
                        return Err("invalid issuer principal".into());
                    }
                    if principal
                        .review_author
                        .is_some_and(|author| author.actor == [0; 32] || author.team == [0; 32])
                    {
                        return Err("invalid issuer review attribution".into());
                    }
                    let token = secret(&principal.credential_file)?;
                    if matches(&reader, &token)
                        || nodes
                            .values()
                            .chain(writers.values())
                            .any(|s| matches(s, &token))
                        || issuer_secrets.values().any(
                            |(s, _): &(String, fabric_evidence::issuer::Binding)| {
                                matches(s, &token)
                            },
                        )
                    {
                        return Err("credentials must have disjoint grants".into());
                    }
                    // The receiver authority is bound after the ledger opens.
                    issuer_secrets.insert(
                        principal.name.clone(),
                        (
                            token,
                            fabric_evidence::issuer::Binding {
                                receiver: String::new(),
                                scope: scope.name.clone(),
                                restore_epoch: profile.restore_epoch,
                                principal: principal.name.clone(),
                                credential_generation: principal.credential_generation,
                            },
                        ),
                    );
                }
            }
            if total > profile.aggregate_bytes {
                return Err("issuer aggregate quota exceeded".into());
            }
        }
        if config
            .node_quota_bytes
            .keys()
            .any(|origin| !nodes.contains_key(origin))
        {
            return Err("canonical node quota requires a configured origin".into());
        }
        let engine_auth_token = match (&config.engine_endpoint, &config.engine_auth_token_file) {
            (Some(_), Some(token_path)) => Some(secret(token_path)?),
            (Some(_), None) if config.allow_unauthenticated_loopback_engine => None,
            (Some(_), None) => {
                return Err(
                    "engine_endpoint requires engine_auth_token_file unless allow_unauthenticated_loopback_engine is true"
                        .into(),
                );
            }
            (None, Some(_)) => {
                return Err("engine_auth_token_file requires engine_endpoint".into());
            }
            (None, None) => None,
        };
        let enrolled_origins: Vec<String> = nodes.keys().cloned().collect();
        let omitted_count = enrolled_origins
            .iter()
            .filter(|origin| !config.node_quota_bytes.contains_key(*origin))
            .count();
        let explicit_canonical_sum: u64 = config.node_quota_bytes.values().copied().sum();
        let usable_canonical_pool = if config.engine_endpoint.is_some() {
            config
                .quota_bytes
                .saturating_sub(ledger::RESERVE)
                .saturating_sub(explicit_canonical_sum)
        } else {
            (config.quota_bytes.saturating_sub(ledger::RESERVE) / 2)
                .saturating_sub(explicit_canonical_sum)
        };
        let default_canonical_origin_quota = if omitted_count > 0 {
            Some((usable_canonical_pool / omitted_count as u64).max(1))
        } else {
            None
        };
        let enrolled_origins_count = enrolled_origins.len();
        ledger::private_dir(&config.storage)?;
        ledger::private_dir(&config.projection)?;
        let envelope = probe_host_envelope(&config.storage, &config.projection);
        let budget = ResourceBudget::derive(&envelope);
        let ledger = Arc::new(Mutex::new(Ledger::open_with_quotas_and_auth(
            &config.storage,
            config.quota_bytes,
            config.engine_endpoint.as_deref(),
            config.node_quota_bytes,
            default_canonical_origin_quota,
            enrolled_origins.clone(),
            engine_auth_token.as_deref(),
            config.allow_unauthenticated_loopback_engine,
        )?));
        ledger
            .lock()
            .map_err(|_| "canonical lock")?
            .set_cache_kib(budget.sqlite_cache_kib)?;
        ledger
            .lock()
            .map_err(|_| "canonical lock")?
            .provision_plan_scopes(&config.decision_writers)?;
        if let Some(profile) = &issuer {
            let mut state = ledger.lock().map_err(|_| "canonical lock")?;
            for (_, binding) in issuer_secrets.values_mut() {
                binding.receiver = state.authority.clone();
            }
            let mut principals = Vec::new();
            for scope in &profile.scopes {
                for principal in &scope.principals {
                    let (token, binding) = issuer_secrets
                        .get(&principal.name)
                        .ok_or("missing issuer credential")?;
                    principals.push(issuer_config::ProvisionedPrincipal {
                        binding: binding.clone(),
                        credential_sha256: Sha256::digest(token.as_bytes()).into(),
                        can_submit_corpus: principal.can_submit_corpus,
                        can_freeze_snapshot: principal.can_freeze_snapshot,
                        can_seal_review: principal.can_seal_review,
                        can_accept_review: principal.can_accept_review,
                        review_author: principal.review_author,
                        disclose_receipts: principal.disclose_receipts,
                    });
                }
            }
            state.provision_issuer(profile, &principals)?;
        }
        let projection_usable = config.projection_quota_bytes.saturating_sub(64 * 1024);
        let default_projection_origin_quota =
            Some((projection_usable / enrolled_origins.len() as u64).max(1));
        let mut projection_state = Projection::open_with_origin_quotas(
            &config.projection,
            config.projection_quota_bytes,
            BTreeMap::new(),
            default_projection_origin_quota,
        )?;
        projection_state.set_tuning(ProjectionTuning::from_budget(&budget));
        projection_state.bind_authority(&ledger.lock().map_err(|_| "canonical lock")?.authority)?;
        let frontiers = ledger.lock().map_err(|_| "canonical lock")?.frontiers()?;
        if projection_state
            .progress()
            .frontiers
            .iter()
            .any(|(o, n)| *n > frontiers.get(o).copied().unwrap_or(0))
        {
            return Err("projection ahead of canonical history; rebuild required".into());
        }
        let projection = Arc::new(Mutex::new(projection_state));
        let mut auth = Auth {
            reader,
            nodes,
            writers,
            writer_bindings,
            alerts: BTreeMap::new(),
            issuers: issuer_secrets,
        };
        let telemetry = ServerTelemetry::from_env(&auth).unwrap_or_else(|error| {
            eprintln!("fabric-server: self-telemetry disabled: {error}");
            None
        });
        let mut reads = {
            let state = ledger.lock().map_err(|_| "canonical lock")?;
            Arc::new(ReadState {
                pressure: AtomicBool::new(false),
                canonical_active: AtomicUsize::new(0),
                canonical_activity_generation: AtomicU64::new(0),
                queries: Arc::new(Mutex::new(QuerySlot {
                    active: false,
                    id: String::new(),
                    cancel: Arc::new(AtomicBool::new(false)),
                })),
                admission: FairMutex::new(()),
                reader: Mutex::new(state.reader()?),
                authority: state.authority.clone(),
                ticket_key: segment_ticket::new_key()?,
                ticket_epoch: Instant::now(),
                frontiers: RwLock::new(frontiers),
                engine: state.engine(),
                telemetry,
                plan_hints: Mutex::new(plan_cursor::Hints::default()),
                alert_inbox: None,
            })
        };
        if let Some(inbox) = inbox {
            Self::configure_alert_inbox(
                &mut auth,
                Arc::get_mut(&mut reads).ok_or("alert reads shared")?,
                inbox,
            )?;
        }
        let listener = TcpListener::bind(address).map_err(|e| e.to_string())?;
        listener.set_nonblocking(true).map_err(|e| e.to_string())?;
        Ok(Self {
            listener,
            ledger,
            projection,
            auth: Arc::new(auth),
            stop: Arc::new(AtomicBool::new(false)),
            max_connections: config.max_connections,
            projection_error: Arc::new(Mutex::new(None)),
            reads,
            budget,
            storage_dir: config.storage,
            projection_dir: config.projection,
            canonical_quota_bytes: config.quota_bytes,
            projection_quota_bytes: config.projection_quota_bytes,
            enrolled_origins: enrolled_origins_count,
        })
    }
    /// Enable a single in-process journal owner and dedicated alert-only grants.
    pub fn open_with_alert_inbox(
        config: Config,
        inbox: alert_inbox::AlertInboxConfig,
    ) -> Result<Self, String> {
        Self::open_inner(config, ServerProfile::AlertInbox(inbox))
    }
    fn configure_alert_inbox(
        auth: &mut Auth,
        reads: &mut ReadState,
        inbox: alert_inbox::AlertInboxConfig,
    ) -> Result<(), String> {
        let valid = |s: &str| {
            !s.is_empty()
                && s.len() <= 128
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':'))
        };
        if !valid(&inbox.provision_id) || inbox.grants.is_empty() || inbox.grants.len() > 16 {
            return Err("invalid alert inbox grants".into());
        }
        {
            let journal = inbox.journal.try_lock().map_err(|_| "alert inbox busy")?;
            if journal.provision().authority != reads.authority {
                return Err("alert inbox authority mismatch".into());
            }
        }
        if 1 + auth.nodes.len() + auth.writers.len() + inbox.grants.len()
            > canonical::MAX_SERVER_PROOFS
        {
            return Err("server credential proof limit exceeded".into());
        }
        for grant in &inbox.grants {
            if !valid(&grant.principal)
                || grant.provision_id != inbox.provision_id
                || auth.alerts.contains_key(&grant.principal)
            {
                return Err("invalid alert inbox grant".into());
            }
            let token = secret(&grant.credential_file)?;
            if matches(&auth.reader, &token)
                || auth
                    .nodes
                    .values()
                    .chain(auth.writers.values())
                    .any(|s| matches(s, &token))
                || auth.alerts.values().any(|(_, s)| matches(s, &token))
            {
                return Err("credentials must have disjoint grants".into());
            }
            auth.alerts
                .insert(grant.principal.clone(), (grant.provision_id.clone(), token));
        }
        reads.alert_inbox = Some(alert_inbox::Runtime::new(inbox)?);
        Ok(())
    }
    pub fn address(&self) -> String {
        self.listener
            .local_addr()
            .expect("bound listener")
            .to_string()
    }
    pub fn stop_handle(&self) -> Arc<AtomicBool> {
        self.stop.clone()
    }
    pub fn serve(self) -> Result<(), String> {
        let connection_limit = resources::connection_limit(self.max_connections);
        self.serve_with_limit(connection_limit)
    }

    fn serve_with_limit(self, connection_limit: usize) -> Result<(), String> {
        let mut next_sample = self.sample_pressure();
        let mut self_report = ReportState::default();
        let mut next_report = Instant::now();
        let calculus_epoch = Instant::now();
        let mut calculus = CalculusTracker::new(self.budget.clone(), CalculusConfig::default());
        let mut calculus_cache = scaling::SampleCache::default();
        let mut next_calculus = Instant::now();
        if let Some(telemetry) = &self.reads.telemetry {
            telemetry.started();
        }
        let reads = self.reads.clone();
        let projection = self.projection.clone();
        let stop = self.stop.clone();
        let projection_error = self.projection_error.clone();
        let native = reads.engine.is_some();
        let replay_ledger = self.ledger.clone();
        let flush_interval = Duration::from_millis(self.budget.projector_flush_interval_ms);
        let projector = thread::spawn(move || {
            let result = (|| {
                let mut last: Option<Instant> = None;
                let mut quiet_generation =
                    reads.canonical_activity_generation.load(Ordering::SeqCst);
                let mut quiet_since = Instant::now();
                while !stop.load(Ordering::SeqCst) {
                    if native
                        || last.is_some_and(|t| t.elapsed() < flush_interval)
                        || !projector_foreground_quiet(
                            &reads,
                            &mut quiet_generation,
                            &mut quiet_since,
                        )
                        || !optional_admission(reads.pressure.load(Ordering::Acquire), false)
                    {
                        thread::sleep(Duration::from_millis(25));
                        continue;
                    }
                    let checkpoint = projection
                        .lock()
                        .map_err(|_| "projection lock")?
                        .progress()
                        .checkpoint;
                    // Optional replay never queues behind foreground custody. Check
                    // activity before and after taking the fair permit because a
                    // foreground caller announces itself before it can queue.
                    let Some(admission) = reads.admission.try_lock() else {
                        thread::sleep(Duration::from_millis(25));
                        continue;
                    };
                    if !projector_foreground_quiet(&reads, &mut quiet_generation, &mut quiet_since)
                    {
                        drop(admission);
                        thread::sleep(Duration::from_millis(25));
                        continue;
                    }
                    let replay = match replay_ledger.try_lock() {
                        Ok(ledger) => {
                            if !projector_foreground_quiet(
                                &reads,
                                &mut quiet_generation,
                                &mut quiet_since,
                            ) {
                                None
                            } else {
                                // A foreground call that begins after the final
                                // idle observation may wait behind this one bounded
                                // replay; an in-flight SQLite read cannot be preempted.
                                Some(ledger.replay(checkpoint, 8192, 8 * 1024 * 1024))
                            }
                        }
                        Err(TryLockError::WouldBlock) => None,
                        Err(TryLockError::Poisoned(_)) => return Err("canonical lock".into()),
                    };
                    drop(admission);
                    let Some(replay) = replay else {
                        thread::sleep(Duration::from_millis(25));
                        continue;
                    };
                    let rows = match replay {
                        Ok(rows) => rows,
                        Err(err) if retry_projector_pressure(&err) => {
                            thread::sleep(Duration::from_millis(25));
                            continue;
                        }
                        Err(err) => return Err(err),
                    };
                    let full = rows.len() == 8192;
                    if !rows.is_empty() {
                        let result = projection
                            .lock()
                            .map_err(|_| "projection lock")?
                            .apply(&rows);
                        let retry = result
                            .as_ref()
                            .is_err_and(|err| retry_projector_pressure(err));
                        if let Some(telemetry) = &reads.telemetry {
                            let workload_rows = rows
                                .iter()
                                .filter(|row| telemetry.tracks(&row.origin))
                                .count();
                            telemetry.projection(workload_rows, result.is_ok(), retry);
                        }
                        if let Err(err) = result {
                            if retry {
                                thread::sleep(Duration::from_millis(25));
                                continue;
                            }
                            return Err(err);
                        }
                    }
                    if !full {
                        last = Some(Instant::now());
                    }
                    thread::sleep(Duration::from_millis(25));
                }
                Ok::<(), String>(())
            })();
            if let Err(error) = &result
                && let Ok(mut fault) = projection_error.lock()
            {
                *fault = Some(error.clone());
            }
            result
        });
        let active = Arc::new(AtomicUsize::new(0));
        let workers = connection_limit
            .min(self.budget.worker_threads)
            .clamp(2, 16);
        let pool = Arc::new(worker_pool::ConnectionWorkerPool::new(
            workers,
            connection_limit.max(4),
        )?);
        let handshake_auth = Arc::new(handshake::HandshakeAuth {
            reader: self.auth.reader.clone(),
            nodes: self.auth.nodes.clone(),
            writers: self.auth.writers.clone(),
            writer_bindings: self.auth.writer_bindings.clone(),
            alerts: self.auth.alerts.clone(),
            issuers: self.auth.issuers.clone(),
            authority: self.reads.authority.clone(),
        });
        let preauth_limit = (connection_limit * 4).clamp(16, 128);
        let preauth =
            handshake::PreAuthGate::spawn(self.stop.clone(), handshake_auth, preauth_limit, {
                let active = Arc::clone(&active);
                let pool = Arc::clone(&pool);
                let ledger = Arc::clone(&self.ledger);
                let projection = Arc::clone(&self.projection);
                let auth = Arc::clone(&self.auth);
                let projection_error = Arc::clone(&self.projection_error);
                let reads = Arc::clone(&self.reads);
                move |session| {
                    if !elastic_can_admit(
                        connection_limit as u64,
                        active.load(Ordering::SeqCst) as u64,
                    ) {
                        return;
                    }
                    active.fetch_add(1, Ordering::SeqCst);
                    let guard = DropGuard::new(Arc::clone(&active), |active| {
                        active.fetch_sub(1, Ordering::SeqCst);
                    });
                    let ledger = Arc::clone(&ledger);
                    let projection = Arc::clone(&projection);
                    let auth = Arc::clone(&auth);
                    let projection_error = Arc::clone(&projection_error);
                    let reads = Arc::clone(&reads);
                    let _ = pool.try_submit(move || {
                        let _connection_lease = guard;
                        let handshake::AuthenticatedSession {
                            stream: mut socket,
                            peer,
                            client_nonce,
                            server_nonce,
                            request_mac,
                        } = session;
                        let request = canonical::read_frame(
                            &mut socket,
                            Instant::now() + Duration::from_secs(2),
                        )
                        .and_then(|bytes| {
                            let grant = peer.verify_request(
                                &client_nonce,
                                &server_nonce,
                                &bytes,
                                &request_mac,
                            )?;
                            observation::check_json_depth(
                                &bytes,
                                canonical::MAX_FRAME,
                                observation::MAX_DEPTH + 6,
                            )?;
                            let req: Request =
                                serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
                            Ok((grant, req))
                        });
                        respond(
                            request,
                            &ledger,
                            &projection,
                            &auth,
                            &projection_error,
                            &reads,
                            |body| {
                                let _ = canonical::write_frame(
                                    &mut socket,
                                    body,
                                    Instant::now() + Duration::from_secs(2),
                                );
                            },
                        );
                    });
                }
            })?;
        let mut failure = None;
        while !self.stop.load(Ordering::SeqCst) {
            if Instant::now() >= next_sample {
                next_sample = self.sample_pressure();
            }
            if Instant::now() >= next_calculus {
                self.evaluate_calculus(
                    &mut calculus,
                    &mut calculus_cache,
                    calculus_epoch,
                    connection_limit,
                    active.load(Ordering::Relaxed),
                );
                next_calculus = Instant::now() + CALCULUS_SAMPLE_INTERVAL;
            }
            if let Some(telemetry) = &self.reads.telemetry
                && Instant::now() >= next_report
            {
                let lag = self.workload_projection_lag(telemetry);
                let projection_fault = self
                    .projection_error
                    .try_lock()
                    .ok()
                    .map(|fault| fault.is_some());
                telemetry.report(&mut self_report, lag, projection_fault);
                next_report = Instant::now() + REPORT_INTERVAL;
            }
            if projector.is_finished()
                && let Ok(mut fault) = self.projection_error.lock()
            {
                fault.get_or_insert_with(|| {
                    "analytical projection stopped; retained canonical records require recovery"
                        .to_string()
                });
            }
            match self.listener.accept() {
                Ok((socket, _)) => {
                    if !preauth.try_admit(socket) {
                        thread::sleep(Duration::from_millis(2));
                    }
                }
                Err(e) if retry_accept(&e) => thread::sleep(Duration::from_millis(5)),
                Err(e) => {
                    failure = Some(e.to_string());
                    break;
                }
            }
        }
        self.stop.store(true, Ordering::SeqCst);
        if let Ok(q) = self.reads.queries.lock() {
            q.cancel.store(true, Ordering::SeqCst)
        }
        preauth.shutdown();
        if let Ok(pool) = Arc::try_unwrap(pool) {
            pool.shutdown();
        }
        if let Some(telemetry) = &self.reads.telemetry {
            telemetry.shutdown();
        }
        match projector.join() {
            Ok(Err(e)) => return Err(e),
            Err(_) => return Err("projection worker panicked".into()),
            _ => (),
        }
        failure.map_or(Ok(()), Err)
    }

    fn sample_pressure(&self) -> Instant {
        let pressure = resources::descriptor_pressure() || resources::process_memory().pressured;
        self.reads.pressure.store(pressure, Ordering::Release);
        Instant::now() + Duration::from_millis(resources::RECEIVER_PRESSURE_SAMPLE_MS)
    }

    fn workload_projection_lag(&self, telemetry: &ServerTelemetry) -> Option<u64> {
        if self.reads.engine.is_some() {
            return None;
        }
        let progress = self.projection.try_lock().ok()?.progress();
        let canonical = self.reads.frontiers.try_read().ok()?;
        canonical
            .iter()
            .filter(|(origin, _)| telemetry.tracks(origin))
            .map(|(origin, through)| {
                through.saturating_sub(progress.frontiers.get(origin).copied().unwrap_or(0))
            })
            .max()
    }
}
fn retry_accept(error: &std::io::Error) -> bool {
    // Existing work can release transient pressure without abandoning custody.
    matches!(
        error.kind(),
        std::io::ErrorKind::WouldBlock
            | std::io::ErrorKind::Interrupted
            | std::io::ErrorKind::ConnectionAborted
    ) || resources::is_resource_error(error)
}
fn retry_projector_pressure(error: &str) -> bool {
    use rustix::io::Errno;
    error == "unable to open database file"
        || [Errno::MFILE, Errno::NFILE, Errno::NOBUFS, Errno::NOMEM]
            .iter()
            .any(|errno| {
                let msg = std::io::Error::from_raw_os_error(errno.raw_os_error()).to_string();
                error.contains(&msg)
            })
}
struct ForegroundActivity<'a> {
    reads: &'a ReadState,
}
impl<'a> ForegroundActivity<'a> {
    fn begin(reads: &'a ReadState) -> Self {
        // Publish activity before its generation change so a sampled ticket is
        // visible even if the caller pauses before it queues for admission.
        reads.canonical_active.fetch_add(1, Ordering::SeqCst);
        reads
            .canonical_activity_generation
            .fetch_add(1, Ordering::SeqCst);
        Self { reads }
    }
}
impl Drop for ForegroundActivity<'_> {
    fn drop(&mut self) {
        // Publish completion before clearing active, so a zero count cannot
        // conceal the matching generation change from the projector sample.
        self.reads
            .canonical_activity_generation
            .fetch_add(1, Ordering::SeqCst);
        self.reads.canonical_active.fetch_sub(1, Ordering::SeqCst);
    }
}

const PROJECTOR_QUIET_PERIOD: Duration = Duration::from_millis(25);

fn projector_foreground_quiet(
    reads: &ReadState,
    quiet_generation: &mut u64,
    quiet_since: &mut Instant,
) -> bool {
    // The matching generation samples bracket one SC count observation. The
    // middle load is the idle check's linearization point.
    let before = reads.canonical_activity_generation.load(Ordering::SeqCst);
    let active = reads.canonical_active.load(Ordering::SeqCst);
    let after = reads.canonical_activity_generation.load(Ordering::SeqCst);
    if before != after || after != *quiet_generation {
        *quiet_generation = after;
        *quiet_since = Instant::now();
        return false;
    }
    active == 0 && quiet_since.elapsed() >= PROJECTOR_QUIET_PERIOD
}

// FIFO admission prevents a hot writer from repeatedly bypassing a waiting
// read. The inner standard mutex retains poisoning after a storage panic.
pub(crate) struct CanonicalGuard<'a> {
    pub(crate) state: std::sync::MutexGuard<'a, Ledger>,
    pub(crate) _admission: FairMutexGuard<'a, ()>,
    // Dropped after both storage guards so projector deferral covers the whole
    // foreground custody transaction and queued admission interval.
    pub(crate) _activity: ForegroundActivity<'a>,
}
impl std::ops::Deref for CanonicalGuard<'_> {
    type Target = Ledger;
    fn deref(&self) -> &Ledger {
        &self.state
    }
}
impl std::ops::DerefMut for CanonicalGuard<'_> {
    fn deref_mut(&mut self) -> &mut Ledger {
        &mut self.state
    }
}
pub(crate) fn canonical_state<'a>(
    ledger: &'a Arc<Mutex<Ledger>>,
    reads: &'a ReadState,
) -> Result<CanonicalGuard<'a>, String> {
    let activity = ForegroundActivity::begin(reads);
    let admission = reads
        .admission
        .try_lock_for(Duration::from_millis(500))
        .ok_or("canonical storage admission deadline")?;
    let state = ledger.lock().map_err(|_| "canonical storage unavailable")?;
    state.require_canonical_connection()?;
    Ok(CanonicalGuard {
        state,
        _admission: admission,
        _activity: activity,
    })
}

pub(crate) fn optional_admission(pressure: bool, active: bool) -> bool {
    let owned = u64::from(active);
    let returned = elastic_lease_return(1, owned, 1, pressure);
    elastic_can_admit(1 - returned, owned)
}

pub(crate) fn reserve(
    reads: &ReadState,
    id: &str,
    lease: &mut Option<QueryGuard>,
) -> Result<Arc<AtomicBool>, String> {
    let mut slot = reads.queries.lock().map_err(|_| "query lock")?;
    if !optional_admission(reads.pressure.load(Ordering::Acquire), slot.active) {
        return Err(if slot.active {
            "query busy".into()
        } else {
            "analytical work deferred by resource pressure".into()
        });
    }
    let cancel = Arc::new(AtomicBool::new(false));
    slot.active = true;
    slot.id = id.to_owned();
    slot.cancel = cancel.clone();
    *lease = Some(QueryGuard(reads.queries.clone()));
    Ok(cancel)
}
pub fn cli() -> Result<(), String> {
    const USAGE: &str = "Usage: fabric-server serve CONFIG\nOptions: -h, --help";
    let args: Vec<_> = std::env::args().skip(1).collect();
    match args
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        ["--help"] | ["-h"] => {
            println!("{USAGE}");
            Ok(())
        }
        ["serve", config] => {
            let server = fabric::config::load::<ServeConfig>(Path::new(config))?.open()?;
            let stop = server.stop_handle();
            let (ready_tx, ready_rx) = std::sync::mpsc::sync_channel::<Result<(), String>>(1);
            thread::Builder::new()
                .name("fabric-server-signal".into())
                .spawn(move || {
                    let rt = match tokio::runtime::Builder::new_current_thread()
                        .enable_io()
                        .build()
                    {
                        Ok(rt) => rt,
                        Err(e) => {
                            let _ = ready_tx.send(Err(format!("signal runtime error: {e}")));
                            return;
                        }
                    };
                    rt.block_on(async move {
                        let mut sigterm = match tokio::signal::unix::signal(
                            tokio::signal::unix::SignalKind::terminate(),
                        ) {
                            Ok(s) => s,
                            Err(e) => {
                                let _ = ready_tx.send(Err(format!("sigterm handler error: {e}")));
                                return;
                            }
                        };
                        let mut sigint = match tokio::signal::unix::signal(
                            tokio::signal::unix::SignalKind::interrupt(),
                        ) {
                            Ok(s) => s,
                            Err(e) => {
                                let _ = ready_tx.send(Err(format!("sigint handler error: {e}")));
                                return;
                            }
                        };
                        let _ = ready_tx.send(Ok(()));
                        tokio::select! {
                            _ = sigterm.recv() => {}
                            _ = sigint.recv() => {}
                        }
                        stop.store(true, Ordering::SeqCst);
                    });
                })
                .map_err(|e| format!("signal thread spawn error: {e}"))?;
            ready_rx
                .recv()
                .map_err(|_| "signal thread exited before registering handlers".to_string())??;
            let resources = resources::receiver_resources(server.max_connections);
            let connection_limit = resources.connection_limit;
            eprintln!("{}", server.scaling_budget().format_log_line());
            println!(
                "{}",
                serde_json::json!({
                    "ready": true,
                    "address": server.address(),
                    "connection_limit": connection_limit,
                    "resources": resources,
                    "scaling_budget": server.scaling_budget(),
                })
            );
            std::io::stdout().flush().map_err(|e| e.to_string())?;
            fabric::spindle::notify_systemd_ready();
            server.serve_with_limit(connection_limit)
        }
        _ => Err(USAGE.into()),
    }
}

#[cfg(test)]
mod scaling_tests {
    use super::*;
    use fabric_core::scaling::{AdvisorySeverity, ScalingIssue, ScalingMeasure};

    fn make_payload_row(sequence: u64, pad_len: usize) -> fabric::canonical::ForwardRecord {
        let mut fields = serde_json::Map::new();
        fields.insert("msg".into(), serde_json::Value::String("x".repeat(pad_len)));
        let raw = serde_json::to_string(&observation::ObservationV3 {
            version: observation::VERSION_V3,
            registry: observation::REGISTRY_V3.into(),
            context: fabric::run::RunContext {
                run_id: "aaaa0000-0000-0000-0000-000000000002".into(),
            },
            identity: observation::Identity {
                producer: "scaling-test".into(),
                generation: "gen-1".into(),
                sequence,
            },
            timestamp_ns: sequence,
            resource: "local".into(),
            data: observation::Data::JsonLog { fields },
        })
        .unwrap();
        fabric::canonical::ForwardRecord {
            source_id: sequence,
            raw,
        }
    }

    #[test]
    fn server_derives_budget_reports_spendable_quota_and_detects_real_ingest_pressure() {
        let scratch = std::env::var_os("TMPDIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/var/tmp"));
        assert!(!scratch.starts_with("/tmp") && !scratch.starts_with("/dev/shm"));
        let root = tempfile::tempdir_in(scratch).unwrap();
        let make_key = |name: &str| {
            let path = root.path().join(name);
            fs::write(&path, format!("scaling-test-credential-{name}")).unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
            path
        };
        let quota_bytes = 1 << 20;
        let server = Server::open(Config {
            listen: "127.0.0.1:0".into(),
            storage: root.path().join("canonical"),
            projection: root.path().join("projection"),
            quota_bytes,
            projection_quota_bytes: 4 << 20,
            reader_credential_file: make_key("reader"),
            nodes: vec![NodeGrant {
                origin: "node-a".into(),
                credential_file: make_key("node-a"),
            }],
            decision_writers: Vec::new(),
            node_quota_bytes: Default::default(),
            engine_endpoint: None,
            engine_auth_token_file: None,
            allow_unauthenticated_loopback_engine: false,
            max_connections: 4,
        })
        .unwrap();

        let budget = server.scaling_budget();
        assert!(budget.effective_memory_bytes > 0);
        assert!(budget.query_pool_bytes >= 32 * 1024 * 1024);
        assert!(budget.sqlite_cache_kib >= 512);
        assert!(budget.format_log_line().contains("scaling-budget"));

        let ledger_stats = server.ledger.lock().unwrap().storage_stats().unwrap();
        assert!(ledger_stats.page_count > 0);
        assert_eq!(ledger_stats.quota_bytes, quota_bytes);
        assert_eq!(
            ledger_stats.spendable_bytes,
            ledger_stats.max_page_count * ledger_stats.page_size
        );
        assert!(ledger_stats.spendable_bytes < quota_bytes);

        let caps = server
            .projection
            .lock()
            .unwrap()
            .query(QueryRequest {
                version: fabric::query::API_VERSION,
                query_id: "scaling-caps".into(),
                authority: Some(server.reads.authority.clone()),
                scope: vec!["node-a".into()],
                snapshot: fabric::query::Snapshot::new(),
                operation: fabric::query::Operation::Capabilities,
                filter: fabric::query::Filter::default(),
                budgets: fabric::query::Budgets::default(),
                cursor: None,
            })
            .unwrap();
        assert_eq!(
            caps.rows[0]["pool_bytes"].as_str(),
            Some(budget.query_pool_bytes.to_string().as_str())
        );

        // Drive real ledger ingest past 80% of spendable_bytes (without overriding sample fields).
        let target_bytes = (ledger_stats.spendable_bytes * 82) / 100;
        let mut seq = 1u64;
        loop {
            let current = server
                .ledger
                .lock()
                .unwrap()
                .storage_stats()
                .unwrap()
                .used_bytes;
            if current >= target_bytes {
                break;
            }
            let record = make_payload_row(seq, 2_048);
            seq += 1;
            let res = server.ledger.lock().unwrap().ingest("node-a", &[record]);
            if res.is_err() {
                break;
            }
            assert!(seq < 500, "unexpectedly failed to fill 1 MiB ledger");
        }
        let filled = server.ledger.lock().unwrap().storage_stats().unwrap();
        assert!(
            filled.used_bytes >= (filled.spendable_bytes * 80) / 100,
            "used={} spendable={}",
            filled.used_bytes,
            filled.spendable_bytes
        );

        let mut cache = scaling::SampleCache::default();
        let sample = server.sample_runtime(&mut cache, 4, 4);
        assert_eq!(sample.canonical_used_bytes, Some(filled.used_bytes));
        assert_eq!(sample.canonical_quota_bytes, filled.spendable_bytes);

        let mut tracker = CalculusTracker::new(budget.clone(), CalculusConfig::default());
        let mut events = tracker.observe(&sample, 0);
        if !events.iter().any(|ev| {
            matches!(
                ev,
                CalculusEvent::Advisory(a)
                    if a.issue == ScalingIssue::CanonicalQuotaExhaustion
            )
        }) {
            events = tracker.observe(&sample, 15);
        }
        assert!(events.iter().any(|ev| matches!(
            ev,
            CalculusEvent::Advisory(a)
                if a.issue == ScalingIssue::CanonicalQuotaExhaustion
                    && a.measure == ScalingMeasure::ExpandQuotaOrEnableRollingTtl
                    && matches!(a.severity, AdvisorySeverity::Warn | AdvisorySeverity::Critical)
        )));
    }
}

#[cfg(test)]
#[path = "receipt_tests.rs"]
mod receipt_tests;

#[cfg(test)]
mod config_example_test {
    #[test]
    fn receiver_example_uses_executable_schema() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../config/server.toml");
        let config: super::Config = fabric::config::load(&path).unwrap();
        assert!(
            config
                .listen
                .parse::<std::net::SocketAddr>()
                .unwrap()
                .ip()
                .is_loopback()
        );
        assert_eq!(config.nodes.len(), 1);
    }
}

#[cfg(test)]
mod serve_config_tests {
    use super::*;
    use fabric_alert::{Direction, Rule};
    fn base() -> serde_json::Value {
        serde_json::json!({"listen":"127.0.0.1:0", "storage":"/data/canonical", "projection":"/data/projection",
            "quota_bytes":16777216, "projection_quota_bytes":4194304, "reader_credential_file":"/data/reader",
            "nodes":[{"origin":"origin", "credential_file":"/data/node"}]})
    }
    fn profile() -> serde_json::Value {
        let provision = alert_journal::Provision {
            version: 1,
            authority: "authority".into(),
            scope: "alerts".into(),
            capacity: 8,
            rule: Rule {
                rule_id: [1; 16],
                instance_id: [2; 16],
                revision: 1,
                profile: [3; 32],
                source: [4; 32],
                direction: Direction::Above,
                trigger: 10,
                recovery: 5,
                firing_hold: 2,
                recovery_hold: 2,
            },
        };
        serde_json::json!({"journal_path":"/data/journal", "provision_id":"journal-1", "provision":provision,
            "readers":[{"principal":"reader-1", "credential_file":"/data/alert-reader"}]})
    }
    #[test]
    fn serve_config_accepts_existing_example_and_strict_optional_profile() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../config/server.toml");
        let common: Config = fabric::config::load(&path).unwrap();
        let serve: ServeConfig = fabric::config::load(&path).unwrap();
        assert_eq!(serve.listen, common.listen);
        assert_eq!(serve.storage, common.storage);
        assert_eq!(serve.max_connections, common.max_connections);
        assert!(serve.alert_inbox.is_none());
        let scratch =
            tempfile::tempdir_in(std::env::var_os("TMPDIR").expect("disk TMPDIR")).unwrap();
        let toml_path = scratch.path().join("server.toml");
        let bytes = |value: u8, count: usize| vec![value.to_string(); count].join(",");
        let document = format!(
            r#"version = 1
listen = "127.0.0.1:0"
storage = "/data/canonical"
projection = "/data/projection"
quota_bytes = 16777216
projection_quota_bytes = 4194304
reader_credential_file = "/data/reader"
[[nodes]]
origin = "origin"
credential_file = "/data/node"
[alert_inbox]
journal_path = "/data/journal"
provision_id = "journal-1"
[alert_inbox.provision]
version = 1
authority = "authority"
scope = "alerts"
capacity = 8
[alert_inbox.provision.rule]
rule_id = [{}]
instance_id = [{}]
revision = 1
profile = [{}]
source = [{}]
direction = "Above"
trigger = 10
recovery = 5
firing_hold = 2
recovery_hold = 2
[[alert_inbox.readers]]
principal = "reader-1"
credential_file = "/data/alert-reader"
"#,
            bytes(1, 16),
            bytes(2, 16),
            bytes(3, 32),
            bytes(4, 32)
        );
        fs::write(&toml_path, document).unwrap();
        let parsed: ServeConfig = fabric::config::load(&toml_path).unwrap();
        assert_eq!(parsed.alert_inbox.unwrap().readers[0].principal, "reader-1");
        let mut input = base();
        assert!(serde_json::from_value::<Config>(input.clone()).is_ok());
        input["alert_inbox"] = profile();
        let serve: ServeConfig = serde_json::from_value(input.clone()).unwrap();
        let profile = serve.alert_inbox.unwrap();
        assert_eq!(profile.provision_id, "journal-1");
        assert_eq!(profile.provision.scope, "alerts");
        assert_eq!(profile.readers[0].principal, "reader-1");
        assert!(serde_json::from_value::<Config>(input.clone()).is_err());
        input["alert_inbox"]["unexpected"] = true.into();
        assert!(serde_json::from_value::<ServeConfig>(input).is_err());
        let mut input = base();
        input["unexpected"] = true.into();
        assert!(serde_json::from_value::<ServeConfig>(input).is_err());
    }
}
