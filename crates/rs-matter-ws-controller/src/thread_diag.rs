//! Thread diagnostics (`ThreadDiagnosticsService`, `BorderRouterRegistry`) and `NetworkTopologyService`.
//!
//! OTBR REST probes go through one [`OutboundHttpClient`] per [`ThreadDiagnosticsService`], built
//! by the outbound HTTP client factory ([`crate::http_client`]) when the service is constructed and
//! reused for every probe, with a timeout on each request.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rs_matter_controller::discovery::ThreadBorderRouter;
use rs_matter_controller::topology::{
    FabricTopologySnapshot, ThreadLinkKind, ThreadRoutingRole as ControllerThreadRoutingRole,
};
use sha2::{Digest, Sha256};
use tokio::sync::{Semaphore, broadcast};
use tokio::task::JoinHandle;

use crate::http_client::{OutboundHttpClient, OutboundHttpClientError, build_outbound_http_client};
use crate::services::{
    AttributesData, BoxServiceFuture, NodeAttributeReader, NodeProcessor, NodeProcessorSnapshot,
    NodeProcessorTask, TIME_SYNC_STARTUP_BASE_DELAY, is_long_idle_time_device, json_as_u64,
};

/// Maximum entries retained in [`BorderRouterRegistry`] (`256`).
pub const REGISTRY_MAX_ENTRIES: usize = 256;
/// Maximum pending mDNS instance observers (`512`).
pub const INSTANCE_OBSERVER_CAP: usize = 512;
/// Stale retention window (`24 hours`) before source-less Border Router entries are pruned.
pub const STALE_RETENTION: Duration = Duration::from_secs(24 * 3600);

/// Default cache TTL for completed Thread diagnostics batches (`1 hour` = `3_600_000` ms).
pub const DEFAULT_TTL_MS: u64 = 3_600_000;
/// Default multicast diagnostic collection window (`20 seconds` = `20_000` ms).
pub const DEFAULT_WINDOW_MS: u64 = 20_000;
/// Default first-batch resolution delay (`5 seconds` = `5_000` ms).
pub const DEFAULT_FIRST_BATCH_MS: u64 = 5_000;
/// Default trailing debounce for streaming diagnostic updates (`5 seconds` = `5_000` ms).
pub const DEFAULT_DEBOUNCE_MS: u64 = 5_000;
/// Default OTBR REST probe TCP port (`8081`). This is the only definition: the Matter Server's
/// `--thread-rest-probe-port` / `THREAD_REST_PROBE_PORT` default and the default of
/// [`WebSocketControllerConfig`](crate::handler::WebSocketControllerConfig) name this constant.
pub const DEFAULT_REST_PROBE_PORT: u16 = 8081;
/// Default OTBR REST probe timeout (`3 seconds` = `3_000` ms).
pub const DEFAULT_REST_PROBE_TIMEOUT_MS: u64 = 3_000;

/// Initial delay for [`ThreadDetailsPoller`] (`6 minutes` = `2 * TIME_SYNC_STARTUP_BASE_DELAY`).
pub const THREAD_DETAILS_INITIAL_DELAY: Duration =
    Duration::from_secs(2 * TIME_SYNC_STARTUP_BASE_DELAY.as_secs());
/// Poll interval for [`ThreadDetailsPoller`] (`24 hours`).
pub const THREAD_DETAILS_POLL_INTERVAL: Duration = Duration::from_secs(86_400);

/// Attribute paths polled by [`ThreadDetailsPoller`] on online Thread nodes.
pub const THREAD_TOPOLOGY_ATTRIBUTE_PATHS: [&str; 9] = [
    "0/53/0", "0/53/1", "0/53/2", "0/53/3", "0/53/4", "0/53/7", "0/53/8", "0/53/64", "0/51/0",
];

/// Clusters whose attribute changes schedule a [`NetworkTopologyService`] rebuild (`49`, `51`, `53`, `54`).
pub const TOPOLOGY_CLUSTERS: [u32; 4] = [49, 51, 53, 54];

/// Thread attribute paths refreshed on `get_network_topology { refresh: true }`.
pub const THREAD_REFRESH_PATHS: [&str; 7] = [
    "0/53/7", "0/53/8", "0/51/0", "0/53/64", "0/53/1", "0/53/2", "0/53/4",
];

/// Wi-Fi attribute paths refreshed on `get_network_topology { refresh: true }`.
pub const WIFI_REFRESH_PATHS: [&str; 4] = ["0/54/0", "0/54/3", "0/54/4", "0/49/1"];

/// Default trailing debounce for [`NetworkTopologyService`] graph rebuilds (`2 seconds`).
pub const DEFAULT_TOPOLOGY_DEBOUNCE_MS: u64 = 2_000;
/// Default periodic rebuild interval for [`NetworkTopologyService`] (`60 seconds`).
pub const DEFAULT_TOPOLOGY_PERIODIC_MS: u64 = 60_000;
/// Default overall deadline for [`NetworkTopologyService::refresh`] (`30 seconds`).
pub const DEFAULT_REFRESH_TIMEOUT_MS: u64 = 30_000;
/// Default max concurrent per-node reads during [`NetworkTopologyService::refresh`] (`4`).
pub const DEFAULT_REFRESH_CONCURRENCY: usize = 4;

/// Errors raised by Thread diagnostics, OTBR REST probing, and topology services.
#[derive(Debug, thiserror::Error)]
pub enum ThreadDiagError {
    /// Invalid hexadecimal string (such as `extPanId`).
    #[error("invalid hex value for {field}: {value}")]
    InvalidHex { field: String, value: String },
    /// OTBR REST endpoint unreachable or timed out.
    #[error("OTBR REST unreachable: {0}")]
    RestUnreachable(String),
    /// OTBR REST protocol or schema mismatch.
    #[error("OTBR REST protocol error: {0}")]
    RestProtocol(String),
    /// MeshCoP Commissioner petition rejected.
    #[error("MeshCoP commissioner petition rejected: {0}")]
    PetitionRejected(String),
    /// MeshCoP DTLS handshake failed.
    #[error("MeshCoP DTLS handshake failed: {0}")]
    DtlsFailed(String),
    /// Diagnostic query timed out.
    #[error("Thread diagnostic query timed out: {0}")]
    Timeout(String),
    /// OTBR REST probes cannot run because the outbound HTTP client factory failed when the
    /// [`ThreadDiagnosticsService`] was constructed. Every probe that needs HTTP returns it.
    #[error("OTBR REST probes unavailable: {0}")]
    HttpClientUnavailable(#[from] OutboundHttpClientError),
}

fn current_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|d| u64::try_from(d.as_millis()).ok())
        .unwrap_or(0)
}

/// Discovery source contributing to a [`BorderRouterEntry`].
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "lowercase")]
pub enum BorderRouterSource {
    Meshcop,
    Trel,
}

/// Discovered Thread Border Router record combining `_meshcop._udp.local` and `_trel._udp.local`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct BorderRouterEntry {
    /// 16-char uppercase hex of the 64-bit Thread MAC (`xa`). Primary key.
    #[serde(rename = "extAddressHex", alias = "ext_address_hex")]
    pub ext_address_hex: String,
    /// 16-char uppercase hex of the Extended PAN ID (`xp`), when known.
    #[serde(
        rename = "extendedPanIdHex",
        alias = "extended_pan_id_hex",
        skip_serializing_if = "Option::is_none"
    )]
    pub extended_pan_id_hex: Option<String>,
    /// Friendly Thread network name (`_meshcop` TXT `"nn"`).
    #[serde(
        rename = "networkName",
        alias = "network_name",
        skip_serializing_if = "Option::is_none"
    )]
    pub network_name: Option<String>,
    /// Vendor name (`_meshcop` TXT `"vn"`).
    #[serde(
        rename = "vendorName",
        alias = "vendor_name",
        skip_serializing_if = "Option::is_none"
    )]
    pub vendor_name: Option<String>,
    /// Model name (`_meshcop` TXT `"mn"`).
    #[serde(
        rename = "modelName",
        alias = "model_name",
        skip_serializing_if = "Option::is_none"
    )]
    pub model_name: Option<String>,
    /// mDNS hostname from the SRV target (e.g. `"otbr.local."`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hostname: Option<String>,
    /// Sorted IPv4 + IPv6 addresses (`IPv4 -> IPv6 GUA -> ULA -> link-local`).
    pub addresses: Vec<String>,
    /// Service port from `_meshcop._udp` SRV record.
    #[serde(
        rename = "meshcopPort",
        alias = "meshcop_port",
        skip_serializing_if = "Option::is_none"
    )]
    pub meshcop_port: Option<u16>,
    /// Service port from `_trel._udp` SRV record.
    #[serde(
        rename = "trelPort",
        alias = "trel_port",
        skip_serializing_if = "Option::is_none"
    )]
    pub trel_port: Option<u16>,
    /// Thread version (`_meshcop` TXT `"tv"`).
    #[serde(
        rename = "threadVersion",
        alias = "thread_version",
        skip_serializing_if = "Option::is_none"
    )]
    pub thread_version: Option<String>,
    /// Software/firmware version (`_meshcop` TXT `"sv"`).
    #[serde(
        rename = "swVersion",
        alias = "sw_version",
        skip_serializing_if = "Option::is_none"
    )]
    pub sw_version: Option<String>,
    /// MeshCoP TXT record format version (`_meshcop` TXT `"rv"`).
    #[serde(
        rename = "recordVersion",
        alias = "record_version",
        skip_serializing_if = "Option::is_none"
    )]
    pub record_version: Option<String>,
    /// Border Agent ID hex (`_meshcop` TXT `"ai"` preferred over `"dd"`).
    #[serde(
        rename = "borderAgentIdHex",
        alias = "border_agent_id_hex",
        skip_serializing_if = "Option::is_none"
    )]
    pub border_agent_id_hex: Option<String>,
    /// Raw 4-byte state bitmap as 8-char uppercase hex (`_meshcop` TXT `"sb"`).
    #[serde(
        rename = "stateBitmapHex",
        alias = "state_bitmap_hex",
        skip_serializing_if = "Option::is_none"
    )]
    pub state_bitmap_hex: Option<String>,
    /// Active timestamp as 16-char uppercase hex (`_meshcop` TXT `"at"`).
    #[serde(
        rename = "activeTimestampHex",
        alias = "active_timestamp_hex",
        skip_serializing_if = "Option::is_none"
    )]
    pub active_timestamp_hex: Option<String>,
    /// Partition ID as 8-char uppercase hex (`_meshcop` TXT `"pt"`).
    #[serde(
        rename = "partitionIdHex",
        alias = "partition_id_hex",
        skip_serializing_if = "Option::is_none"
    )]
    pub partition_id_hex: Option<String>,
    /// Thread domain name (`_meshcop` TXT `"dn"`).
    #[serde(
        rename = "domainName",
        alias = "domain_name",
        skip_serializing_if = "Option::is_none"
    )]
    pub domain_name: Option<String>,
    /// Contributing mDNS discovery sources (`"meshcop"`, `"trel"`).
    pub sources: Vec<BorderRouterSource>,
    /// Epoch milliseconds of the most recent record install or update.
    #[serde(rename = "lastSeen", alias = "last_seen")]
    pub last_seen: u64,
}

/// Lifecycle event emitted by [`BorderRouterRegistry`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BorderRouterRegistryEvent {
    Added(BorderRouterEntry),
    Updated(BorderRouterEntry),
    Removed(BorderRouterEntry),
}

/// Raw mDNS advertisement input for [`BorderRouterRegistry::upsert_advertisement`].
#[derive(Debug, Clone, Default)]
pub struct BorderRouterMdnsAdvertisement {
    pub instance_name: String,
    pub source: Option<BorderRouterSource>,
    pub srv_target: Option<String>,
    pub srv_port: Option<u16>,
    pub addresses: Vec<String>,
    pub txt: BTreeMap<String, Vec<u8>>,
}

/// Extract a 16-char uppercase hex EUI-64 from a `_trel._udp` instance name per Thread Spec 11.4.2.
#[must_use]
pub fn derive_xa_from_trel_instance(qname: &str) -> Option<String> {
    let label = qname.split('.').next().unwrap_or(qname);
    if label.len() == 16 && label.bytes().all(|b| b.is_ascii_hexdigit()) {
        Some(label.to_ascii_uppercase())
    } else {
        None
    }
}

/// Decode a TXT record value (either raw bytes of `expected_byte_len` or an ASCII hex string of
/// `2 * expected_byte_len`) into an uppercase hex string.
#[must_use]
pub fn raw_or_ascii_hex(bytes: &[u8], expected_byte_len: Option<usize>) -> Option<String> {
    if bytes.is_empty() {
        return None;
    }
    if let Some(expected) = expected_byte_len {
        if bytes.len() == expected {
            return Some(hex::encode_upper(bytes));
        }
        if bytes.len() == expected * 2 && bytes.iter().all(u8::is_ascii_hexdigit) {
            let s = std::str::from_utf8(bytes).ok()?;
            return Some(s.to_ascii_uppercase());
        }
        return None;
    }
    if bytes.len().is_multiple_of(2)
        && bytes.iter().all(u8::is_ascii_hexdigit)
        && let Ok(s) = std::str::from_utf8(bytes)
    {
        return Some(s.to_ascii_uppercase());
    }
    Some(hex::encode_upper(bytes))
}

fn txt_utf8(txt: &BTreeMap<String, Vec<u8>>, key: &str) -> Option<String> {
    let bytes = txt.get(key)?;
    let s = std::str::from_utf8(bytes).ok()?.trim();
    if s.is_empty() {
        None
    } else {
        Some(s.to_string())
    }
}

/// Sort Border Router IP addresses: IPv4 first (sorted), then IPv6 GUA (`2xxx`/`3xxx`),
/// then IPv6 ULA (`fc`/`fd`), then IPv6 link-local (`fe80:`), then other IPv6.
#[must_use]
pub fn sort_border_router_addresses(addresses: &[String]) -> Vec<String> {
    let mut seen = BTreeSet::new();
    let mut ipv4 = Vec::new();
    let mut ipv6 = Vec::new();

    for addr in addresses {
        let trimmed = addr.trim();
        if trimmed.is_empty() || !seen.insert(trimmed.to_string()) {
            continue;
        }
        if trimmed.contains(':') {
            ipv6.push(trimmed.to_string());
        } else {
            ipv4.push(trimmed.to_string());
        }
    }

    let categorize_ipv6 = |a: &str| -> u8 {
        let lower = a.to_ascii_lowercase();
        if lower.starts_with("fe80:") {
            2
        } else if lower.starts_with("fc") || lower.starts_with("fd") {
            1
        } else if lower.starts_with('2') || lower.starts_with('3') {
            0
        } else {
            3
        }
    };

    ipv4.sort();
    ipv6.sort_by(|a, b| {
        let ca = categorize_ipv6(a);
        let cb = categorize_ipv6(b);
        ca.cmp(&cb).then_with(|| a.cmp(b))
    });

    ipv4.extend(ipv6);
    ipv4
}

