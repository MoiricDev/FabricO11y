//! Receiver configuration schemas, credential loading, and authentication grant table.

use crate::{Server, alert_inbox, alert_journal, handshake};
use fabric::private_fs::{is_private_dir_metadata, is_private_file_metadata};
use fabric::resources;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NodeGrant {
    pub origin: String,
    pub credential_file: PathBuf,
}
/// One operator-provisioned, immutable plan scope owner.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecisionWriterGrant {
    pub writer: String,
    pub scope: String,
    pub origin: String,
    pub producer: String,
    pub credential_file: PathBuf,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub listen: String,
    pub storage: PathBuf,
    pub projection: PathBuf,
    pub quota_bytes: u64,
    pub projection_quota_bytes: u64,
    pub reader_credential_file: PathBuf,
    pub nodes: Vec<NodeGrant>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub decision_writers: Vec<DecisionWriterGrant>,
    /// Optional retained payload limits for dedicated telemetry origins.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub node_quota_bytes: BTreeMap<String, u64>,
    #[serde(default)]
    pub engine_endpoint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub engine_auth_token_file: Option<PathBuf>,
    #[serde(default)]
    pub allow_unauthenticated_loopback_engine: bool,
    #[serde(default = "connections")]
    pub max_connections: usize,
}
// Dedicated CLI deserialization keeps the public `Config` wire shape unchanged.
// Fields are explicit because serde flatten and an inner deny_unknown_fields
// cannot safely be combined with an optional sibling profile.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ServeConfig {
    pub(crate) listen: String,
    pub(crate) storage: PathBuf,
    projection: PathBuf,
    quota_bytes: u64,
    projection_quota_bytes: u64,
    reader_credential_file: PathBuf,
    pub(crate) nodes: Vec<NodeGrant>,
    #[serde(default)]
    decision_writers: Vec<DecisionWriterGrant>,
    #[serde(default)]
    node_quota_bytes: BTreeMap<String, u64>,
    #[serde(default)]
    engine_endpoint: Option<String>,
    #[serde(default)]
    engine_auth_token_file: Option<PathBuf>,
    #[serde(default)]
    allow_unauthenticated_loopback_engine: bool,
    #[serde(default = "connections")]
    pub(crate) max_connections: usize,
    #[serde(default)]
    pub(crate) alert_inbox: Option<ServeAlertInbox>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ServeAlertInbox {
    journal_path: PathBuf,
    pub(crate) provision_id: String,
    pub(crate) provision: alert_journal::Provision,
    pub(crate) readers: Vec<ServeAlertReader>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ServeAlertReader {
    pub(crate) principal: String,
    credential_file: PathBuf,
}
impl ServeConfig {
    pub(crate) fn open(self) -> Result<Server, String> {
        let config = Config {
            listen: self.listen,
            storage: self.storage,
            projection: self.projection,
            quota_bytes: self.quota_bytes,
            projection_quota_bytes: self.projection_quota_bytes,
            reader_credential_file: self.reader_credential_file,
            nodes: self.nodes,
            decision_writers: self.decision_writers,
            node_quota_bytes: self.node_quota_bytes,
            engine_endpoint: self.engine_endpoint,
            engine_auth_token_file: self.engine_auth_token_file,
            allow_unauthenticated_loopback_engine: self.allow_unauthenticated_loopback_engine,
            max_connections: self.max_connections,
        };
        let Some(inbox) = self.alert_inbox else {
            return Server::open(config);
        };
        let address: SocketAddr = config
            .listen
            .parse()
            .map_err(|_| "invalid listen address")?;
        if !address.ip().is_loopback() {
            return Err("alert inbox requires loopback listen".into());
        }
        // An inbox serves an already provisioned journal, not an implicit empty one.
        // AlertJournal::open_existing repeats identity, private-directory and disk checks.
        let metadata =
            fs::symlink_metadata(&inbox.journal_path).map_err(|_| "alert journal unavailable")?;
        if !is_private_dir_metadata(&metadata, rustix::process::geteuid().as_raw()) {
            return Err("alert journal unavailable".into());
        }
        let database = fs::symlink_metadata(inbox.journal_path.join("alert.sqlite"))
            .map_err(|_| "alert journal unavailable")?;
        if !is_private_file_metadata(&database, rustix::process::geteuid().as_raw()) {
            return Err("alert journal unavailable".into());
        }
        let journal =
            alert_journal::AlertJournal::open_existing(&inbox.journal_path, inbox.provision)
                .map_err(|_| "alert journal unavailable")?;
        let grants = inbox
            .readers
            .into_iter()
            .map(|reader| alert_inbox::AlertReaderGrant {
                principal: reader.principal,
                provision_id: inbox.provision_id.clone(),
                credential_file: reader.credential_file,
            })
            .collect();
        Server::open_with_alert_inbox(
            config,
            alert_inbox::AlertInboxConfig {
                provision_id: inbox.provision_id,
                journal: Arc::new(Mutex::new(journal)),
                grants,
            },
        )
    }
}
fn connections() -> usize {
    resources::DEFAULT_RECEIVER_CONNECTIONS
}
pub(crate) fn secret(path: &Path) -> Result<String, String> {
    use rustix::fs::{Mode, OFlags};
    use std::io::Read;
    let fd = rustix::fs::open(
        path,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(|e| format!("failed opening credential {}: {e}", path.display()))?;
    let mut file = fs::File::from(fd);
    let m = file.metadata().map_err(|e| e.to_string())?;
    if !is_private_file_metadata(&m, rustix::process::geteuid().as_raw()) || m.len() > 256 {
        return Err("credential must be a private owned regular file <=256 bytes".into());
    }
    let mut s = String::new();
    (&mut file)
        .take(257)
        .read_to_string(&mut s)
        .map_err(|e| e.to_string())?;
    let s = s.trim().to_owned();
    if s.len() < 16 || s.len() > 256 || !s.bytes().all(|b| b.is_ascii_graphic()) {
        return Err("invalid credential format".into());
    }
    Ok(s)
}
pub(crate) fn matches(a: &str, b: &str) -> bool {
    let a = Sha256::digest(a.as_bytes());
    let b = Sha256::digest(b.as_bytes());
    a.iter().zip(b).fold(0u8, |x, (a, b)| x | (a ^ b)) == 0
}
pub(crate) struct Auth {
    pub(crate) reader: String,
    pub(crate) nodes: BTreeMap<String, String>,
    pub(crate) writers: BTreeMap<String, String>,
    pub(crate) writer_bindings: BTreeMap<String, handshake::WriterBinding>,
    pub(crate) alerts: BTreeMap<String, (String, String)>,
    pub(crate) issuers: BTreeMap<String, (String, fabric_evidence::issuer::Binding)>,
}