/// Return `true` if `addr` is an IPv6 link-local address (`fe80::/10`).
#[must_use]
pub fn is_link_local_address(addr: &str) -> bool {
    let lower = addr.trim().trim_start_matches('[').to_ascii_lowercase();
    lower.starts_with("fe8")
        || lower.starts_with("fe9")
        || lower.starts_with("fea")
        || lower.starts_with("feb")
}

/// Return `true` if `br` has at least one non-link-local address.
#[must_use]
pub fn has_dialable_address(br: &BorderRouterEntry) -> bool {
    br.addresses.iter().any(|addr| !is_link_local_address(addr))
}

/// Compute the ranking score for a [`BorderRouterEntry`]:
/// - `_meshcop` TXT `sb` bit 7 (`BBR Active`) + bit 8 (`BBR Is Primary`) -> `+4`
/// - `_meshcop` TXT `sb` bit 7 (`BBR Active`) only -> `+2`
/// - Neither -> `0`
/// - Has at least one link-local (`fe80::/10`) address -> `+1`
#[must_use]
pub fn border_router_score(br: &BorderRouterEntry) -> u32 {
    let mut score = 0u32;
    if let Some(sb_hex) = &br.state_bitmap_hex
        && let Ok(sb) = u32::from_str_radix(sb_hex, 16)
    {
        let bbr_active = (sb & (1 << 7)) != 0;
        let bbr_primary = (sb & (1 << 8)) != 0;
        if bbr_active && bbr_primary {
            score += 4;
        } else if bbr_active {
            score += 2;
        }
    }
    if br.addresses.iter().any(|a| is_link_local_address(a)) {
        score += 1;
    }
    score
}

/// Filter to dialable Border Routers and sort by descending [`border_router_score`] and
/// ascending `ext_address_hex` tie-breaker.
#[must_use]
pub fn rank_border_routers(candidates: &[BorderRouterEntry]) -> Vec<BorderRouterEntry> {
    let mut dialable: Vec<BorderRouterEntry> = candidates
        .iter()
        .filter(|br| has_dialable_address(br))
        .cloned()
        .collect();
    dialable.sort_by(|a, b| {
        let sa = border_router_score(a);
        let sb = border_router_score(b);
        sb.cmp(&sa)
            .then_with(|| a.ext_address_hex.cmp(&b.ext_address_hex))
    });
    dialable
}

/// Registry combining `_meshcop._udp.local` and `_trel._udp.local` mDNS Border Router records
/// (capped at `REGISTRY_MAX_ENTRIES = 256` with `STALE_RETENTION = 24 hours`).
#[derive(Clone)]
pub struct BorderRouterRegistry {
    entries: Arc<Mutex<BTreeMap<String, BorderRouterEntry>>>,
    event_tx: broadcast::Sender<BorderRouterRegistryEvent>,
    clock_ms: Arc<dyn Fn() -> u64 + Send + Sync>,
}

impl std::fmt::Debug for BorderRouterRegistry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let count = self.entries.lock().unwrap_or_else(|e| e.into_inner()).len();
        f.debug_struct("BorderRouterRegistry")
            .field("entry_count", &count)
            .finish()
    }
}

impl Default for BorderRouterRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl BorderRouterRegistry {
    /// Create a new [`BorderRouterRegistry`].
    #[must_use]
    pub fn new() -> Self {
        Self::with_clock(Arc::new(current_epoch_ms))
    }

    /// Create a [`BorderRouterRegistry`] with an injectable millisecond clock.
    #[must_use]
    pub fn with_clock(clock_ms: Arc<dyn Fn() -> u64 + Send + Sync>) -> Self {
        let (event_tx, _) = broadcast::channel(128);
        Self {
            entries: Arc::new(Mutex::new(BTreeMap::new())),
            event_tx,
            clock_ms,
        }
    }

    /// Subscribe to [`BorderRouterRegistryEvent`] notifications (`Added`, `Updated`, `Removed`).
    #[must_use]
    pub fn subscribe(&self) -> broadcast::Receiver<BorderRouterRegistryEvent> {
        self.event_tx.subscribe()
    }

    /// Prune expired stale entries (`sources.is_empty()` and older than `STALE_RETENTION`) and
    /// return all current [`BorderRouterEntry`] snapshots.
    #[must_use]
    pub fn list(&self) -> Vec<BorderRouterEntry> {
        self.prune_expired();
        let guard = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        guard.values().cloned().collect()
    }

    /// Look up a [`BorderRouterEntry`] by 16-char hex `ext_address_hex` (case-insensitive).
    #[must_use]
    pub fn get(&self, ext_address_hex: &str) -> Option<BorderRouterEntry> {
        self.prune_expired();
        let key = ext_address_hex.trim().to_ascii_uppercase();
        let guard = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        guard.get(&key).cloned()
    }

    /// Clear all entries from the registry.
    pub fn clear(&self) {
        self.entries
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
    }

    /// Mark a discovery source (`Meshcop` or `Trel`) as no longer active for `ext_address_hex`.
    /// When `sources` becomes empty, the entry becomes eligible for pruning after `STALE_RETENTION`.
    pub fn remove_source(&self, ext_address_hex: &str, source: BorderRouterSource) {
        let key = ext_address_hex.trim().to_ascii_uppercase();
        let mut guard = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = guard.get_mut(&key) {
            entry.sources.retain(|&s| s != source);
        }
    }

    /// Remove `ext_address_hex` immediately and emit [`BorderRouterRegistryEvent::Removed`].
    pub fn remove(&self, ext_address_hex: &str) -> Option<BorderRouterEntry> {
        let key = ext_address_hex.trim().to_ascii_uppercase();
        let removed = self
            .entries
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&key);
        if let Some(ref entry) = removed {
            self.event_tx
                .send(BorderRouterRegistryEvent::Removed(entry.clone()))
                .ok();
        }
        removed
    }

    /// Ingest a [`ThreadBorderRouter`] discovered by `rs-matter-controller` (`_meshcop._udp`).
    pub fn upsert_controller_border_router(
        &self,
        br: &ThreadBorderRouter,
    ) -> Option<BorderRouterEntry> {
        let xa_bytes = br.extended_address?;
        let mut txt = BTreeMap::new();
        txt.insert("xa".to_string(), xa_bytes.to_vec());
        txt.insert("xp".to_string(), br.extended_pan_id.to_vec());
        if let Some(ref nn) = br.network_name {
            txt.insert("nn".to_string(), nn.as_bytes().to_vec());
        }
        if let Some(ref tv) = br.thread_version {
            txt.insert("tv".to_string(), tv.as_bytes().to_vec());
        }
        if let Some(sb) = br.state_bitmap {
            txt.insert("sb".to_string(), sb.0.to_be_bytes().to_vec());
        }
        if let Some(at) = br.active_timestamp {
            txt.insert("at".to_string(), at.to_be_bytes().to_vec());
        }
        if let Some(pt) = br.partition_id {
            txt.insert("pt".to_string(), pt.to_be_bytes().to_vec());
        }
        if let Some(ref dn) = br.domain_name {
            txt.insert("dn".to_string(), dn.as_bytes().to_vec());
        }
        if let Some(id) = br.border_agent_id {
            txt.insert("ai".to_string(), id.to_vec());
        }
        let srv_port = br.addresses.first().map(std::net::SocketAddr::port);
        let addresses: Vec<String> = br.addresses.iter().map(|sa| sa.ip().to_string()).collect();

        self.upsert_advertisement(BorderRouterMdnsAdvertisement {
            instance_name: br.instance_name.clone(),
            source: Some(BorderRouterSource::Meshcop),
            srv_target: None,
            srv_port,
            addresses,
            txt,
        })
    }

    /// Ingest a `_meshcop._udp` or `_trel._udp` mDNS advertisement, merging by 16-char uppercase `xa`.
    pub fn upsert_advertisement(
        &self,
        ad: BorderRouterMdnsAdvertisement,
    ) -> Option<BorderRouterEntry> {
        self.prune_expired();

        let source = match ad.source {
            Some(s) => s,
            None => {
                let lower = ad.instance_name.to_ascii_lowercase();
                if lower.ends_with("._trel._udp.local") || lower.ends_with("._trel._udp.local.") {
                    BorderRouterSource::Trel
                } else {
                    BorderRouterSource::Meshcop
                }
            }
        };

        let mut xa_key = ad
            .txt
            .get("xa")
            .and_then(|raw| raw_or_ascii_hex(raw, Some(8)));
        if xa_key.is_none() && source == BorderRouterSource::Trel {
            xa_key = derive_xa_from_trel_instance(&ad.instance_name);
        }
        let xa_key = xa_key?;

        let xp = ad
            .txt
            .get("xp")
            .and_then(|raw| raw_or_ascii_hex(raw, Some(8)));
        let sorted_addrs = sort_border_router_addresses(&ad.addresses);
        let now_ms = (self.clock_ms)();

        let mut evicted_event: Option<BorderRouterEntry> = None;
        let result_event: BorderRouterRegistryEvent;
        let snapshot: BorderRouterEntry;

        {
            let mut guard = self.entries.lock().unwrap_or_else(|e| e.into_inner());
            let is_new = !guard.contains_key(&xa_key);
            if is_new && guard.len() >= REGISTRY_MAX_ENTRIES {
                evicted_event = Self::evict_oldest_locked(&mut guard);
            }

            let entry = guard
                .entry(xa_key.clone())
                .or_insert_with(|| BorderRouterEntry {
                    ext_address_hex: xa_key.clone(),
                    extended_pan_id_hex: None,
                    network_name: None,
                    vendor_name: None,
                    model_name: None,
                    hostname: None,
                    addresses: Vec::new(),
                    meshcop_port: None,
                    trel_port: None,
                    thread_version: None,
                    sw_version: None,
                    record_version: None,
                    border_agent_id_hex: None,
                    state_bitmap_hex: None,
                    active_timestamp_hex: None,
                    partition_id_hex: None,
                    domain_name: None,
                    sources: Vec::new(),
                    last_seen: now_ms,
                });

            let meshcop_wins = source == BorderRouterSource::Meshcop;
            let meshcop_already_contributed = entry.sources.contains(&BorderRouterSource::Meshcop);
            let can_overwrite = meshcop_wins || !meshcop_already_contributed;

            if let Some(xp_val) = xp
                && can_overwrite
            {
                entry.extended_pan_id_hex = Some(xp_val);
            }
            if let Some(target) = ad.srv_target
                && !target.trim().is_empty()
                && can_overwrite
            {
                entry.hostname = Some(target);
            }
            if !sorted_addrs.is_empty() && can_overwrite {
                entry.addresses = sorted_addrs;
            }

            match source {
                BorderRouterSource::Meshcop => {
                    if let Some(port) = ad.srv_port {
                        entry.meshcop_port = Some(port);
                    }
                    if let Some(nn) = txt_utf8(&ad.txt, "nn") {
                        entry.network_name = Some(nn);
                    }
                    if let Some(vn) = txt_utf8(&ad.txt, "vn") {
                        entry.vendor_name = Some(vn);
                    }
                    if let Some(mn) = txt_utf8(&ad.txt, "mn") {
                        entry.model_name = Some(mn);
                    }
                    if let Some(tv) = txt_utf8(&ad.txt, "tv") {
                        entry.thread_version = Some(tv);
                    }
                    if let Some(sv) = txt_utf8(&ad.txt, "sv") {
                        entry.sw_version = Some(sv);
                    }
                    if let Some(rv) = txt_utf8(&ad.txt, "rv") {
                        entry.record_version = Some(rv);
                    }
                    let ai_hex = ad.txt.get("ai").and_then(|raw| raw_or_ascii_hex(raw, None));
                    let dd_hex = ad.txt.get("dd").and_then(|raw| raw_or_ascii_hex(raw, None));
                    if let Some(ba_id) = ai_hex.or(dd_hex) {
                        entry.border_agent_id_hex = Some(ba_id);
                    }
                    if let Some(sb) = ad
                        .txt
                        .get("sb")
                        .and_then(|raw| raw_or_ascii_hex(raw, Some(4)))
                    {
                        entry.state_bitmap_hex = Some(sb);
                    }
                    if let Some(at) = ad
                        .txt
                        .get("at")
                        .and_then(|raw| raw_or_ascii_hex(raw, Some(8)))
                    {
                        entry.active_timestamp_hex = Some(at);
                    }
                    if let Some(pt) = ad
                        .txt
                        .get("pt")
                        .and_then(|raw| raw_or_ascii_hex(raw, Some(4)))
                    {
                        entry.partition_id_hex = Some(pt);
                    }
                    if let Some(dn) = txt_utf8(&ad.txt, "dn") {
                        entry.domain_name = Some(dn);
                    }
                }
                BorderRouterSource::Trel => {
                    if let Some(port) = ad.srv_port {
                        entry.trel_port = Some(port);
                    }
                }
            }

            if !entry.sources.contains(&source) {
                if source == BorderRouterSource::Meshcop {
                    entry.sources.insert(0, source);
                } else {
                    entry.sources.push(source);
                }
            }
            entry.last_seen = now_ms;
            snapshot = entry.clone();
            result_event = if is_new {
                BorderRouterRegistryEvent::Added(snapshot.clone())
            } else {
                BorderRouterRegistryEvent::Updated(snapshot.clone())
            };
        }

        if let Some(evicted) = evicted_event {
            self.event_tx
                .send(BorderRouterRegistryEvent::Removed(evicted))
                .ok();
        }
        self.event_tx.send(result_event).ok();
        Some(snapshot)
    }

    fn prune_expired(&self) {
        let now_ms = (self.clock_ms)();
        let retention_ms = u64::try_from(STALE_RETENTION.as_millis()).unwrap_or(86_400_000);
        let cutoff = now_ms.saturating_sub(retention_ms);
        let mut pruned = Vec::new();
        {
            let mut guard = self.entries.lock().unwrap_or_else(|e| e.into_inner());
            let keys: Vec<String> = guard
                .iter()
                .filter(|(_, e)| e.sources.is_empty() && e.last_seen < cutoff)
                .map(|(k, _)| k.clone())
                .collect();
            for key in keys {
                if let Some(entry) = guard.remove(&key) {
                    pruned.push(entry);
                }
            }
        }
        for entry in pruned {
            self.event_tx
                .send(BorderRouterRegistryEvent::Removed(entry))
                .ok();
        }
    }

    fn evict_oldest_locked(
        guard: &mut BTreeMap<String, BorderRouterEntry>,
    ) -> Option<BorderRouterEntry> {
        let mut oldest_stale: Option<(String, u64)> = None;
        let mut oldest_live: Option<(String, u64)> = None;
        for (k, entry) in guard.iter() {
            if entry.sources.is_empty() {
                if oldest_stale
                    .as_ref()
                    .is_none_or(|(_, ts)| entry.last_seen < *ts)
                {
                    oldest_stale = Some((k.clone(), entry.last_seen));
                }
            } else if oldest_live
                .as_ref()
                .is_none_or(|(_, ts)| entry.last_seen < *ts)
            {
                oldest_live = Some((k.clone(), entry.last_seen));
            }
        }
        let target_key = oldest_stale
            .map(|(k, _)| k)
            .or_else(|| oldest_live.map(|(k, _)| k))?;
        guard.remove(&target_key)
    }
}

/// OTBR REST JSON key casing format (`"camel"` on post-2024 OTBR, `"pascal"` on legacy OTBR).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OtbrKeyFormat {
    Camel,
    Pascal,
}

/// OTBR REST diagnostics API flavor (`"collection"`, `"legacy"`, or `"none"`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OtbrDiagnosticsApi {
    Collection,
    Legacy,
    None,
}

impl OtbrDiagnosticsApi {
    /// OTBR REST path serving this diagnostics flavor (`/api/diagnostics` or `/diagnostics`), or
    /// `None` for [`OtbrDiagnosticsApi::None`].
    #[must_use]
    pub const fn path(self) -> Option<&'static str> {
        match self {
            Self::Collection => Some("/api/diagnostics"),
            Self::Legacy => Some("/diagnostics"),
            Self::None => None,
        }
    }
}

/// Probed OTBR REST capability for a Border Router address.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct OtbrRestCapability {
    #[serde(rename = "baseUrl", alias = "base_url")]
    pub base_url: String,
    #[serde(rename = "keyFormat", alias = "key_format")]
    pub key_format: OtbrKeyFormat,
    #[serde(rename = "probedAt", alias = "probed_at")]
    pub probed_at: u64,
    #[serde(rename = "networkName", alias = "network_name")]
    pub network_name: String,
    #[serde(rename = "extPanId", alias = "ext_pan_id")]
    pub ext_pan_id: [u8; 8],
    #[serde(rename = "diagnosticsApi", alias = "diagnostics_api")]
    pub diagnostics_api: OtbrDiagnosticsApi,
}

/// Detect whether an OTBR REST JSON object uses PascalCase (`"pascal"`) or camelCase (`"camel"`) keys.
#[must_use]
pub fn detect_otbr_key_format(
    obj: &serde_json::Map<String, serde_json::Value>,
) -> Option<OtbrKeyFormat> {
    let mut saw_key = false;
    for key in obj.keys() {
        let Some(first) = key.bytes().next() else {
            continue;
        };
        saw_key = true;
        if first.is_ascii_uppercase() {
            return Some(OtbrKeyFormat::Pascal);
        }
    }
    if saw_key {
        Some(OtbrKeyFormat::Camel)
    } else {
        None
    }
}

fn normalize_single_otbr_key(key: &str) -> String {
    match key {
        "BaId" => "baId".to_string(),
        "IP6AddressList" => "ip6AddressList".to_string(),
        "MACCounters" => "macCounters".to_string(),
        "PSKc" => "pskc".to_string(),
        _ => {
            let mut chars = key.chars();
            let Some(first) = chars.next() else {
                return String::new();
            };
            let mut out = String::with_capacity(key.len());
            for c in first.to_lowercase() {
                out.push(c);
            }
            out.push_str(chars.as_str());
            out
        }
    }
}

/// Recursively normalize OTBR REST JSON object keys from PascalCase to camelCase.
#[must_use]
pub fn normalize_otbr_keys(value: &serde_json::Value) -> serde_json::Value {
    match value {
        serde_json::Value::Array(items) => {
            serde_json::Value::Array(items.iter().map(normalize_otbr_keys).collect())
        }
        serde_json::Value::Object(map) => {
            let mut out = serde_json::Map::with_capacity(map.len());
            for (k, v) in map {
                out.insert(normalize_single_otbr_key(k), normalize_otbr_keys(v));
            }
            serde_json::Value::Object(out)
        }
        other => other.clone(),
    }
}

fn format_base_url(host: &str, port: u16) -> String {
    let trimmed = host.trim();
    if trimmed.contains(':') && !trimmed.starts_with('[') {
        format!("http://[{trimmed}]:{port}")
    } else {
        format!("http://{trimmed}:{port}")
    }
}

fn parse_ext_pan_id_8(s: &str) -> Option<[u8; 8]> {
    let clean = s
        .trim()
        .strip_prefix("0x")
        .or_else(|| s.trim().strip_prefix("0X"))
        .unwrap_or(s.trim());
    if clean.len() != 16 || !clean.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let decoded = hex::decode(clean).ok()?;
    decoded.try_into().ok()
}

/// Probe `host:port` for an OpenThread Border Router REST endpoint (`GET /node` + `/api/diagnostics` or `/diagnostics`)
/// over `http`, applying `timeout` to each request.
///
/// Returns `None` when the address does not serve OTBR REST (connection failure, timeout, non-success
/// `GET /node`, or an unrecognized `/node` body).
pub async fn probe_otbr_rest(
    http: &OutboundHttpClient,
    host: &str,
    port: u16,
    timeout: Duration,
) -> Option<OtbrRestCapability> {
    let base_url = format_base_url(host, port);

    let node_resp = http
        .get(&format!("{base_url}/node"), timeout)
        .header("Accept", "application/json")
        .send()
        .await
        .ok()?;
    if !node_resp.status().is_success() {
        return None;
    }
    let raw_json: serde_json::Value = node_resp.json().await.ok()?;
    let raw_obj = raw_json.as_object()?;
    let key_format = detect_otbr_key_format(raw_obj)?;
    let normalized = normalize_otbr_keys(&raw_json);
    let norm_obj = normalized.as_object()?;
    let network_name = norm_obj.get("networkName")?.as_str()?.to_string();
    let ext_pan_id_str = norm_obj.get("extPanId")?.as_str()?;
    let ext_pan_id = parse_ext_pan_id_8(ext_pan_id_str)?;

    let mut diagnostics_api = OtbrDiagnosticsApi::None;
    for (api, path) in [OtbrDiagnosticsApi::Collection, OtbrDiagnosticsApi::Legacy]
        .into_iter()
        .filter_map(|api| api.path().map(|path| (api, path)))
    {
        let resp = http
            .get(&format!("{base_url}{path}"), timeout)
            .header("Accept", "application/json")
            .send()
            .await
            .ok()?;
        let available = resp.status().is_success();
        // Read the body to its end so the keep-alive connection returns to the pool for the next probe.
        resp.bytes().await.ok();
        if available {
            diagnostics_api = api;
            break;
        }
    }

    Some(OtbrRestCapability {
        base_url,
        key_format,
        probed_at: current_epoch_ms(),
        network_name,
        ext_pan_id,
        diagnostics_api,
    })
}

/// Fetch the active Thread Operational Dataset hex string from `<base_url>/node/dataset/active`
/// over `http`, applying `timeout` to the request.
/// Returns `Ok(None)` when the Border Router responds `204 No Content`.
pub async fn fetch_otbr_active_dataset(
    http: &OutboundHttpClient,
    base_url: &str,
    timeout: Duration,
) -> Result<Option<String>, ThreadDiagError> {
    let url = format!("{}/node/dataset/active", base_url.trim_end_matches('/'));
    let resp = http
        .get(&url, timeout)
        .header("Accept", "text/plain, application/json")
        .send()
        .await
        .map_err(|e| ThreadDiagError::RestUnreachable(e.to_string()))?;

    if resp.status().as_u16() == 204 {
        return Ok(None);
    }
    if !resp.status().is_success() {
        return Err(ThreadDiagError::RestProtocol(format!(
            "GET /node/dataset/active returned HTTP {}",
            resp.status().as_u16()
        )));
    }
    let body = resp
        .text()
        .await
        .map_err(|e| ThreadDiagError::RestUnreachable(e.to_string()))?;
    let trimmed = body.trim().trim_matches('"').trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    if trimmed.len() % 2 == 0 && trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Ok(Some(trimmed.to_string()));
    }
    // Also support JSON object responses carrying `activeDataset` or `dataset`
    if let Ok(json) = serde_json::from_str::<serde_json::Value>(body.trim()) {
        let normalized = normalize_otbr_keys(&json);
        if let Some(hex_str) = normalized
            .get("activeDataset")
            .or_else(|| normalized.get("dataset"))
            .or_else(|| normalized.get("tlv"))
            .and_then(serde_json::Value::as_str)
        {
            let clean = hex_str.trim();
            if !clean.is_empty()
                && clean.len() % 2 == 0
                && clean.bytes().all(|b| b.is_ascii_hexdigit())
            {
                return Ok(Some(clean.to_string()));
            }
        }
    }
    Err(ThreadDiagError::RestProtocol(
        "GET /node/dataset/active returned undecodable dataset".to_string(),
    ))
}

/// Partial completion reason for a [`ThreadDiagnosticsBatch`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThreadDiagnosticsPartialReason {
    PetitionRejected,
    DtlsFailed,
    BorderRouterUnreachable,
    NoCredentials,
    NoSource,
    RestUnreachable,
    RestProtocol,
    Timeout,
    InProgress,
    MeshcopNoResponsesYet,
    RestNoResponsesYet,
}

impl ThreadDiagnosticsPartialReason {
    /// Return `true` if this reason represents a terminal failure that ended without data
    /// (kept in `list_cached()` across TTL, but re-queried on `get_or_fetch()`).
    #[must_use]
    pub const fn is_terminal(self) -> bool {
        !matches!(
            self,
            Self::InProgress | Self::MeshcopNoResponsesYet | Self::RestNoResponsesYet
        )
    }
}

/// Diagnostic transport source that produced a [`ThreadDiagnosticsBatch`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ThreadDiagnosticsTransportSource {
    #[serde(rename = "meshcop")]
    Meshcop,
    #[serde(rename = "otbr-rest")]
    OtbrRest,
    #[serde(rename = "none")]
    None,
}

/// Mode flags in a Thread diagnostic response (`full_thread_device` maps to wire key `ftd`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ThreadDiagMode {
    #[serde(rename = "rxOnWhenIdle", alias = "rx_on_when_idle")]
    pub rx_on_when_idle: bool,
    #[serde(
        rename = "fullThreadDevice",
        alias = "full_thread_device",
        alias = "ftd"
    )]
    pub full_thread_device: bool,
    #[serde(rename = "fullNetworkData", alias = "full_network_data")]
    pub full_network_data: bool,
}

/// Wire representation of [`ThreadDiagMode`] with `ftd` key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThreadDiagModeWire {
    #[serde(rename = "rxOnWhenIdle")]
    pub rx_on_when_idle: bool,
    pub ftd: bool,
    #[serde(rename = "fullNetworkData")]
    pub full_network_data: bool,
}

/// Child entry in a Thread router's `childTable`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ThreadDiagChildEntry {
    #[serde(rename = "timeoutExponent", alias = "timeout_exponent")]
    pub timeout_exponent: u8,
    #[serde(rename = "timeoutSeconds", alias = "timeout_seconds")]
    pub timeout_seconds: u32,
    #[serde(rename = "incomingLinkQuality", alias = "incoming_link_quality")]
    pub incoming_link_quality: u8,
    #[serde(rename = "childId", alias = "child_id")]
    pub child_id: u16,
    pub mode: ThreadDiagMode,
}

/// Wire representation of a child table entry (`mode.ftd`).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThreadDiagChildEntryWire {
    #[serde(rename = "timeoutExponent")]
    pub timeout_exponent: u8,
    #[serde(rename = "timeoutSeconds")]
    pub timeout_seconds: u32,
    #[serde(rename = "incomingLinkQuality")]
    pub incoming_link_quality: u8,
    #[serde(rename = "childId")]
    pub child_id: u16,
    pub mode: ThreadDiagModeWire,
}

/// Route64 entry inside `route64`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThreadDiagRoute64Entry {
    #[serde(rename = "routerId", alias = "router_id")]
    pub router_id: u8,
    #[serde(rename = "linkQualityOut", alias = "link_quality_out")]
    pub link_quality_out: u8,
    #[serde(rename = "linkQualityIn", alias = "link_quality_in")]
    pub link_quality_in: u8,
    #[serde(rename = "routeCost", alias = "route_cost")]
    pub route_cost: u8,
}

/// Route64 diagnostic TLV payload.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThreadDiagRoute64 {
    #[serde(rename = "idSequence", alias = "id_sequence")]
    pub id_sequence: u8,
    pub entries: Vec<ThreadDiagRoute64Entry>,
}

/// Connectivity diagnostic TLV payload.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThreadDiagConnectivity {
    #[serde(rename = "parentPriority", alias = "parent_priority")]
    pub parent_priority: i8,
    #[serde(rename = "linkQuality3", alias = "link_quality_3")]
    pub link_quality_3: u8,
    #[serde(rename = "linkQuality2", alias = "link_quality_2")]
    pub link_quality_2: u8,
    #[serde(rename = "linkQuality1", alias = "link_quality_1")]
    pub link_quality_1: u8,
    #[serde(rename = "leaderCost", alias = "leader_cost")]
    pub leader_cost: u8,
    #[serde(rename = "idSequence", alias = "id_sequence")]
    pub id_sequence: u8,
    #[serde(rename = "activeRouters", alias = "active_routers")]
    pub active_routers: u8,
    #[serde(
        rename = "sedBufferSize",
        alias = "sed_buffer_size",
        skip_serializing_if = "Option::is_none"
    )]
    pub sed_buffer_size: Option<u16>,
    #[serde(
        rename = "sedDatagramCount",
        alias = "sed_datagram_count",
        skip_serializing_if = "Option::is_none"
    )]
    pub sed_datagram_count: Option<u8>,
}

/// Leader data diagnostic TLV payload.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThreadDiagLeaderData {
    #[serde(rename = "partitionId", alias = "partition_id")]
    pub partition_id: u32,
    pub weighting: u8,
    #[serde(rename = "dataVersion", alias = "data_version")]
    pub data_version: u8,
    #[serde(rename = "stableDataVersion", alias = "stable_data_version")]
    pub stable_data_version: u8,
    #[serde(rename = "leaderRouterId", alias = "leader_router_id")]
    pub leader_router_id: u8,
}

/// MAC counters diagnostic TLV payload.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThreadDiagMacCounters {
    #[serde(rename = "ifInUnknownProtos", default)]
    pub if_in_unknown_protos: u32,
    #[serde(rename = "ifInErrors", default)]
    pub if_in_errors: u32,
    #[serde(rename = "ifOutErrors", default)]
    pub if_out_errors: u32,
    #[serde(rename = "ifInUcastPkts", default)]
    pub if_in_ucast_pkts: u32,
    #[serde(rename = "ifInBroadcastPkts", default)]
    pub if_in_broadcast_pkts: u32,
    #[serde(rename = "ifInDiscards", default)]
    pub if_in_discards: u32,
    #[serde(rename = "ifOutUcastPkts", default)]
    pub if_out_ucast_pkts: u32,
    #[serde(rename = "ifOutBroadcastPkts", default)]
    pub if_out_broadcast_pkts: u32,
    #[serde(rename = "ifOutDiscards", default)]
    pub if_out_discards: u32,
}

/// MLE counters diagnostic TLV payload (including 64-bit role timers).
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThreadDiagMleCounters {
    #[serde(rename = "disabledRole", default)]
    pub disabled_role: u16,
    #[serde(rename = "detachedRole", default)]
    pub detached_role: u16,
    #[serde(rename = "childRole", default)]
    pub child_role: u16,
    #[serde(rename = "routerRole", default)]
    pub router_role: u16,
    #[serde(rename = "leaderRole", default)]
    pub leader_role: u16,
    #[serde(rename = "attachAttempts", default)]
    pub attach_attempts: u16,
    #[serde(rename = "partitionIdChanges", default)]
    pub partition_id_changes: u16,
    #[serde(rename = "betterPartitionAttachAttempts", default)]
    pub better_partition_attach_attempts: u16,
    #[serde(rename = "parentChanges", default)]
    pub parent_changes: u16,
    #[serde(rename = "trackedTime", default)]
    pub tracked_time: u64,
    #[serde(rename = "disabledTime", default)]
    pub disabled_time: u64,
    #[serde(rename = "detachedTime", default)]
    pub detached_time: u64,
    #[serde(rename = "childTime", default)]
    pub child_time: u64,
    #[serde(rename = "routerTime", default)]
    pub router_time: u64,
    #[serde(rename = "leaderTime", default)]
    pub leader_time: u64,
}

/// Unmodeled diagnostic TLV entry.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ThreadDiagUnknownTlv {
    #[serde(rename = "type")]
    pub tlv_type: u8,
    pub value: Vec<u8>,
}

/// Wire representation of [`ThreadDiagUnknownTlv`] with uppercase hex `value`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThreadDiagUnknownTlvWire {
    #[serde(rename = "type")]
    pub tlv_type: u8,
    pub value: String,
}

/// Per-node diagnostic response in an internal [`ThreadDiagnosticsBatch`].
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ThreadDiagnosticResponse {
    pub ext_mac_address: Option<Vec<u8>>,
    pub rloc16: Option<u16>,
    pub mode: Option<ThreadDiagMode>,
    pub timeout: Option<u32>,
    pub connectivity: Option<ThreadDiagConnectivity>,
    pub route64: Option<ThreadDiagRoute64>,
    pub leader_data: Option<ThreadDiagLeaderData>,
    pub network_data: Option<Vec<u8>>,
    pub ipv6_addresses: Option<Vec<Vec<u8>>>,
    pub mac_counters: Option<ThreadDiagMacCounters>,
    pub battery_level: Option<u8>,
    pub supply_voltage: Option<u16>,
    pub child_table: Option<Vec<ThreadDiagChildEntry>>,
    pub channel_pages: Option<Vec<u8>>,
    pub max_child_timeout: Option<u32>,
    pub eui64: Option<Vec<u8>>,
    pub version: Option<u16>,
    pub vendor_name: Option<String>,
    pub vendor_model: Option<String>,
    pub vendor_sw_version: Option<String>,
    pub thread_stack_version: Option<String>,
    pub vendor_app_url: Option<String>,
    pub mle_counters: Option<ThreadDiagMleCounters>,
    pub unknown: Vec<ThreadDiagUnknownTlv>,
}

/// Wire representation of a node inside [`ThreadDiagnosticsBatchWire`].
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThreadDiagnosticsNodeWire {
    #[serde(rename = "extMacAddress", skip_serializing_if = "Option::is_none")]
    pub ext_mac_address: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rloc16: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mode: Option<ThreadDiagModeWire>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timeout: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub connectivity: Option<ThreadDiagConnectivity>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub route64: Option<ThreadDiagRoute64>,
    #[serde(rename = "leaderData", skip_serializing_if = "Option::is_none")]
    pub leader_data: Option<ThreadDiagLeaderData>,
    #[serde(rename = "networkData", skip_serializing_if = "Option::is_none")]
    pub network_data: Option<String>,
    #[serde(rename = "ipv6Addresses", skip_serializing_if = "Option::is_none")]
    pub ipv6_addresses: Option<Vec<String>>,
    #[serde(rename = "macCounters", skip_serializing_if = "Option::is_none")]
    pub mac_counters: Option<ThreadDiagMacCounters>,
    #[serde(rename = "batteryLevel", skip_serializing_if = "Option::is_none")]
    pub battery_level: Option<u8>,
    #[serde(rename = "supplyVoltage", skip_serializing_if = "Option::is_none")]
    pub supply_voltage: Option<u16>,
    #[serde(rename = "childTable", skip_serializing_if = "Option::is_none")]
    pub child_table: Option<Vec<ThreadDiagChildEntryWire>>,
    #[serde(rename = "channelPages", skip_serializing_if = "Option::is_none")]
    pub channel_pages: Option<Vec<u8>>,
    #[serde(rename = "maxChildTimeout", skip_serializing_if = "Option::is_none")]
    pub max_child_timeout: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub eui64: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<u16>,
    #[serde(rename = "vendorName", skip_serializing_if = "Option::is_none")]
    pub vendor_name: Option<String>,
    #[serde(rename = "vendorModel", skip_serializing_if = "Option::is_none")]
    pub vendor_model: Option<String>,
    #[serde(rename = "vendorSwVersion", skip_serializing_if = "Option::is_none")]
    pub vendor_sw_version: Option<String>,
    #[serde(rename = "threadStackVersion", skip_serializing_if = "Option::is_none")]
    pub thread_stack_version: Option<String>,
    #[serde(rename = "vendorAppUrl", skip_serializing_if = "Option::is_none")]
    pub vendor_app_url: Option<String>,
    #[serde(rename = "mleCounters", skip_serializing_if = "Option::is_none")]
    pub mle_counters: Option<ThreadDiagMleCounters>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unknown: Option<Vec<ThreadDiagUnknownTlvWire>>,
}

/// Internal per-network Thread diagnostics batch cached by [`ThreadDiagnosticsService`].
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ThreadDiagnosticsBatch {
    /// 16-char lowercase hex of the Extended PAN ID (`extPanId`).
    pub ext_pan_id_hex: String,
    pub network_name: String,
    pub collected_at: u64,
    pub source: ThreadDiagnosticsTransportSource,
    pub nodes: Vec<ThreadDiagnosticResponse>,
    pub partial_reason: Option<ThreadDiagnosticsPartialReason>,
}

/// Wire representation of a [`ThreadDiagnosticsBatch`] produced by [`serialize_batch`].
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThreadDiagnosticsBatchWire {
    #[serde(rename = "extPanIdHex")]
    pub ext_pan_id_hex: String,
    #[serde(rename = "networkName")]
    pub network_name: String,
    #[serde(rename = "collectedAt")]
    pub collected_at: u64,
    pub source: ThreadDiagnosticsTransportSource,
    pub nodes: Vec<ThreadDiagnosticsNodeWire>,
    #[serde(rename = "partialReason", skip_serializing_if = "Option::is_none")]
    pub partial_reason: Option<ThreadDiagnosticsPartialReason>,
    #[serde(rename = "expiresInMs", skip_serializing_if = "Option::is_none")]
    pub expires_in_ms: Option<u64>,
}

fn serialize_diagnostic_node(node: &ThreadDiagnosticResponse) -> ThreadDiagnosticsNodeWire {
    ThreadDiagnosticsNodeWire {
        ext_mac_address: node.ext_mac_address.as_ref().map(hex::encode_upper),
        rloc16: node.rloc16,
        mode: node.mode.map(|m| ThreadDiagModeWire {
            rx_on_when_idle: m.rx_on_when_idle,
            ftd: m.full_thread_device,
            full_network_data: m.full_network_data,
        }),
        timeout: node.timeout,
        connectivity: node.connectivity.clone(),
        route64: node.route64.clone(),
        leader_data: node.leader_data.clone(),
        network_data: node.network_data.as_ref().map(hex::encode_upper),
        ipv6_addresses: node
            .ipv6_addresses
            .as_ref()
            .map(|addrs| addrs.iter().map(hex::encode_upper).collect()),
        mac_counters: node.mac_counters.clone(),
        battery_level: node.battery_level,
        supply_voltage: node.supply_voltage,
        child_table: node.child_table.as_ref().map(|children| {
            children
                .iter()
                .map(|c| ThreadDiagChildEntryWire {
                    timeout_exponent: c.timeout_exponent,
                    timeout_seconds: c.timeout_seconds,
                    incoming_link_quality: c.incoming_link_quality,
                    child_id: c.child_id,
                    mode: ThreadDiagModeWire {
                        rx_on_when_idle: c.mode.rx_on_when_idle,
                        ftd: c.mode.full_thread_device,
                        full_network_data: c.mode.full_network_data,
                    },
                })
                .collect()
        }),
        channel_pages: node.channel_pages.clone(),
        max_child_timeout: node.max_child_timeout,
        eui64: node.eui64.as_ref().map(hex::encode_upper),
        version: node.version,
        vendor_name: node.vendor_name.clone(),
        vendor_model: node.vendor_model.clone(),
        vendor_sw_version: node.vendor_sw_version.clone(),
        thread_stack_version: node.thread_stack_version.clone(),
        vendor_app_url: node.vendor_app_url.clone(),
        mle_counters: node.mle_counters.clone(),
        unknown: if node.unknown.is_empty() {
            None
        } else {
            Some(
                node.unknown
                    .iter()
                    .map(|u| ThreadDiagUnknownTlvWire {
                        tlv_type: u.tlv_type,
                        value: hex::encode_upper(&u.value),
                    })
                    .collect(),
            )
        },
    }
}

/// Convert an internal [`ThreadDiagnosticsBatch`] into its schema 12+ wire representation
/// ([`ThreadDiagnosticsBatchWire`]) for `get_thread_diagnostics` and `thread_diagnostics_updated`.
#[must_use]
pub fn serialize_batch(
    batch: &ThreadDiagnosticsBatch,
    expires_in: Option<Duration>,
) -> ThreadDiagnosticsBatchWire {
    ThreadDiagnosticsBatchWire {
        ext_pan_id_hex: batch.ext_pan_id_hex.to_ascii_uppercase(),
        network_name: batch.network_name.clone(),
        collected_at: batch.collected_at,
        source: batch.source,
        nodes: batch.nodes.iter().map(serialize_diagnostic_node).collect(),
        partial_reason: batch.partial_reason,
        expires_in_ms: expires_in.map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX)),
    }
}

/// Thread network credential record (`ext_pan_id` -> operational dataset hex).
pub trait ThreadCredentialStore: Send + Sync + 'static {
    /// Look up registered Thread dataset hex for `ext_pan_id`.
    fn get_credentials(&self, ext_pan_id: &[u8; 8]) -> Option<String>;

    /// Register a bootstrapped Thread operational dataset hex for `ext_pan_id`.
    fn register_bootstrapped_dataset(&self, ext_pan_id: [u8; 8], dataset_hex: String);
}

/// Simple in-memory implementation of [`ThreadCredentialStore`].
#[derive(Debug, Default, Clone)]
pub struct InMemoryThreadCredentialStore {
    datasets: Arc<Mutex<BTreeMap<[u8; 8], String>>>,
}

impl InMemoryThreadCredentialStore {
    /// Create an empty [`InMemoryThreadCredentialStore`].
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }
}

impl ThreadCredentialStore for InMemoryThreadCredentialStore {
    fn get_credentials(&self, ext_pan_id: &[u8; 8]) -> Option<String> {
        self.datasets
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(ext_pan_id)
            .cloned()
    }

    fn register_bootstrapped_dataset(&self, ext_pan_id: [u8; 8], dataset_hex: String) {
        self.datasets
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(ext_pan_id, dataset_hex);
    }
}

/// Pluggable diagnostic fetcher used by [`ThreadDiagnosticsService`].
pub trait ThreadDiagnosticFetcher: Send + Sync + 'static {
    /// Query MeshCoP diagnostics via `br` using `dataset_hex` over `window`.
    fn fetch_meshcop<'a>(
        &'a self,
        dataset_hex: &'a str,
        br: &'a BorderRouterEntry,
        window: Duration,
    ) -> BoxServiceFuture<'a, Result<Vec<ThreadDiagnosticResponse>, ThreadDiagError>>;

    /// Query OTBR REST diagnostics via `capability` over `window`.
    ///
    /// `http` is the [`ThreadDiagnosticsService`]'s shared [`OutboundHttpClient`]; implementations
    /// issue their requests through it instead of building their own client.
    fn fetch_otbr_rest<'a>(
        &'a self,
        http: &'a OutboundHttpClient,
        capability: &'a OtbrRestCapability,
        window: Duration,
    ) -> BoxServiceFuture<'a, Result<Vec<ThreadDiagnosticResponse>, ThreadDiagError>>;
}

/// Default HTTP-backed [`ThreadDiagnosticFetcher`] that queries OTBR REST `/diagnostics` or `/api/diagnostics`
/// through the service's shared [`OutboundHttpClient`], with a per-request timeout of `window` (at least `3s`).
#[derive(Debug, Default, Clone)]
pub struct DefaultThreadDiagnosticFetcher;

impl ThreadDiagnosticFetcher for DefaultThreadDiagnosticFetcher {
    fn fetch_meshcop<'a>(
        &'a self,
        _dataset_hex: &'a str,
        br: &'a BorderRouterEntry,
        _window: Duration,
    ) -> BoxServiceFuture<'a, Result<Vec<ThreadDiagnosticResponse>, ThreadDiagError>> {
        Box::pin(async move {
            Err(ThreadDiagError::DtlsFailed(format!(
                "MeshCoP DTLS commissioner socket unavailable for {}",
                br.ext_address_hex
            )))
        })
    }

    fn fetch_otbr_rest<'a>(
        &'a self,
        http: &'a OutboundHttpClient,
        capability: &'a OtbrRestCapability,
        window: Duration,
    ) -> BoxServiceFuture<'a, Result<Vec<ThreadDiagnosticResponse>, ThreadDiagError>> {
        Box::pin(async move {
            let Some(path) = capability.diagnostics_api.path() else {
                return Err(ThreadDiagError::RestProtocol(
                    "OTBR diagnostics API is none".to_string(),
                ));
            };
            let url = format!("{}{path}", capability.base_url.trim_end_matches('/'));
            let resp = http
                .get(&url, window.max(Duration::from_secs(3)))
                .header("Accept", "application/json")
                .send()
                .await
                .map_err(|e| ThreadDiagError::RestUnreachable(e.to_string()))?;
            if !resp.status().is_success() {
                return Err(ThreadDiagError::RestProtocol(format!(
                    "GET {path} returned HTTP {}",
                    resp.status().as_u16()
                )));
            }
            let raw: serde_json::Value = resp
                .json()
                .await
                .map_err(|e| ThreadDiagError::RestProtocol(e.to_string()))?;
            let normalized = normalize_otbr_keys(&raw);
            let arr = if let Some(a) = normalized.as_array() {
                a
            } else if let Some(a) = normalized.get("data").and_then(serde_json::Value::as_array) {
                a
            } else {
                return Err(ThreadDiagError::RestProtocol(
                    "OTBR diagnostics response is not a JSON array".to_string(),
                ));
            };
            let mut nodes = Vec::with_capacity(arr.len());
            for item in arr {
                let target_obj = item
                    .get("attributes")
                    .filter(|v| v.is_object())
                    .unwrap_or(item);
                if let Some(node) = parse_otbr_rest_node_json(target_obj) {
                    nodes.push(node);
                }
            }
            Ok(nodes)
        })
    }
}

fn parse_otbr_rest_node_json(val: &serde_json::Value) -> Option<ThreadDiagnosticResponse> {
    let obj = val.as_object()?;
    let ext_mac_address = obj
        .get("extAddress")
        .or_else(|| obj.get("extMacAddress"))
        .and_then(serde_json::Value::as_str)
        .and_then(|s| hex::decode(s.trim().trim_start_matches("0x")).ok());
    let rloc16 = obj.get("rloc16").and_then(|v| {
        if let Some(u) = json_as_u64(v) {
            u16::try_from(u).ok()
        } else if let Some(s) = v.as_str() {
            u16::from_str_radix(s.trim().trim_start_matches("0x"), 16).ok()
        } else {
            None
        }
    });
    let mode = obj.get("mode").and_then(|m| {
        let mo = m.as_object()?;
        Some(ThreadDiagMode {
            rx_on_when_idle: mo
                .get("rxOnWhenIdle")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false),
            full_thread_device: mo
                .get("fullThreadDevice")
                .or_else(|| mo.get("ftd"))
                .or_else(|| mo.get("deviceType"))
                .and_then(|v| v.as_bool().or_else(|| json_as_u64(v).map(|u| u != 0)))
                .unwrap_or(false),
            full_network_data: mo
                .get("fullNetworkData")
                .or_else(|| mo.get("networkData"))
                .and_then(|v| v.as_bool().or_else(|| json_as_u64(v).map(|u| u != 0)))
                .unwrap_or(false),
        })
    });
    let vendor_name = obj
        .get("vendorName")
        .and_then(serde_json::Value::as_str)
        .map(str::to_string);
    let vendor_model = obj
        .get("vendorModel")
        .and_then(serde_json::Value::as_str)
        .map(str::to_string);
    let vendor_sw_version = obj
        .get("vendorSwVersion")
        .and_then(serde_json::Value::as_str)
        .map(str::to_string);
    let thread_stack_version = obj
        .get("threadStackVersion")
        .and_then(serde_json::Value::as_str)
        .map(str::to_string);

    Some(ThreadDiagnosticResponse {
        ext_mac_address,
        rloc16,
        mode,
        vendor_name,
        vendor_model,
        vendor_sw_version,
        thread_stack_version,
        ..ThreadDiagnosticResponse::default()
    })
}

/// Configuration options for [`ThreadDiagnosticsService`].
#[derive(Debug, Clone)]
pub struct ThreadDiagnosticsConfig {
    pub enabled: bool,
    pub cache_ttl_ms: u64,
    pub window_ms: u64,
    pub first_batch_ms: u64,
    pub debounce_ms: u64,
    pub rest_probe_port: u16,
    pub rest_probe_timeout_ms: u64,
}

impl Default for ThreadDiagnosticsConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            cache_ttl_ms: DEFAULT_TTL_MS,
            window_ms: DEFAULT_WINDOW_MS,
            first_batch_ms: DEFAULT_FIRST_BATCH_MS,
            debounce_ms: DEFAULT_DEBOUNCE_MS,
            rest_probe_port: DEFAULT_REST_PROBE_PORT,
            rest_probe_timeout_ms: DEFAULT_REST_PROBE_TIMEOUT_MS,
        }
    }
}

struct ThreadDiagState {
    cache: BTreeMap<String, ThreadDiagnosticsBatch>,
    rest_caps: BTreeMap<String, OtbrRestCapability>,
    probe_attempted: BTreeSet<String>,
    credential_bootstrap_attempted: BTreeSet<String>,
    stopped: bool,
}

/// Service managing OTBR REST port 8081 probing, active dataset credential bootstrap,
/// Border Router ranking, MeshCoP/REST diagnostic collection, and batch caching.
///
/// Each service builds one [`OutboundHttpClient`] through the outbound HTTP client factory when it
/// is constructed and reuses it (and its keep-alive connections) for every OTBR REST probe,
/// including the requests of its [`ThreadDiagnosticFetcher`]. Clones share that client. If the
/// factory fails, the service still constructs: it logs the failure once at error level, keeps the
/// typed error, and every probe that needs HTTP returns [`ThreadDiagError::HttpClientUnavailable`].
#[derive(Clone)]
pub struct ThreadDiagnosticsService<
    C: ThreadCredentialStore = InMemoryThreadCredentialStore,
    F: ThreadDiagnosticFetcher = DefaultThreadDiagnosticFetcher,
> {
    config: ThreadDiagnosticsConfig,
    border_routers: BorderRouterRegistry,
    credentials: Arc<C>,
    fetcher: Arc<F>,
    http_client: Result<OutboundHttpClient, OutboundHttpClientError>,
    state: Arc<Mutex<ThreadDiagState>>,
    batch_tx: broadcast::Sender<ThreadDiagnosticsBatch>,
    clock_ms: Arc<dyn Fn() -> u64 + Send + Sync>,
}

impl<C: ThreadCredentialStore, F: ThreadDiagnosticFetcher> std::fmt::Debug
    for ThreadDiagnosticsService<C, F>
{
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ThreadDiagnosticsService")
            .field("config", &self.config)
            .field("http_client_error", &self.http_client.as_ref().err())
            .finish()
    }
}

impl<C: ThreadCredentialStore, F: ThreadDiagnosticFetcher> ThreadDiagnosticsService<C, F> {
    /// Construct a new [`ThreadDiagnosticsService`], building its [`OutboundHttpClient`] through
    /// [`build_outbound_http_client`].
    #[must_use]
    pub fn new(
        config: ThreadDiagnosticsConfig,
        border_routers: BorderRouterRegistry,
        credentials: Arc<C>,
        fetcher: Arc<F>,
    ) -> Self {
        Self::with_clock(
            config,
            border_routers,
            credentials,
            fetcher,
            Arc::new(current_epoch_ms),
        )
    }

    /// Construct a [`ThreadDiagnosticsService`] with an injectable millisecond clock, building its
    /// [`OutboundHttpClient`] through [`build_outbound_http_client`].
    #[must_use]
    pub fn with_clock(
        config: ThreadDiagnosticsConfig,
        border_routers: BorderRouterRegistry,
        credentials: Arc<C>,
        fetcher: Arc<F>,
        clock_ms: Arc<dyn Fn() -> u64 + Send + Sync>,
    ) -> Self {
        Self::with_http_client(
            config,
            border_routers,
            credentials,
            fetcher,
            build_outbound_http_client(),
            clock_ms,
        )
    }

    /// Construct a [`ThreadDiagnosticsService`] from the outcome of the outbound HTTP client
    /// factory ([`build_outbound_http_client`]) and an injectable millisecond clock.
    ///
    /// On `Err`, the service logs the error once at error level and keeps it: every probe that
    /// needs HTTP then returns [`ThreadDiagError::HttpClientUnavailable`] carrying it, while the
    /// rest of the service (caching, Border Router ranking) keeps working.
    #[must_use]
    pub fn with_http_client(
        config: ThreadDiagnosticsConfig,
        border_routers: BorderRouterRegistry,
        credentials: Arc<C>,
        fetcher: Arc<F>,
        http_client: Result<OutboundHttpClient, OutboundHttpClientError>,
        clock_ms: Arc<dyn Fn() -> u64 + Send + Sync>,
    ) -> Self {
        if let Err(err) = &http_client {
            tracing::error!(error = %err, "Thread diagnostics OTBR REST probes unavailable");
        }
        let (batch_tx, _) = broadcast::channel(64);
        Self {
            config,
            border_routers,
            credentials,
            fetcher,
            http_client,
            state: Arc::new(Mutex::new(ThreadDiagState {
                cache: BTreeMap::new(),
                rest_caps: BTreeMap::new(),
                probe_attempted: BTreeSet::new(),
                credential_bootstrap_attempted: BTreeSet::new(),
                stopped: false,
            })),
            batch_tx,
            clock_ms,
        }
    }

    /// Return the shared [`OutboundHttpClient`], or the factory error that every probe reports.
    fn probe_http_client(&self) -> Result<&OutboundHttpClient, ThreadDiagError> {
        self.http_client
            .as_ref()
            .map_err(|err| ThreadDiagError::HttpClientUnavailable(err.clone()))
    }

    /// Return the configured OTBR REST probe port (default `8081`).
    #[must_use]
    pub const fn rest_probe_port(&self) -> u16 {
        self.config.rest_probe_port
    }

    /// Subscribe to `batchUpdated` events emitted when a [`ThreadDiagnosticsBatch`] is published.
    #[must_use]
    pub fn subscribe_batches(&self) -> broadcast::Receiver<ThreadDiagnosticsBatch> {
        self.batch_tx.subscribe()
    }

    /// Seed an [`OtbrRestCapability`] directly for `ext_pan_id_hex`.
    pub fn register_rest_capability(&self, ext_pan_id_hex: &str, cap: OtbrRestCapability) {
        let key = ext_pan_id_hex.trim().to_ascii_lowercase();
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .rest_caps
            .insert(key, cap);
    }

    /// Remove a cached [`OtbrRestCapability`] for `ext_pan_id_hex`.
    pub fn unregister_rest_capability(&self, ext_pan_id_hex: &str) {
        let key = ext_pan_id_hex.trim().to_ascii_lowercase();
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .rest_caps
            .remove(&key);
    }

    /// Return the cached [`OtbrRestCapability`] for `ext_pan_id_hex` if present.
    #[must_use]
    pub fn rest_capability(&self, ext_pan_id_hex: &str) -> Option<OtbrRestCapability> {
        let key = ext_pan_id_hex.trim().to_ascii_lowercase();
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .rest_caps
            .get(&key)
            .cloned()
    }

    /// Return all cached [`ThreadDiagnosticsBatch`] records that are either within `cache_ttl_ms`
    /// or carry a terminal [`ThreadDiagnosticsPartialReason`].
    #[must_use]
    pub fn list_cached(&self) -> Vec<ThreadDiagnosticsBatch> {
        let now_ms = (self.clock_ms)();
        let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        st.cache
            .values()
            .filter(|batch| {
                let is_terminal = batch
                    .partial_reason
                    .is_some_and(ThreadDiagnosticsPartialReason::is_terminal);
                is_terminal || now_ms.saturating_sub(batch.collected_at) < self.config.cache_ttl_ms
            })
            .cloned()
            .collect()
    }

    /// Return all cached batches serialized for the WebSocket wire via [`serialize_batch`].
    #[must_use]
    pub fn list_cached_wire(&self) -> Vec<ThreadDiagnosticsBatchWire> {
        self.list_cached()
            .into_iter()
            .map(|batch| {
                let ttl = self.remaining_ttl(&batch);
                serialize_batch(&batch, ttl)
            })
            .collect()
    }

    /// Return the remaining cache TTL for `batch`, or `None` when `batch` has a terminal partial reason.
    #[must_use]
    pub fn remaining_ttl(&self, batch: &ThreadDiagnosticsBatch) -> Option<Duration> {
        if batch
            .partial_reason
            .is_some_and(ThreadDiagnosticsPartialReason::is_terminal)
        {
            return None;
        }
        let now_ms = (self.clock_ms)();
        let elapsed = now_ms.saturating_sub(batch.collected_at);
        let remaining_ms = self.config.cache_ttl_ms.saturating_sub(elapsed);
        Some(Duration::from_millis(remaining_ms))
    }

    /// Probe all non-link-local addresses on `br` for an OTBR REST server on `rest_probe_port`,
    /// through the service's shared [`OutboundHttpClient`] with a `rest_probe_timeout_ms` timeout
    /// on each request.
    ///
    /// Returns `Ok(None)` when `br` has no Extended PAN ID or dialable address, the service is
    /// stopped, or no address serves OTBR REST.
    ///
    /// # Errors
    ///
    /// Returns [`ThreadDiagError::HttpClientUnavailable`] on every call that would probe while the
    /// outbound HTTP client factory failed at construction.
    pub async fn probe_br_for_rest(
        &self,
        br: &BorderRouterEntry,
        force: bool,
    ) -> Result<Option<OtbrRestCapability>, ThreadDiagError> {
        let Some(xp) = br.extended_pan_id_hex.as_ref() else {
            return Ok(None);
        };
        let key = xp.trim().to_ascii_lowercase();
        {
            let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if st.stopped {
                return Ok(None);
            }
            if !force && st.probe_attempted.contains(&key) {
                return Ok(st.rest_caps.get(&key).cloned());
            }
        }

        let dialable_addrs: Vec<String> = br
            .addresses
            .iter()
            .filter(|a| !is_link_local_address(a))
            .cloned()
            .collect();
        if dialable_addrs.is_empty() {
            return Ok(None);
        }

        let http = self.probe_http_client()?;
        let timeout = Duration::from_millis(self.config.rest_probe_timeout_ms);
        let port = self.config.rest_probe_port;
        let mut found_cap: Option<OtbrRestCapability> = None;
        for addr in dialable_addrs {
            if let Some(cap) = probe_otbr_rest(http, &addr, port, timeout).await {
                found_cap = Some(cap);
                break;
            }
        }

        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        st.probe_attempted.insert(key.clone());
        if let Some(ref cap) = found_cap {
            st.rest_caps.insert(key, cap.clone());
        }
        Ok(found_cap)
    }

    async fn maybe_bootstrap_credentials_from_rest(
        &self,
        key: &str,
        ext_pan_id: [u8; 8],
        force: bool,
    ) -> Result<(), ThreadDiagError> {
        if self.credentials.get_credentials(&ext_pan_id).is_some() {
            return Ok(());
        }
        let (http, cap) = {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if !force && st.credential_bootstrap_attempted.contains(key) {
                return Ok(());
            }
            let Some(c) = st.rest_caps.get(key).cloned() else {
                return Ok(());
            };
            let http = self.probe_http_client()?;
            st.credential_bootstrap_attempted.insert(key.to_string());
            (http, c)
        };

        let timeout = Duration::from_millis(self.config.rest_probe_timeout_ms);
        if let Ok(Some(dataset_hex)) = fetch_otbr_active_dataset(http, &cap.base_url, timeout).await
        {
            self.credentials
                .register_bootstrapped_dataset(ext_pan_id, dataset_hex);
        }
        Ok(())
    }

    /// Retrieve a cached completed batch or run a fresh diagnostic collection for `ext_pan_id_hex`.
    ///
    /// # Errors
    ///
    /// Returns [`ThreadDiagError::InvalidHex`] for a malformed `ext_pan_id_hex`, and
    /// [`ThreadDiagError::HttpClientUnavailable`] when the collection needs an OTBR REST probe,
    /// dataset bootstrap, or REST diagnostics request while the outbound HTTP client factory failed
    /// at construction.
    pub async fn get_or_fetch(
        &self,
        ext_pan_id_hex: &str,
        force: bool,
    ) -> Result<Option<ThreadDiagnosticsBatch>, ThreadDiagError> {
        let clean = ext_pan_id_hex.trim();
        let Some(ext_pan_id_bytes) = parse_ext_pan_id_8(clean) else {
            return Err(ThreadDiagError::InvalidHex {
                field: "ext_pan_id".to_string(),
                value: ext_pan_id_hex.to_string(),
            });
        };
        let key = clean.to_ascii_lowercase();

        if !self.config.enabled {
            return Ok(None);
        }
        {
            let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if st.stopped {
                return Ok(None);
            }
            if !force {
                let now_ms = (self.clock_ms)();
                if let Some(cached) = st.cache.get(&key)
                    && cached.partial_reason.is_none()
                    && now_ms.saturating_sub(cached.collected_at) < self.config.cache_ttl_ms
                {
                    return Ok(Some(cached.clone()));
                }
            }
        }

        let matching_brs: Vec<BorderRouterEntry> = self
            .border_routers
            .list()
            .into_iter()
            .filter(|br| {
                br.extended_pan_id_hex
                    .as_ref()
                    .is_some_and(|xp| xp.eq_ignore_ascii_case(&key))
            })
            .collect();

        if matching_brs.is_empty() {
            let network_name = self.cached_network_name(&key);
            return Ok(Some(self.publish_partial(
                &key,
                network_name,
                ThreadDiagnosticsTransportSource::None,
                ThreadDiagnosticsPartialReason::BorderRouterUnreachable,
            )));
        }

        let ranked = rank_border_routers(&matching_brs);
        let Some(primary_br) = ranked.first() else {
            // Undialable BRs: check if a cached REST capability can serve REST-only
            let network_name = matching_brs[0]
                .network_name
                .clone()
                .unwrap_or_else(|| self.cached_network_name(&key));
            if self.rest_capability(&key).is_none() {
                self.probe_br_for_rest(&matching_brs[0], force).await?;
            }
            let Some(cap) = self.rest_capability(&key) else {
                return Ok(Some(self.publish_partial(
                    &key,
                    network_name,
                    ThreadDiagnosticsTransportSource::None,
                    ThreadDiagnosticsPartialReason::BorderRouterUnreachable,
                )));
            };
            if cap.diagnostics_api == OtbrDiagnosticsApi::None {
                return Ok(Some(self.publish_partial(
                    &key,
                    network_name,
                    ThreadDiagnosticsTransportSource::None,
                    ThreadDiagnosticsPartialReason::BorderRouterUnreachable,
                )));
            }
            return self
                .execute_collection(&key, network_name, &matching_brs, Some(cap), None, true)
                .await
                .map(Some);
        };

        let network_name = primary_br
            .network_name
            .clone()
            .unwrap_or_else(|| self.cached_network_name(&key));

        if self.rest_capability(&key).is_none() {
            self.probe_br_for_rest(primary_br, force).await?;
        }

        self.maybe_bootstrap_credentials_from_rest(&key, ext_pan_id_bytes, force)
            .await?;

        let cap = self.rest_capability(&key);
        let creds = self.credentials.get_credentials(&ext_pan_id_bytes);

        let batch = self
            .execute_collection(&key, network_name, &ranked, cap, creds, false)
            .await?;
        Ok(Some(batch))
    }

    async fn execute_collection(
        &self,
        key: &str,
        network_name: String,
        ranked_brs: &[BorderRouterEntry],
        rest_cap: Option<OtbrRestCapability>,
        creds: Option<String>,
        rest_only: bool,
    ) -> Result<ThreadDiagnosticsBatch, ThreadDiagError> {
        let rest_usable = rest_cap
            .as_ref()
            .is_some_and(|c| c.diagnostics_api != OtbrDiagnosticsApi::None);
        if !rest_usable && creds.is_none() {
            return Ok(self.publish_partial(
                key,
                network_name,
                ThreadDiagnosticsTransportSource::None,
                ThreadDiagnosticsPartialReason::NoCredentials,
            ));
        }

        let window = Duration::from_millis(self.config.window_ms);

        if !rest_only && let Some(ref dataset_hex) = creds {
            let mut last_err: Option<ThreadDiagError> = None;
            for br in ranked_brs {
                match self.fetcher.fetch_meshcop(dataset_hex, br, window).await {
                    Ok(nodes) => {
                        let batch = ThreadDiagnosticsBatch {
                            ext_pan_id_hex: key.to_string(),
                            network_name,
                            collected_at: (self.clock_ms)(),
                            source: ThreadDiagnosticsTransportSource::Meshcop,
                            nodes,
                            partial_reason: None,
                        };
                        return Ok(self.publish(batch));
                    }
                    Err(err) => {
                        last_err = Some(err);
                    }
                }
            }
            if !rest_usable {
                let reason = match last_err {
                    Some(ThreadDiagError::PetitionRejected(_)) => {
                        ThreadDiagnosticsPartialReason::PetitionRejected
                    }
                    Some(ThreadDiagError::DtlsFailed(_)) => {
                        ThreadDiagnosticsPartialReason::DtlsFailed
                    }
                    Some(ThreadDiagError::Timeout(_)) => ThreadDiagnosticsPartialReason::Timeout,
                    _ => ThreadDiagnosticsPartialReason::BorderRouterUnreachable,
                };
                return Ok(self.publish_partial(
                    key,
                    network_name,
                    ThreadDiagnosticsTransportSource::Meshcop,
                    reason,
                ));
            }
        }

        if let Some(ref cap) = rest_cap
            && cap.diagnostics_api != OtbrDiagnosticsApi::None
        {
            let http = self.probe_http_client()?;
            match self.fetcher.fetch_otbr_rest(http, cap, window).await {
                Ok(nodes) => {
                    let batch = ThreadDiagnosticsBatch {
                        ext_pan_id_hex: key.to_string(),
                        network_name,
                        collected_at: (self.clock_ms)(),
                        source: ThreadDiagnosticsTransportSource::OtbrRest,
                        nodes,
                        partial_reason: None,
                    };
                    return Ok(self.publish(batch));
                }
                Err(err) => {
                    let reason = match err {
                        ThreadDiagError::RestUnreachable(_) => {
                            ThreadDiagnosticsPartialReason::RestUnreachable
                        }
                        ThreadDiagError::RestProtocol(_) => {
                            ThreadDiagnosticsPartialReason::RestProtocol
                        }
                        _ => ThreadDiagnosticsPartialReason::Timeout,
                    };
                    return Ok(self.publish_partial(
                        key,
                        network_name,
                        ThreadDiagnosticsTransportSource::OtbrRest,
                        reason,
                    ));
                }
            }
        }

        Ok(self.publish_partial(
            key,
            network_name,
            ThreadDiagnosticsTransportSource::None,
            ThreadDiagnosticsPartialReason::NoSource,
        ))
    }

    fn cached_network_name(&self, key: &str) -> String {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .cache
            .get(key)
            .map(|b| b.network_name.clone())
            .unwrap_or_default()
    }

    fn publish_partial(
        &self,
        key: &str,
        network_name: String,
        source: ThreadDiagnosticsTransportSource,
        partial_reason: ThreadDiagnosticsPartialReason,
    ) -> ThreadDiagnosticsBatch {
        let batch = ThreadDiagnosticsBatch {
            ext_pan_id_hex: key.to_string(),
            network_name,
            collected_at: (self.clock_ms)(),
            source,
            nodes: Vec::new(),
            partial_reason: Some(partial_reason),
        };
        self.publish(batch)
    }

    fn publish(&self, batch: ThreadDiagnosticsBatch) -> ThreadDiagnosticsBatch {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .cache
            .insert(batch.ext_pan_id_hex.clone(), batch.clone());
        self.batch_tx.send(batch.clone()).ok();
        batch
    }

    /// Stop the diagnostics service.
    pub fn stop(&self) {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).stopped = true;
    }
}

/// Network transport type detected from `NetworkCommissioning.FeatureMap` (`"0/49/65532"`) or diagnostic attributes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DetectedNetworkType {
    Thread,
    Wifi,
    Ethernet,
    Unknown,
}

impl DetectedNetworkType {
    /// Return the wire string representation (`"thread"`, `"wifi"`, `"ethernet"`, `"unknown"`).
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Thread => "thread",
            Self::Wifi => "wifi",
            Self::Ethernet => "ethernet",
            Self::Unknown => "unknown",
        }
    }
}

/// Detect a node's network type from its `attributes` map (`0/49/65532` FeatureMap or cluster `53`/`54`/`55` attributes).
#[must_use]
pub fn get_network_type_from_attributes(attributes: &AttributesData) -> DetectedNetworkType {
    if let Some(fm) = attributes.get("0/49/65532").and_then(json_as_u64) {
        if (fm & (1 << 1)) != 0 {
            return DetectedNetworkType::Thread;
        }
        if (fm & (1 << 0)) != 0 {
            return DetectedNetworkType::Wifi;
        }
        if (fm & (1 << 2)) != 0 {
            return DetectedNetworkType::Ethernet;
        }
    }
    if attributes.keys().any(|k| k.starts_with("0/53/")) {
        return DetectedNetworkType::Thread;
    }
    if attributes.keys().any(|k| k.starts_with("0/54/")) {
        return DetectedNetworkType::Wifi;
    }
    if attributes.keys().any(|k| k.starts_with("0/55/")) {
        return DetectedNetworkType::Ethernet;
    }
    DetectedNetworkType::Unknown
}

/// Return the subset of [`THREAD_TOPOLOGY_ATTRIBUTE_PATHS`] present on a Thread node.
#[must_use]
pub fn thread_detail_paths(attributes: &AttributesData) -> Vec<String> {
    if get_network_type_from_attributes(attributes) != DetectedNetworkType::Thread {
        return Vec::new();
    }
    THREAD_TOPOLOGY_ATTRIBUTE_PATHS
        .iter()
        .filter(|&&p| attributes.contains_key(p))
        .map(|&p| p.to_string())
        .collect()
}

struct ThreadDetailsPollerTask<R: NodeAttributeReader> {
    reader: Arc<R>,
    polled_paths: Mutex<BTreeMap<u64, Vec<String>>>,
}

impl<R: NodeAttributeReader> NodeProcessorTask for ThreadDetailsPollerTask<R> {
    fn should_process(&self, node_id: u64) -> bool {
        self.reader.node_connected(node_id)
    }

    fn process_node<'a>(&'a self, node_id: u64) -> BoxServiceFuture<'a, ()> {
        Box::pin(async move {
            let paths = {
                let guard = self.polled_paths.lock().unwrap_or_else(|e| e.into_inner());
                guard.get(&node_id).cloned()
            };
            let Some(paths) = paths else {
                return;
            };
            if paths.is_empty() {
                return;
            }
            if let Err(err) = self
                .reader
                .handle_read_attributes(node_id, &paths, true)
                .await
            {
                tracing::warn!(node_id, error = %err, "Failed to poll Thread topology attributes");
            }
        })
    }
}

/// Periodic background poller (`6m` initial delay, `24h` interval) refreshing Thread topology
/// attributes on online Thread nodes when `--disable-thread-diagnostics` is false.
#[derive(Clone)]
pub struct ThreadDetailsPoller<R: NodeAttributeReader> {
    processor: NodeProcessor<ThreadDetailsPollerTask<R>>,
    task: Arc<ThreadDetailsPollerTask<R>>,
}

impl<R: NodeAttributeReader> std::fmt::Debug for ThreadDetailsPoller<R> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ThreadDetailsPoller")
            .field("processor", &self.processor.snapshot())
            .finish()
    }
}

impl<R: NodeAttributeReader> ThreadDetailsPoller<R> {
    /// Construct a new [`ThreadDetailsPoller`].
    #[must_use]
    pub fn new(reader: Arc<R>) -> Self {
        let task = Arc::new(ThreadDetailsPollerTask {
            reader,
            polled_paths: Mutex::new(BTreeMap::new()),
        });
        let processor = NodeProcessor::new(
            "thread-details-poller",
            THREAD_DETAILS_INITIAL_DELAY,
            THREAD_DETAILS_POLL_INTERVAL,
            Arc::clone(&task),
        );
        Self { processor, task }
    }

    /// Register or update a node for Thread topology polling.
    pub fn register_node(&self, node_id: u64, attributes: &AttributesData) {
        if self.processor.is_closed() {
            return;
        }
        let paths = thread_detail_paths(attributes);
        if paths.is_empty() {
            self.unregister_node(node_id);
            return;
        }
        self.task
            .polled_paths
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(node_id, paths);
        self.processor
            .register_node_entry(node_id, is_long_idle_time_device(attributes));
        self.processor.schedule_if_needed();
    }

    /// Unregister `node_id` from Thread topology polling.
    pub fn unregister_node(&self, node_id: u64) {
        self.task
            .polled_paths
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&node_id);
        self.processor.unregister_node_entry(node_id);
    }

    /// Run one poll cycle immediately.
    pub async fn run_cycle(&self) -> usize {
        self.processor.run_cycle().await
    }

    /// Stop the poller.
    pub async fn stop(&self) {
        self.processor.stop().await;
        self.task
            .polled_paths
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
    }

    /// Capture a point-in-time [`NodeProcessorSnapshot`].
    #[must_use]
    pub fn snapshot(&self) -> NodeProcessorSnapshot {
        self.processor.snapshot()
    }
}

/// Node entry in a [`NetworkTopology`] graph (`schema 13+`).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct NetworkTopologyNode {
    pub id: String,
    pub kind: String,
    pub network_type: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub node_id: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub available: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_bridge: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ext_address: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rloc16: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ext_pan_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub network_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ssid: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bssid: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub host_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vendor_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_seen: Option<u64>,
}

/// Directional link signal metrics inside a [`NetworkTopologyConnection`].
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TopologyDirectionInfo {
    pub strength: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lqi: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rssi: Option<i8>,
}

/// Edge connecting two [`NetworkTopologyNode`] entries in a [`NetworkTopology`] graph.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NetworkTopologyConnection {
    pub source: String,
    pub target: String,
    pub network: String,
    pub strength: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_to_target: Option<TopologyDirectionInfo>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target_to_source: Option<TopologyDirectionInfo>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub via_route_table: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path_cost: Option<u8>,
}

/// Derived Matter network topology graph (`get_network_topology` and `network_topology_updated`).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NetworkTopology {
    pub collected_at: u64,
    pub nodes: Vec<NetworkTopologyNode>,
    pub connections: Vec<NetworkTopologyConnection>,
}

/// Minimal structural view of a node (real Commissioned Node or synthetic Test Node)
/// used as input to [`NetworkTopologyService`].
#[derive(Debug, Clone, PartialEq)]
pub struct TopologyNodeRecord {
    pub node_id: u64,
    pub available: bool,
    pub is_bridge: bool,
    pub attributes: AttributesData,
}

/// Compute the canonical SHA-256 hex digest of `topology` (sorting `nodes` by `id` and
/// `connections` by `(source, target, network)`, and excluding `collected_at`).
#[must_use]
pub fn hash_topology(topology: &NetworkTopology) -> String {
    let mut sorted_nodes = topology.nodes.clone();
    sorted_nodes.sort_by(|a, b| a.id.cmp(&b.id));

    let mut sorted_connections = topology.connections.clone();
    sorted_connections.sort_by(|a, b| {
        a.source
            .cmp(&b.source)
            .then_with(|| a.target.cmp(&b.target))
            .then_with(|| a.network.cmp(&b.network))
    });

    let canonical = serde_json::json!({
        "nodes": sorted_nodes,
        "connections": sorted_connections,
    });
    let encoded = serde_json::to_vec(&canonical).unwrap_or_default();
    let digest = Sha256::digest(&encoded);
    hex::encode(digest)
}

fn lqi_to_strength(lqi: u8) -> &'static str {
    match lqi {
        0 => "none",
        1 => "weak",
        2 => "medium",
        _ => "strong",
    }
}

fn rssi_to_strength(rssi: Option<i8>) -> &'static str {
    let Some(r) = rssi else {
        return "unknown";
    };
    if r > -70 {
        "strong"
    } else if r > -85 {
        "medium"
    } else {
        "weak"
    }
}

fn strength_rank(s: &str) -> i8 {
    match s {
        "strong" => 3,
        "medium" => 2,
        "weak" => 1,
        "none" => 0,
        _ => -1,
    }
}

fn strongest_strength(a: &str, b: &str) -> String {
    if strength_rank(b) > strength_rank(a) {
        b.to_string()
    } else {
        a.to_string()
    }
}

fn map_thread_role_u8(role: u8) -> Option<String> {
    match role {
        6 => Some("leader".to_string()),
        5 => Some("router".to_string()),
        4 => Some("reed".to_string()),
        3 => Some("end_device".to_string()),
        2 => Some("sleepy_end_device".to_string()),
        1 => Some("unassigned".to_string()),
        _ => None,
    }
}

fn map_controller_thread_role(role: ControllerThreadRoutingRole) -> Option<String> {
    map_thread_role_u8(role.as_u8())
}

fn strip_mdns_hostname(hostname: Option<&str>) -> Option<String> {
    let h = hostname?.trim().trim_end_matches('.');
    if h.is_empty() {
        return None;
    }
    let stripped = h
        .strip_suffix(".local")
        .or_else(|| h.strip_suffix(".LOCAL"))
        .unwrap_or(h);
    Some(stripped.to_string())
}

fn decode_base64_or_hex_bytes(val: &serde_json::Value) -> Option<Vec<u8>> {
    let s = val.as_str()?.trim();
    if s.is_empty() {
        return None;
    }
    if let Some(hex_part) = s.strip_prefix("hex:") {
        return hex::decode(hex_part).ok();
    }
    use base64::Engine as _;
    if let Ok(b) = base64::engine::general_purpose::STANDARD.decode(s) {
        return Some(b);
    }
    hex::decode(s).ok()
}

fn format_bssid_colon(bytes: &[u8]) -> Option<String> {
    if bytes.len() != 6 || bytes == [0u8; 6] || bytes == [0xFF; 6] {
        return None;
    }
    Some(format!(
        "{:02X}:{:02X}:{:02X}:{:02X}:{:02X}:{:02X}",
        bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5]
    ))
}

struct TopologyState {
    fabric_snapshot: FabricTopologySnapshot,
    controller_nodes: Vec<TopologyNodeRecord>,
    test_nodes: Vec<TopologyNodeRecord>,
    last_hash: Option<String>,
    stopped: bool,
    debounce_handle: Option<JoinHandle<()>>,
}

/// Service merging `rs-matter-controller`'s [`FabricTopologySnapshot`], [`BorderRouterRegistry`],
/// and synthetic Test Nodes into a [`NetworkTopology`], debouncing rebuilds by `2 seconds`
/// (and checking every `60 seconds`) and emitting `network_topology_updated` only when the
/// canonical SHA-256 topology hash changes.
#[derive(Clone)]
pub struct NetworkTopologyService {
    border_routers: BorderRouterRegistry,
    state: Arc<Mutex<TopologyState>>,
    topology_tx: broadcast::Sender<NetworkTopology>,
    debounce_duration: Duration,
    refresh_timeout: Duration,
    refresh_concurrency: usize,
    clock_ms: Arc<dyn Fn() -> u64 + Send + Sync>,
}

impl std::fmt::Debug for NetworkTopologyService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NetworkTopologyService")
            .field("debounce_duration", &self.debounce_duration)
            .field("refresh_timeout", &self.refresh_timeout)
            .field("refresh_concurrency", &self.refresh_concurrency)
            .finish()
    }
}

impl NetworkTopologyService {
    /// Construct a new [`NetworkTopologyService`] with default `2s` debounce, `30s` refresh timeout,
    /// and concurrency `4`.
    #[must_use]
    pub fn new(border_routers: BorderRouterRegistry) -> Self {
        Self::with_config(
            border_routers,
            Duration::from_millis(DEFAULT_TOPOLOGY_DEBOUNCE_MS),
            Duration::from_millis(DEFAULT_REFRESH_TIMEOUT_MS),
            DEFAULT_REFRESH_CONCURRENCY,
            Arc::new(current_epoch_ms),
        )
    }

    /// Construct a [`NetworkTopologyService`] with custom timing parameters and clock.
    #[must_use]
    pub fn with_config(
        border_routers: BorderRouterRegistry,
        debounce_duration: Duration,
        refresh_timeout: Duration,
        refresh_concurrency: usize,
        clock_ms: Arc<dyn Fn() -> u64 + Send + Sync>,
    ) -> Self {
        let (topology_tx, _) = broadcast::channel(64);
        Self {
            border_routers,
            state: Arc::new(Mutex::new(TopologyState {
                fabric_snapshot: FabricTopologySnapshot::default(),
                controller_nodes: Vec::new(),
                test_nodes: Vec::new(),
                last_hash: None,
                stopped: false,
                debounce_handle: None,
            })),
            topology_tx,
            debounce_duration,
            refresh_timeout,
            refresh_concurrency: refresh_concurrency.max(1),
            clock_ms,
        }
    }

    /// Subscribe to `network_topology_updated` events emitted when the canonical topology hash changes.
    #[must_use]
    pub fn subscribe(&self) -> broadcast::Receiver<NetworkTopology> {
        self.topology_tx.subscribe()
    }

    /// Return the last emitted canonical SHA-256 topology hash, if any.
    #[must_use]
    pub fn last_hash(&self) -> Option<String> {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .last_hash
            .clone()
    }

    /// Update the underlying [`FabricTopologySnapshot`] from `rs-matter-controller` and schedule a debounced rebuild.
    pub fn update_fabric_snapshot(&self, snapshot: FabricTopologySnapshot) {
        {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            st.fabric_snapshot = snapshot;
        }
        self.schedule_rebuild();
    }

    /// Update the list of real commissioned nodes and schedule a debounced rebuild.
    pub fn update_controller_nodes(&self, nodes: Vec<TopologyNodeRecord>) {
        {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            st.controller_nodes = nodes;
        }
        self.schedule_rebuild();
    }

    /// Update the list of synthetic Test Nodes from `TestNodeCommandHandler` and schedule a debounced rebuild.
    pub fn update_test_nodes(&self, test_nodes: Vec<TopologyNodeRecord>) {
        {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            st.test_nodes = test_nodes;
        }
        self.schedule_rebuild();
    }

    /// Notify that an attribute on `cluster_id` changed; schedules a rebuild only if `cluster_id` is in [`TOPOLOGY_CLUSTERS`].
    pub fn notify_attribute_changed(&self, cluster_id: u32) -> bool {
        if TOPOLOGY_CLUSTERS.contains(&cluster_id) {
            self.schedule_rebuild();
            true
        } else {
            false
        }
    }

    /// Schedule a debounced (`2s`) rebuild and emit if the SHA-256 topology hash changed.
    pub fn schedule_rebuild(&self) {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if st.stopped {
            return;
        }
        if let Some(handle) = st.debounce_handle.take() {
            handle.abort();
        }
        let delay = self.debounce_duration;
        let this = self.clone();
        if let Ok(rt) = tokio::runtime::Handle::try_current() {
            st.debounce_handle = Some(rt.spawn(async move {
                tokio::time::sleep(delay).await;
                this.rebuild_and_emit_if_changed();
            }));
        }
    }

    /// Rebuild the [`NetworkTopology`] immediately and emit `network_topology_updated` if its canonical
    /// SHA-256 hash differs from `last_hash`. Returns `(topology, emitted)`.
    pub fn rebuild_and_emit_if_changed(&self) -> (NetworkTopology, bool) {
        let topology = self.get_topology();
        let hash = hash_topology(&topology);
        let should_emit = {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if st.stopped || st.last_hash.as_deref() == Some(hash.as_str()) {
                false
            } else {
                st.last_hash = Some(hash);
                true
            }
        };
        if should_emit {
            self.topology_tx.send(topology.clone()).ok();
        }
        (topology, should_emit)
    }

    /// Refresh Thread (`THREAD_REFRESH_PATHS`) and Wi-Fi (`WIFI_REFRESH_PATHS`) diagnostic attributes
    /// across online commissioned nodes (never Test Nodes) with bounded concurrency (`4`) and timeout (`30s`),
    /// then rebuild and emit if changed.
    pub async fn refresh<R: NodeAttributeReader>(&self, reader: &Arc<R>) -> NetworkTopology {
        let online_nodes: Vec<(u64, DetectedNetworkType)> = {
            let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            st.controller_nodes
                .iter()
                .filter(|n| n.available)
                .map(|n| (n.node_id, get_network_type_from_attributes(&n.attributes)))
                .collect()
        };

        let sem = Arc::new(Semaphore::new(self.refresh_concurrency));
        let mut handles = Vec::new();

        for (node_id, net_type) in online_nodes {
            let paths: Vec<String> = match net_type {
                DetectedNetworkType::Thread => THREAD_REFRESH_PATHS
                    .iter()
                    .map(|&s| s.to_string())
                    .collect(),
                DetectedNetworkType::Wifi => {
                    WIFI_REFRESH_PATHS.iter().map(|&s| s.to_string()).collect()
                }
                _ => continue,
            };
            let sem_clone = Arc::clone(&sem);
            let reader_clone = Arc::clone(reader);
            handles.push(tokio::spawn(async move {
                let Ok(_permit) = sem_clone.acquire_owned().await else {
                    return (node_id, None);
                };
                let res = reader_clone
                    .handle_read_attributes(node_id, &paths, true)
                    .await
                    .ok();
                (node_id, res)
            }));
        }

        let refresh_timeout = self.refresh_timeout;
        let collected = match tokio::time::timeout(refresh_timeout, async {
            let mut results = Vec::with_capacity(handles.len());
            for h in &mut handles {
                if let Ok(pair) = h.await {
                    results.push(pair);
                }
            }
            results
        })
        .await
        {
            Ok(results) => results,
            Err(_) => {
                for h in &handles {
                    h.abort();
                }
                Vec::new()
            }
        };

        if !collected.is_empty() {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            for (node_id, maybe_attrs) in collected {
                if let Some(new_attrs) = maybe_attrs
                    && let Some(node) = st
                        .controller_nodes
                        .iter_mut()
                        .find(|n| n.node_id == node_id)
                {
                    for (k, v) in new_attrs {
                        node.attributes.insert(k, v);
                    }
                }
            }
        }

        let (topology, _) = self.rebuild_and_emit_if_changed();
        topology
    }

    /// Build a fresh [`NetworkTopology`] from the current [`FabricTopologySnapshot`],
    /// [`BorderRouterRegistry`], commissioned nodes, and synthetic Test Nodes without emitting.
    #[must_use]
    pub fn get_topology(&self) -> NetworkTopology {
        let collected_at = (self.clock_ms)();
        let (fabric_snap, controller_nodes, test_nodes) = {
            let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            (
                st.fabric_snapshot.clone(),
                st.controller_nodes.clone(),
                st.test_nodes.clone(),
            )
        };

        let br_list = self.border_routers.list();
        let mut br_by_ext: BTreeMap<String, BorderRouterEntry> = BTreeMap::new();
        let mut network_name_by_xp: BTreeMap<String, String> = BTreeMap::new();
        for br in &br_list {
            br_by_ext.insert(br.ext_address_hex.to_ascii_uppercase(), br.clone());
            if let (Some(xp), Some(nn)) = (&br.extended_pan_id_hex, &br.network_name) {
                network_name_by_xp.insert(xp.to_ascii_uppercase(), nn.clone());
            }
        }

        let mut nodes: Vec<NetworkTopologyNode> = Vec::new();
        let mut connections: Vec<NetworkTopologyConnection> = Vec::new();
        let mut seen_node_ids: BTreeSet<u64> = BTreeSet::new();
        let mut seen_graph_ids: BTreeSet<String> = BTreeSet::new();
        let mut ap_nodes: BTreeMap<String, NetworkTopologyNode> = BTreeMap::new();

        // 1. Incorporate correlated Thread partitions, Wi-Fi attachments, and Ethernet attachments from FabricTopologySnapshot
        for partition in &fabric_snap.thread_partitions {
            let xp_hex = hex::encode_upper(partition.extended_pan_id);
            let net_name = partition
                .network_name
                .clone()
                .or_else(|| network_name_by_xp.get(&xp_hex).cloned());

            for tnode in &partition.nodes {
                seen_node_ids.insert(tnode.node_id);
                let id = tnode.node_id.to_string();
                seen_graph_ids.insert(id.clone());
                let ext_hex = tnode.ext_address.map(|e| format!("{e:016X}"));
                nodes.push(NetworkTopologyNode {
                    id,
                    kind: "matter".to_string(),
                    network_type: "thread".to_string(),
                    node_id: Some(tnode.node_id),
                    role: map_controller_thread_role(tnode.routing_role),
                    available: Some(true),
                    is_bridge: None,
                    ext_address: ext_hex,
                    rloc16: Some(tnode.rloc16),
                    ext_pan_id: Some(xp_hex.clone()),
                    network_name: net_name.clone(),
                    ssid: None,
                    bssid: None,
                    host_name: None,
                    vendor_name: None,
                    model_name: None,
                    last_seen: None,
                });
            }

            for link in &partition.radio_links {
                let strength = lqi_to_strength(link.lqi);
                if strength == "none" {
                    continue;
                }
                let src = link.from_node_id.to_string();
                let dst = link.to_node_id.to_string();
                connections.push(NetworkTopologyConnection {
                    source: src,
                    target: dst,
                    network: "thread".to_string(),
                    strength: strength.to_string(),
                    source_to_target: Some(TopologyDirectionInfo {
                        strength: strength.to_string(),
                        lqi: Some(link.lqi),
                        rssi: link.average_rssi.or(link.last_rssi),
                    }),
                    target_to_source: None,
                    via_route_table: if link.kind == ThreadLinkKind::RouterToRouter
                        && link.path_cost.is_some()
                    {
                        Some(true)
                    } else {
                        None
                    },
                    path_cost: link.path_cost,
                });
            }

            for br_link in &partition.border_router_links {
                let strength = lqi_to_strength(br_link.lqi);
                if strength == "none" {
                    continue;
                }
                let br_ext_hex = hex::encode_upper(br_link.border_router_ext_address);
                let br_id = if let Some(comm_id) = br_link.commissioned_node_id {
                    comm_id.to_string()
                } else {
                    let ext_id = format!("br_{br_ext_hex}");
                    if seen_graph_ids.insert(ext_id.clone()) {
                        let reg_br = br_by_ext.get(&br_ext_hex);
                        nodes.push(NetworkTopologyNode {
                            id: ext_id.clone(),
                            kind: "border_router".to_string(),
                            network_type: "thread".to_string(),
                            node_id: None,
                            role: Some("router".to_string()),
                            available: None,
                            is_bridge: None,
                            ext_address: Some(br_ext_hex.clone()),
                            rloc16: Some(br_link.rloc16),
                            ext_pan_id: Some(xp_hex.clone()),
                            network_name: net_name.clone(),
                            ssid: None,
                            bssid: None,
                            host_name: reg_br
                                .and_then(|b| strip_mdns_hostname(b.hostname.as_deref())),
                            vendor_name: reg_br.and_then(|b| b.vendor_name.clone()),
                            model_name: reg_br.and_then(|b| b.model_name.clone()),
                            last_seen: reg_br.map(|b| b.last_seen),
                        });
                    }
                    ext_id
                };
                connections.push(NetworkTopologyConnection {
                    source: br_link.neighbor_node_id.to_string(),
                    target: br_id,
                    network: "thread".to_string(),
                    strength: strength.to_string(),
                    source_to_target: Some(TopologyDirectionInfo {
                        strength: strength.to_string(),
                        lqi: Some(br_link.lqi),
                        rssi: br_link.average_rssi.or(br_link.last_rssi),
                    }),
                    target_to_source: None,
                    via_route_table: None,
                    path_cost: None,
                });
            }
        }

        for wifi_ap in &fabric_snap.wifi_attachments {
            let Some(bssid_str) = format_bssid_colon(&wifi_ap.bssid) else {
                continue;
            };
            let ap_id = format!("ap_{}", bssid_str.replace(':', ""));
            ap_nodes
                .entry(ap_id.clone())
                .or_insert_with(|| NetworkTopologyNode {
                    id: ap_id.clone(),
                    kind: "wifi_ap".to_string(),
                    network_type: "wifi".to_string(),
                    node_id: None,
                    role: Some("ap".to_string()),
                    available: None,
                    is_bridge: None,
                    ext_address: None,
                    rloc16: None,
                    ext_pan_id: None,
                    network_name: Some(bssid_str.clone()),
                    ssid: None,
                    bssid: Some(bssid_str.clone()),
                    host_name: None,
                    vendor_name: None,
                    model_name: None,
                    last_seen: None,
                });

            for wnode in &wifi_ap.nodes {
                seen_node_ids.insert(wnode.node_id);
                let id = wnode.node_id.to_string();
                seen_graph_ids.insert(id.clone());
                nodes.push(NetworkTopologyNode {
                    id: id.clone(),
                    kind: "matter".to_string(),
                    network_type: "wifi".to_string(),
                    node_id: Some(wnode.node_id),
                    role: Some("station".to_string()),
                    available: Some(true),
                    is_bridge: None,
                    ext_address: None,
                    rloc16: None,
                    ext_pan_id: None,
                    network_name: None,
                    ssid: None,
                    bssid: Some(bssid_str.clone()),
                    host_name: None,
                    vendor_name: None,
                    model_name: None,
                    last_seen: None,
                });
                let strength = rssi_to_strength(Some(wnode.rssi));
                connections.push(NetworkTopologyConnection {
                    source: id,
                    target: ap_id.clone(),
                    network: "wifi".to_string(),
                    strength: strength.to_string(),
                    source_to_target: Some(TopologyDirectionInfo {
                        strength: strength.to_string(),
                        lqi: None,
                        rssi: Some(wnode.rssi),
                    }),
                    target_to_source: None,
                    via_route_table: None,
                    path_cost: None,
                });
            }
        }

        for eth in &fabric_snap.ethernet_attachments {
            seen_node_ids.insert(eth.node_id);
            let id = eth.node_id.to_string();
            seen_graph_ids.insert(id.clone());
            nodes.push(NetworkTopologyNode {
                id,
                kind: "matter".to_string(),
                network_type: "ethernet".to_string(),
                node_id: Some(eth.node_id),
                role: None,
                available: Some(true),
                is_bridge: None,
                ext_address: None,
                rloc16: None,
                ext_pan_id: None,
                network_name: None,
                ssid: None,
                bssid: None,
                host_name: None,
                vendor_name: None,
                model_name: None,
                last_seen: None,
            });
        }

        // 2. Merge remaining controller nodes and synthetic Test Nodes from their attribute maps
        for record in controller_nodes.iter().chain(test_nodes.iter()) {
            if seen_node_ids.contains(&record.node_id) {
                continue;
            }
            seen_node_ids.insert(record.node_id);
            let id = record.node_id.to_string();
            seen_graph_ids.insert(id.clone());
            let net_type = get_network_type_from_attributes(&record.attributes);
            let is_bridge = if record.is_bridge { Some(true) } else { None };

            match net_type {
                DetectedNetworkType::Thread => {
                    let role = record
                        .attributes
                        .get("0/53/1")
                        .and_then(json_as_u64)
                        .and_then(|v| u8::try_from(v).ok())
                        .and_then(map_thread_role_u8);
                    let rloc16 = record
                        .attributes
                        .get("0/53/64")
                        .and_then(json_as_u64)
                        .and_then(|v| u16::try_from(v).ok());
                    let ext_pan_id = record.attributes.get("0/53/4").and_then(|v| {
                        if let Some(u) = json_as_u64(v) {
                            Some(format!("{u:016X}"))
                        } else {
                            decode_base64_or_hex_bytes(v).map(|b| hex::encode_upper(&b))
                        }
                    });
                    let network_name = record
                        .attributes
                        .get("0/53/2")
                        .and_then(serde_json::Value::as_str)
                        .map(str::to_string)
                        .or_else(|| {
                            ext_pan_id
                                .as_ref()
                                .and_then(|xp| network_name_by_xp.get(xp).cloned())
                        });
                    nodes.push(NetworkTopologyNode {
                        id: id.clone(),
                        kind: "matter".to_string(),
                        network_type: "thread".to_string(),
                        node_id: Some(record.node_id),
                        role,
                        available: Some(record.available),
                        is_bridge,
                        ext_address: None,
                        rloc16,
                        ext_pan_id: ext_pan_id.clone(),
                        network_name: network_name.clone(),
                        ssid: None,
                        bssid: None,
                        host_name: None,
                        vendor_name: None,
                        model_name: None,
                        last_seen: None,
                    });

                    // Check neighbor table ("0/53/7") for discovered Border Routers or unknown external routers
                    if let Some(neighbors) = record
                        .attributes
                        .get("0/53/7")
                        .and_then(serde_json::Value::as_array)
                    {
                        for entry in neighbors {
                            let Some(obj) = entry.as_object() else {
                                continue;
                            };
                            let ext_addr = obj
                                .get("0")
                                .or_else(|| obj.get("extAddress"))
                                .and_then(json_as_u64)
                                .unwrap_or(0);
                            let lqi = obj
                                .get("5")
                                .or_else(|| obj.get("lqi"))
                                .and_then(json_as_u64)
                                .and_then(|v| u8::try_from(v).ok())
                                .unwrap_or(0);
                            if ext_addr == 0 || lqi == 0 {
                                continue;
                            }
                            let rssi = obj
                                .get("6")
                                .or_else(|| obj.get("averageRssi"))
                                .or_else(|| obj.get("7"))
                                .and_then(serde_json::Value::as_i64)
                                .and_then(|v| i8::try_from(v).ok());
                            let ext_hex = format!("{ext_addr:016X}");
                            let strength = lqi_to_strength(lqi).to_string();

                            if let Some(br) = br_by_ext.get(&ext_hex) {
                                let br_id = format!("br_{ext_hex}");
                                if seen_graph_ids.insert(br_id.clone()) {
                                    nodes.push(NetworkTopologyNode {
                                        id: br_id.clone(),
                                        kind: "border_router".to_string(),
                                        network_type: "thread".to_string(),
                                        node_id: None,
                                        role: Some("router".to_string()),
                                        available: None,
                                        is_bridge: None,
                                        ext_address: Some(ext_hex.clone()),
                                        rloc16: None,
                                        ext_pan_id: br
                                            .extended_pan_id_hex
                                            .clone()
                                            .or_else(|| ext_pan_id.clone()),
                                        network_name: br
                                            .network_name
                                            .clone()
                                            .or_else(|| network_name.clone()),
                                        ssid: None,
                                        bssid: None,
                                        host_name: strip_mdns_hostname(br.hostname.as_deref()),
                                        vendor_name: br.vendor_name.clone(),
                                        model_name: br.model_name.clone(),
                                        last_seen: Some(br.last_seen),
                                    });
                                }
                                connections.push(NetworkTopologyConnection {
                                    source: id.clone(),
                                    target: br_id,
                                    network: "thread".to_string(),
                                    strength: strength.clone(),
                                    source_to_target: Some(TopologyDirectionInfo {
                                        strength,
                                        lqi: Some(lqi),
                                        rssi,
                                    }),
                                    target_to_source: None,
                                    via_route_table: None,
                                    path_cost: None,
                                });
                            } else {
                                let unk_id = format!("unknown_{ext_hex}");
                                if seen_graph_ids.insert(unk_id.clone()) {
                                    nodes.push(NetworkTopologyNode {
                                        id: unk_id.clone(),
                                        kind: "thread_unknown".to_string(),
                                        network_type: "thread".to_string(),
                                        node_id: None,
                                        role: Some("router".to_string()),
                                        available: None,
                                        is_bridge: None,
                                        ext_address: Some(ext_hex),
                                        rloc16: None,
                                        ext_pan_id: ext_pan_id.clone(),
                                        network_name: network_name.clone(),
                                        ssid: None,
                                        bssid: None,
                                        host_name: None,
                                        vendor_name: None,
                                        model_name: None,
                                        last_seen: None,
                                    });
                                }
                                connections.push(NetworkTopologyConnection {
                                    source: id.clone(),
                                    target: unk_id,
                                    network: "thread".to_string(),
                                    strength: strength.clone(),
                                    source_to_target: Some(TopologyDirectionInfo {
                                        strength,
                                        lqi: Some(lqi),
                                        rssi,
                                    }),
                                    target_to_source: None,
                                    via_route_table: None,
                                    path_cost: None,
                                });
                            }
                        }
                    }
                }
                DetectedNetworkType::Wifi => {
                    let bssid = record
                        .attributes
                        .get("0/54/0")
                        .and_then(decode_base64_or_hex_bytes)
                        .and_then(|b| format_bssid_colon(&b));
                    let rssi = record
                        .attributes
                        .get("0/54/4")
                        .and_then(serde_json::Value::as_i64)
                        .and_then(|v| i8::try_from(v).ok());
                    nodes.push(NetworkTopologyNode {
                        id: id.clone(),
                        kind: "matter".to_string(),
                        network_type: "wifi".to_string(),
                        node_id: Some(record.node_id),
                        role: Some("station".to_string()),
                        available: Some(record.available),
                        is_bridge,
                        ext_address: None,
                        rloc16: None,
                        ext_pan_id: None,
                        network_name: None,
                        ssid: None,
                        bssid: bssid.clone(),
                        host_name: None,
                        vendor_name: None,
                        model_name: None,
                        last_seen: None,
                    });
                    if let Some(bssid_str) = bssid {
                        let ap_id = format!("ap_{}", bssid_str.replace(':', ""));
                        ap_nodes
                            .entry(ap_id.clone())
                            .or_insert_with(|| NetworkTopologyNode {
                                id: ap_id.clone(),
                                kind: "wifi_ap".to_string(),
                                network_type: "wifi".to_string(),
                                node_id: None,
                                role: Some("ap".to_string()),
                                available: None,
                                is_bridge: None,
                                ext_address: None,
                                rloc16: None,
                                ext_pan_id: None,
                                network_name: Some(bssid_str.clone()),
                                ssid: None,
                                bssid: Some(bssid_str),
                                host_name: None,
                                vendor_name: None,
                                model_name: None,
                                last_seen: None,
                            });
                        let strength = rssi_to_strength(rssi).to_string();
                        connections.push(NetworkTopologyConnection {
                            source: id,
                            target: ap_id,
                            network: "wifi".to_string(),
                            strength: strength.clone(),
                            source_to_target: rssi.map(|r| TopologyDirectionInfo {
                                strength,
                                lqi: None,
                                rssi: Some(r),
                            }),
                            target_to_source: None,
                            via_route_table: None,
                            path_cost: None,
                        });
                    }
                }
                other => {
                    nodes.push(NetworkTopologyNode {
                        id,
                        kind: "matter".to_string(),
                        network_type: other.as_str().to_string(),
                        node_id: Some(record.node_id),
                        role: None,
                        available: Some(record.available),
                        is_bridge,
                        ext_address: None,
                        rloc16: None,
                        ext_pan_id: None,
                        network_name: None,
                        ssid: None,
                        bssid: None,
                        host_name: None,
                        vendor_name: None,
                        model_name: None,
                        last_seen: None,
                    });
                }
            }
        }

        for (ap_id, ap_node) in ap_nodes {
            if seen_graph_ids.insert(ap_id) {
                nodes.push(ap_node);
            }
        }

        // Fold bidirectional Thread connections between the same pair into canonical (nodeA < nodeB) edges
        let mut folded_connections = Vec::new();
        let mut thread_pairs: BTreeMap<(String, String), NetworkTopologyConnection> =
            BTreeMap::new();
        for conn in connections {
            if conn.network != "thread" {
                folded_connections.push(conn);
                continue;
            }
            let (node_a, node_b, is_ab) = if conn.source <= conn.target {
                (conn.source.clone(), conn.target.clone(), true)
            } else {
                (conn.target.clone(), conn.source.clone(), false)
            };
            let entry = thread_pairs
                .entry((node_a.clone(), node_b.clone()))
                .or_insert_with(|| NetworkTopologyConnection {
                    source: node_a,
                    target: node_b,
                    network: "thread".to_string(),
                    strength: conn.strength.clone(),
                    source_to_target: None,
                    target_to_source: None,
                    via_route_table: conn.via_route_table,
                    path_cost: conn.path_cost,
                });
            entry.strength = strongest_strength(&entry.strength, &conn.strength);
            if conn.via_route_table == Some(true) {
                entry.via_route_table = Some(true);
            }
            if entry.path_cost.is_none() {
                entry.path_cost = conn.path_cost;
            }
            if is_ab {
                entry.source_to_target = conn.source_to_target;
            } else {
                entry.target_to_source = conn.source_to_target;
            }
        }
        folded_connections.extend(thread_pairs.into_values());

        NetworkTopology {
            collected_at,
            nodes,
            connections: folded_connections,
        }
    }

    /// Stop timers and background tasks on [`NetworkTopologyService`].
    pub fn stop(&self) {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        st.stopped = true;
        if let Some(handle) = st.debounce_handle.take() {
            handle.abort();
        }
    }
}
