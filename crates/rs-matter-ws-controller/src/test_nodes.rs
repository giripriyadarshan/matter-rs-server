//! In-memory synthetic Test Node handler (`TestNodeCommandHandler`).

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use rs_matter_ws_client::{INTERVIEW_VERSION, MatterNodeData, WsClientError};
use tokio::sync::broadcast;

use crate::services::{AttributesData, json_as_u64};
use crate::thread_diag::TopologyNodeRecord;

/// Starting Node ID for synthetic Test Nodes imported via `import_test_node`
/// (`0xffff_fffe_0000_0000`, Matter Temporary Local Node ID range).
pub const TEST_NODE_START: u64 = 0xffff_fffe_0000_0000;

/// Minimum Node ID routed to [`TestNodeCommandHandler`] for Python Matter Server legacy compatibility (`900_000`).
pub const LEGACY_TEST_NODE_MIN: u64 = 900_000;

/// Current interview version stamped on [`TestNodeData`].
pub const TEST_NODE_INTERVIEW_VERSION: u16 = 6;

/// Default timestamp string used when an imported diagnostic dump omits `date_commissioned` or `last_interview`.
pub const DEFAULT_TEST_NODE_TIMESTAMP: &str = "2024-01-01T00:00:00.000000";

/// Return `true` if `node_id` falls in the synthetic Test Node range (`>= LEGACY_TEST_NODE_MIN`).
#[must_use]
pub const fn is_test_node_id(node_id: u64) -> bool {
    node_id >= LEGACY_TEST_NODE_MIN
}

/// Errors returned by [`TestNodeCommandHandler`] operations.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TestNodeError {
    /// Requested Test Node ID does not exist (`ServerErrorCode::NodeNotExists = 5`).
    #[error("Node {node_id} does not exist")]
    NodeNotExists { node_id: u64 },
    /// Invalid command arguments or diagnostic dump format (`ServerErrorCode::InvalidArguments = 8`).
    #[error("{0}")]
    InvalidArguments(String),
    /// Stack error (`ServerErrorCode::SDKStackError = 7`).
    #[error("{0}")]
    StackError(String),
}

impl TestNodeError {
    /// Return the wire `ServerErrorCode` integer (`5`, `7`, or `8`).
    #[must_use]
    pub const fn error_code(&self) -> u16 {
        match self {
            Self::NodeNotExists { .. } => 5,
            Self::StackError(_) => 7,
            Self::InvalidArguments(_) => 8,
        }
    }
}

/// Synthetic node representation matching `MatterNodeData` on the WebSocket wire.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct TestNodeData {
    pub node_id: u64,
    pub date_commissioned: String,
    pub last_interview: String,
    pub interview_version: u16,
    pub available: bool,
    pub is_bridge: bool,
    pub attributes: AttributesData,
    #[serde(default)]
    pub attribute_subscriptions: Vec<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub matter_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub endpoint_parents: Option<BTreeMap<String, u16>>,
}

impl TestNodeData {
    /// The `MatterNodeData` that `/ws` serves for this Test Node, validated by
    /// `MatterNodeData::try_new` (ticket 41). It always carries [`INTERVIEW_VERSION`], and
    /// `is_bridge`, `matter_version`, and `endpoint_parents` fall back to what the attributes
    /// give. [`TestNodeCommandHandler::import_test_node`] rejects a node for which it fails, and
    /// the WebSocket controller handler serves only what it returns.
    pub fn into_matter_node_data(self) -> Result<MatterNodeData, WsClientError> {
        let is_bridge = crate::codec::is_bridge_node(&self.attributes) || self.is_bridge;
        let matter_version = self
            .matter_version
            .or_else(|| crate::codec::determine_matter_version(&self.attributes));
        let endpoint_parents = self.endpoint_parents.or_else(|| {
            let computed = crate::codec::compute_endpoint_parents(&self.attributes);
            (!computed.is_empty()).then_some(computed)
        });
        MatterNodeData::try_new(MatterNodeData {
            node_id: self.node_id,
            date_commissioned: self.date_commissioned,
            last_interview: self.last_interview,
            interview_version: INTERVIEW_VERSION,
            available: self.available,
            is_bridge,
            attributes: self.attributes,
            attribute_subscriptions: Vec::new(),
            matter_version,
            endpoint_parents,
        })
    }
}

/// Write status entry returned by [`TestNodeCommandHandler::write_attribute`].
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TestAttributeWritePath {
    #[serde(rename = "EndpointId", alias = "endpoint_id", alias = "endpointId")]
    pub endpoint_id: u16,
    #[serde(rename = "ClusterId", alias = "cluster_id", alias = "clusterId")]
    pub cluster_id: u32,
    #[serde(rename = "AttributeId", alias = "attribute_id", alias = "attributeId")]
    pub attribute_id: u32,
}

/// Status item returned by [`TestNodeCommandHandler::write_attribute`].
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TestAttributeWriteStatus {
    #[serde(rename = "Path", alias = "path")]
    pub path: TestAttributeWritePath,
    #[serde(rename = "Status", alias = "status")]
    pub status: u8,
    #[serde(
        rename = "ClusterStatus",
        alias = "cluster_status",
        skip_serializing_if = "Option::is_none"
    )]
    pub cluster_status: Option<u8>,
}

/// Single command entry in a [`TestNodeCommandHandler::batched_device_commands`] request.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct TestBatchedCommandReq {
    pub endpoint_id: u16,
    pub cluster_id: u32,
    pub command_name: String,
    #[serde(default)]
    pub payload: Option<serde_json::Value>,
}

/// Single command result in a [`TestNodeCommandHandler::batched_device_commands`] response.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct TestBatchedCommandRes {
    pub status: u8,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cluster_status: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub response: Option<serde_json::Value>,
}

/// Interaction report returned by [`TestNodeCommandHandler::read`].
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct TestInteractionReport {
    pub attributes: AttributesData,
    pub events: Vec<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attribute_status: Option<BTreeMap<String, serde_json::Value>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event_status: Option<BTreeMap<String, serde_json::Value>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data_versions: Option<BTreeMap<String, u32>>,
}

/// Fabric entry returned by [`TestNodeCommandHandler::get_matter_fabrics`].
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TestMatterFabricData {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fabric_id: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vendor_id: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fabric_index: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fabric_label: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vendor_name: Option<String>,
}

/// Event notification emitted by [`TestNodeCommandHandler`].
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "event", content = "data")]
pub enum TestNodeEvent {
    #[serde(rename = "node_added")]
    NodeAdded(TestNodeData),
    #[serde(rename = "node_updated")]
    NodeUpdated(TestNodeData),
    #[serde(rename = "attribute_updated")]
    AttributeUpdated((u64, String, serde_json::Value)),
    #[serde(rename = "node_removed")]
    NodeRemoved(u64),
}

fn determine_matter_version(attributes: &AttributesData) -> Option<String> {
    if let Some(spec) = attributes.get("0/40/21").and_then(json_as_u64)
        && spec > 0
    {
        let major = (spec >> 24) & 0xFF;
        let minor = (spec >> 16) & 0xFF;
        let patch = (spec >> 8) & 0xFF;
        return Some(format!("{major}.{minor}.{patch}"));
    }
    if let Some(dm_rev) = attributes.get("0/40/0").and_then(json_as_u64) {
        if dm_rev <= 16 {
            return Some("<1.2.0".to_string());
        } else if dm_rev == 17 {
            return Some("1.2.0".to_string());
        }
    }
    None
}

fn compute_is_bridge(attributes: &AttributesData) -> bool {
    for (path, val) in attributes {
        if !path.ends_with("/29/0") {
            continue;
        }
        let Some(arr) = val.as_array() else {
            continue;
        };
        for item in arr {
            let Some(obj) = item.as_object() else {
                continue;
            };
            let dt = obj
                .get("0")
                .or_else(|| obj.get("deviceType"))
                .or_else(|| obj.get("type"))
                .and_then(json_as_u64);
            if dt == Some(0x000e) || dt == Some(0x0013) {
                return true;
            }
        }
    }
    false
}

fn parse_wildcard_segment_u16(seg: &str) -> Result<Option<u16>, TestNodeError> {
    let trimmed = seg.trim();
    if trimmed == "*" {
        return Ok(None);
    }
    let val = trimmed.parse::<u16>().map_err(|_| {
        TestNodeError::InvalidArguments(format!("Invalid endpoint segment `{seg}`"))
    })?;
    if val == 0xFFFF {
        Ok(None)
    } else {
        Ok(Some(val))
    }
}

fn parse_wildcard_segment_u32(seg: &str) -> Result<Option<u32>, TestNodeError> {
    let trimmed = seg.trim();
    if trimmed == "*" {
        return Ok(None);
    }
    let val = trimmed.parse::<u32>().map_err(|_| {
        TestNodeError::InvalidArguments(format!("Invalid cluster/attribute segment `{seg}`"))
    })?;
    if val == 0xFFFF_FFFF {
        Ok(None)
    } else {
        Ok(Some(val))
    }
}

type WildcardAttributePathSegments = (Option<u16>, Option<u32>, Option<u32>);

fn parse_wildcard_attribute_path(
    path: &str,
) -> Result<WildcardAttributePathSegments, TestNodeError> {
    let mut parts = path.split('/');
    let ep_str = parts
        .next()
        .ok_or_else(|| TestNodeError::InvalidArguments(format!("Malformed path `{path}`")))?;
    let cl_str = parts
        .next()
        .ok_or_else(|| TestNodeError::InvalidArguments(format!("Malformed path `{path}`")))?;
    let at_str = parts
        .next()
        .ok_or_else(|| TestNodeError::InvalidArguments(format!("Malformed path `{path}`")))?;
    if parts.next().is_some() {
        return Err(TestNodeError::InvalidArguments(format!(
            "Malformed path `{path}`: expected 3 segments"
        )));
    }
    Ok((
        parse_wildcard_segment_u16(ep_str)?,
        parse_wildcard_segment_u32(cl_str)?,
        parse_wildcard_segment_u32(at_str)?,
    ))
}

fn extract_node_values_from_collection(val: &serde_json::Value) -> Option<Vec<serde_json::Value>> {
    if let Some(arr) = val.as_array() {
        return Some(arr.clone());
    }
    if let Some(obj) = val.as_object() {
        return Some(obj.values().cloned().collect());
    }
    None
}

fn extract_dump_nodes(root: &serde_json::Value) -> Result<Vec<serde_json::Value>, TestNodeError> {
    if let Some(data) = root.get("data") {
        if let Some(node) = data.get("node")
            && node.is_object()
        {
            return Ok(vec![node.clone()]);
        }
        if let Some(server) = data.get("server")
            && let Some(nodes_val) = server.get("nodes")
            && let Some(list) = extract_node_values_from_collection(nodes_val)
            && !list.is_empty()
        {
            return Ok(list);
        }
        if let Some(nodes_val) = data.get("nodes")
            && let Some(list) = extract_node_values_from_collection(nodes_val)
            && !list.is_empty()
        {
            return Ok(list);
        }
    }
    // Also support top-level single node object or top-level `nodes` map/array
    if let Some(nodes_val) = root.get("nodes")
        && let Some(list) = extract_node_values_from_collection(nodes_val)
        && !list.is_empty()
    {
        return Ok(list);
    }
    if root
        .get("attributes")
        .is_some_and(serde_json::Value::is_object)
    {
        return Ok(vec![root.clone()]);
    }
    Err(TestNodeError::InvalidArguments(
        "Invalid dump format: cannot find node data".to_string(),
    ))
}

fn vendor_name_for_id(vendor_id: u16) -> Option<String> {
    match vendor_id {
        0x115f => Some("Aqara".to_string()),
        0x117c => Some("IKEA of Sweden".to_string()),
        0x120b => Some("Heiman".to_string()),
        0x122f => Some("Inovelli".to_string()),
        0x125d => Some("Neo".to_string()),
        0x130a => Some("Eve Systems".to_string()),
        0x130d => Some("ThirdReality".to_string()),
        0x1312 => Some("Yeelight".to_string()),
        0x1334 => Some("TCL".to_string()),
        0x1349 => Some("Apple Inc.".to_string()),
        0x1534 => Some("WAGO".to_string()),
        0x6006 => Some("Google LLC".to_string()),
        0xfff1 => Some("Test Vendor #1".to_string()),
        _ => None,
    }
}

/// In-memory command handler for synthetic Test Nodes imported via `import_test_node`.
#[derive(Clone)]
pub struct TestNodeCommandHandler {
    nodes: Arc<Mutex<BTreeMap<u64, TestNodeData>>>,
    event_tx: broadcast::Sender<TestNodeEvent>,
}

impl std::fmt::Debug for TestNodeCommandHandler {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let count = self.nodes.lock().unwrap_or_else(|e| e.into_inner()).len();
        f.debug_struct("TestNodeCommandHandler")
            .field("test_node_count", &count)
            .finish()
    }
}

impl Default for TestNodeCommandHandler {
    fn default() -> Self {
        Self::new()
    }
}

impl TestNodeCommandHandler {
    /// Create an empty [`TestNodeCommandHandler`].
    #[must_use]
    pub fn new() -> Self {
        let (event_tx, _) = broadcast::channel(128);
        Self {
            nodes: Arc::new(Mutex::new(BTreeMap::new())),
            event_tx,
        }
    }

    /// Check whether `node_id` is in the synthetic Test Node range (`>= 900_000`).
    #[must_use]
    pub const fn is_test_node_id(node_id: u64) -> bool {
        is_test_node_id(node_id)
    }

    /// Subscribe to [`TestNodeEvent`] notifications (`node_added`, `node_updated`, `attribute_updated`, `node_removed`).
    #[must_use]
    pub fn subscribe_events(&self) -> broadcast::Receiver<TestNodeEvent> {
        self.event_tx.subscribe()
    }

    /// Return the number of currently imported Test Nodes.
    #[must_use]
    pub fn node_count(&self) -> usize {
        self.nodes.lock().unwrap_or_else(|e| e.into_inner()).len()
    }

    /// Return `true` if `node_id` is currently stored in this handler.
    #[must_use]
    pub fn has_node(&self, node_id: u64) -> bool {
        self.nodes
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains_key(&node_id)
    }

    /// Return all stored Test Node IDs in ascending order.
    #[must_use]
    pub fn get_node_ids(&self) -> Vec<u64> {
        self.nodes
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .keys()
            .copied()
            .collect()
    }

    /// Export all Test Nodes as [`TopologyNodeRecord`]s for [`crate::thread_diag::NetworkTopologyService`].
    #[must_use]
    pub fn topology_records(&self) -> Vec<TopologyNodeRecord> {
        let guard = self.nodes.lock().unwrap_or_else(|e| e.into_inner());
        guard
            .values()
            .map(|n| TopologyNodeRecord {
                node_id: n.node_id,
                available: n.available,
                is_bridge: n.is_bridge,
                attributes: n.attributes.clone(),
            })
            .collect()
    }

    /// Parse a Home Assistant or Python Matter Server diagnostic JSON `dump`, assign sequential
    /// Node IDs starting at [`TEST_NODE_START`] (`0xffff_fffe_0000_0000`), store the nodes in memory,
    /// emit `node_added` for each, and return the assigned Node IDs.
    ///
    /// A node whose `MatterNodeData` ([`TestNodeData::into_matter_node_data`]) breaks an invariant
    /// fails the whole dump with `InvalidArguments` before any node of it is stored, so `/ws` never
    /// serves a Test Node that `MatterWsClient` rejects (ticket 41).
    pub fn import_test_node(&self, dump: &str) -> Result<Vec<u64>, TestNodeError> {
        let root: serde_json::Value = serde_json::from_str(dump).map_err(|e| {
            TestNodeError::InvalidArguments(format!("Invalid JSON diagnostic dump: {e}"))
        })?;
        let raw_nodes = extract_dump_nodes(&root)?;

        let mut assigned_ids = Vec::with_capacity(raw_nodes.len());
        let mut added_events = Vec::with_capacity(raw_nodes.len());

        {
            let mut guard = self.nodes.lock().unwrap_or_else(|e| e.into_inner());
            let mut next_id = TEST_NODE_START;
            for &existing_id in guard.keys() {
                if existing_id >= next_id {
                    next_id = existing_id.saturating_add(1);
                }
            }

            for (entry, raw_node) in raw_nodes.into_iter().enumerate() {
                let Some(obj) = raw_node.as_object() else {
                    return Err(TestNodeError::InvalidArguments(
                        "Invalid dump format: node entry must be a JSON object".to_string(),
                    ));
                };
                let Some(attrs_obj) = obj.get("attributes").and_then(serde_json::Value::as_object)
                else {
                    return Err(TestNodeError::InvalidArguments(
                        "Invalid dump format: node entry is missing attributes object".to_string(),
                    ));
                };

                let mut attributes = AttributesData::new();
                for (k, v) in attrs_obj {
                    attributes.insert(k.clone(), v.clone());
                }

                let date_commissioned = obj
                    .get("date_commissioned")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or(DEFAULT_TEST_NODE_TIMESTAMP)
                    .to_string();
                let last_interview = obj
                    .get("last_interview")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or(DEFAULT_TEST_NODE_TIMESTAMP)
                    .to_string();
                let interview_version = obj
                    .get("interview_version")
                    .and_then(json_as_u64)
                    .and_then(|v| u16::try_from(v).ok())
                    .unwrap_or(TEST_NODE_INTERVIEW_VERSION);
                let available = obj
                    .get("available")
                    .and_then(serde_json::Value::as_bool)
                    .unwrap_or(true);
                let is_bridge = obj
                    .get("is_bridge")
                    .and_then(serde_json::Value::as_bool)
                    .unwrap_or_else(|| compute_is_bridge(&attributes));
                let matter_version = obj
                    .get("matter_version")
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_string)
                    .or_else(|| determine_matter_version(&attributes));
                let endpoint_parents = obj
                    .get("endpoint_parents")
                    .and_then(serde_json::Value::as_object)
                    .map(|ep_map| {
                        let mut out = BTreeMap::new();
                        for (k, v) in ep_map {
                            if let Some(parent_ep) =
                                json_as_u64(v).and_then(|u| u16::try_from(u).ok())
                            {
                                out.insert(k.clone(), parent_ep);
                            }
                        }
                        out
                    });

                let node_id = next_id;
                next_id = next_id.saturating_add(1);

                let test_node = TestNodeData {
                    node_id,
                    date_commissioned,
                    last_interview,
                    interview_version,
                    available,
                    is_bridge,
                    attributes,
                    attribute_subscriptions: Vec::new(),
                    matter_version,
                    endpoint_parents,
                };

                if let Err(invariant) = test_node.clone().into_matter_node_data() {
                    return Err(TestNodeError::InvalidArguments(format!(
                        "Invalid dump format: node entry {entry} cannot be served: {invariant}"
                    )));
                }
                assigned_ids.push(node_id);
                added_events.push(test_node);
            }

            for test_node in &added_events {
                guard.insert(test_node.node_id, test_node.clone());
            }
        }

        for node in added_events {
            self.event_tx.send(TestNodeEvent::NodeAdded(node)).ok();
        }

        Ok(assigned_ids)
    }

    /// Return all imported Test Nodes, optionally filtered to `available == true`.
    #[must_use]
    pub fn get_nodes(&self, only_available: bool) -> Vec<TestNodeData> {
        let guard = self.nodes.lock().unwrap_or_else(|e| e.into_inner());
        guard
            .values()
            .filter(|n| !only_available || n.available)
            .cloned()
            .collect()
    }

    /// Return a single Test Node by `node_id` (`ServerErrorCode::NodeNotExists` if absent).
    pub fn get_node(&self, node_id: u64) -> Result<TestNodeData, TestNodeError> {
        let guard = self.nodes.lock().unwrap_or_else(|e| e.into_inner());
        guard
            .get(&node_id)
            .cloned()
            .ok_or(TestNodeError::NodeNotExists { node_id })
    }

    /// Re-interview a Test Node in memory (emitting `node_updated`).
    pub fn interview_node(&self, node_id: u64) -> Result<(), TestNodeError> {
        let updated = {
            let mut guard = self.nodes.lock().unwrap_or_else(|e| e.into_inner());
            let node = guard
                .get_mut(&node_id)
                .ok_or(TestNodeError::NodeNotExists { node_id })?;
            node.interview_version = TEST_NODE_INTERVIEW_VERSION;
            node.clone()
        };
        self.event_tx.send(TestNodeEvent::NodeUpdated(updated)).ok();
        Ok(())
    }

    /// Read one or more Attribute Paths from a Test Node, expanding `"*"` (and `0xFFFF` / `0xFFFFFFFF`) wildcards.
    pub fn read_attribute(
        &self,
        node_id: u64,
        attribute_paths: &[String],
        _fabric_filtered: Option<bool>,
    ) -> Result<AttributesData, TestNodeError> {
        let node = self.get_node(node_id)?;
        let mut result = AttributesData::new();

        for path in attribute_paths {
            let (ep_filter, cl_filter, at_filter) = parse_wildcard_attribute_path(path)?;
            if ep_filter.is_some() && cl_filter.is_some() && at_filter.is_some() {
                if let Some(val) = node.attributes.get(path) {
                    result.insert(path.clone(), val.clone());
                }
            } else {
                for (attr_path, val) in &node.attributes {
                    let Ok((Some(ep), Some(cl), Some(at))) =
                        parse_wildcard_attribute_path(attr_path)
                    else {
                        continue;
                    };
                    if ep_filter.is_none_or(|f| f == ep)
                        && cl_filter.is_none_or(|f| f == cl)
                        && at_filter.is_none_or(|f| f == at)
                    {
                        result.insert(attr_path.clone(), val.clone());
                    }
                }
            }
        }

        Ok(result)
    }

    /// Write an attribute to a Test Node in memory, updating its cached attribute value,
    /// emitting `attribute_updated` and `node_updated`, and returning a success write status list.
    pub fn write_attribute(
        &self,
        node_id: u64,
        attribute_path: &str,
        value: serde_json::Value,
    ) -> Result<Vec<TestAttributeWriteStatus>, TestNodeError> {
        let (ep_opt, cl_opt, at_opt) = parse_wildcard_attribute_path(attribute_path)?;
        let Some(endpoint_id) = ep_opt else {
            return Err(TestNodeError::InvalidArguments(
                "write_attribute to a test node needs a specific endpoint".to_string(),
            ));
        };
        let Some(cluster_id) = cl_opt else {
            return Err(TestNodeError::InvalidArguments(
                "write_attribute requires a concrete cluster_id".to_string(),
            ));
        };
        let Some(attribute_id) = at_opt else {
            return Err(TestNodeError::InvalidArguments(
                "write_attribute requires a concrete attribute_id".to_string(),
            ));
        };

        let canonical_path = format!("{endpoint_id}/{cluster_id}/{attribute_id}");
        let updated_node = {
            let mut guard = self.nodes.lock().unwrap_or_else(|e| e.into_inner());
            let node = guard
                .get_mut(&node_id)
                .ok_or(TestNodeError::NodeNotExists { node_id })?;
            node.attributes
                .insert(canonical_path.clone(), value.clone());
            node.clone()
        };

        self.event_tx
            .send(TestNodeEvent::AttributeUpdated((
                node_id,
                canonical_path,
                value,
            )))
            .ok();
        self.event_tx
            .send(TestNodeEvent::NodeUpdated(updated_node))
            .ok();

        Ok(vec![TestAttributeWriteStatus {
            path: TestAttributeWritePath {
                endpoint_id,
                cluster_id,
                attribute_id,
            },
            status: 0,
            cluster_status: None,
        }])
    }

    /// Handle a `device_command` invocation on a Test Node (verifying existence and returning `null`).
    pub fn device_command(
        &self,
        node_id: u64,
        _endpoint_id: Option<u16>,
        _cluster_id: u32,
        _command_name: &str,
        _payload: &serde_json::Value,
    ) -> Result<serde_json::Value, TestNodeError> {
        if !self.has_node(node_id) {
            return Err(TestNodeError::NodeNotExists { node_id });
        }
        Ok(serde_json::Value::Null)
    }

    /// Handle `batched_device_commands` on a Test Node, returning `status: 0` (`SUCCESS`) for each command.
    pub fn batched_device_commands(
        &self,
        node_id: u64,
        commands: &[TestBatchedCommandReq],
    ) -> Result<Vec<TestBatchedCommandRes>, TestNodeError> {
        if !self.has_node(node_id) {
            return Err(TestNodeError::NodeNotExists { node_id });
        }
        if commands.is_empty() {
            return Err(TestNodeError::InvalidArguments(
                "batched_device_commands requires at least one command".to_string(),
            ));
        }
        Ok(commands
            .iter()
            .map(|_| TestBatchedCommandRes {
                status: 0,
                cluster_status: None,
                response: None,
            })
            .collect())
    }

    /// Handle a raw `read` command on a Test Node.
    pub fn read(
        &self,
        node_id: u64,
        attribute_paths: &[String],
        fabric_filtered: Option<bool>,
    ) -> Result<TestInteractionReport, TestNodeError> {
        let attributes = self.read_attribute(node_id, attribute_paths, fabric_filtered)?;
        Ok(TestInteractionReport {
            attributes,
            events: Vec::new(),
            attribute_status: None,
            event_status: None,
            data_versions: None,
        })
    }

    /// Ping a Test Node, returning `{"0.0.0.0": true, "::1": true}`.
    pub fn ping_node(
        &self,
        node_id: u64,
        _attempts: Option<u32>,
    ) -> Result<BTreeMap<String, bool>, TestNodeError> {
        if !self.has_node(node_id) {
            return Err(TestNodeError::NodeNotExists { node_id });
        }
        let mut map = BTreeMap::new();
        map.insert("0.0.0.0".to_string(), true);
        map.insert("::1".to_string(), true);
        Ok(map)
    }

    /// Return synthetic IP addresses for a Test Node (`["0.0.0.0", "::1"]`).
    pub fn get_node_ip_addresses(
        &self,
        node_id: u64,
        _prefer_cache: Option<bool>,
        _scoped: Option<bool>,
    ) -> Result<Vec<String>, TestNodeError> {
        if !self.has_node(node_id) {
            return Err(TestNodeError::NodeNotExists { node_id });
        }
        Ok(vec!["0.0.0.0".to_string(), "::1".to_string()])
    }

    /// Read `OperationalCredentials.Fabrics` (`"0/62/1"`) from a Test Node's attributes.
    pub fn get_matter_fabrics(
        &self,
        node_id: u64,
    ) -> Result<Vec<TestMatterFabricData>, TestNodeError> {
        let node = self.get_node(node_id)?;
        let Some(fabrics_val) = node.attributes.get("0/62/1") else {
            return Ok(Vec::new());
        };
        let Some(arr) = fabrics_val.as_array() else {
            return Ok(Vec::new());
        };
        let mut fabrics = Vec::with_capacity(arr.len());
        for entry in arr {
            let Some(obj) = entry.as_object() else {
                continue;
            };
            let vendor_id = obj
                .get("2")
                .or_else(|| obj.get("vendorId"))
                .or_else(|| obj.get("vendor_id"))
                .and_then(json_as_u64)
                .and_then(|v| u16::try_from(v).ok());
            let fabric_id = obj
                .get("3")
                .or_else(|| obj.get("fabricId"))
                .or_else(|| obj.get("fabric_id"))
                .and_then(json_as_u64);
            let fabric_label = obj
                .get("5")
                .or_else(|| obj.get("label"))
                .or_else(|| obj.get("fabric_label"))
                .and_then(serde_json::Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let fabric_index = obj
                .get("254")
                .or_else(|| obj.get("fabricIndex"))
                .or_else(|| obj.get("fabric_index"))
                .and_then(json_as_u64)
                .and_then(|v| u8::try_from(v).ok());
            let vendor_name = vendor_id.and_then(vendor_name_for_id);
            fabrics.push(TestMatterFabricData {
                fabric_id,
                vendor_id,
                fabric_index,
                fabric_label,
                vendor_name,
            });
        }
        Ok(fabrics)
    }

    /// Remove a Test Node from memory and emit `node_removed`.
    pub fn remove_node(&self, node_id: u64) -> Result<(), TestNodeError> {
        let removed = self
            .nodes
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&node_id);
        if removed.is_none() {
            return Err(TestNodeError::NodeNotExists { node_id });
        }
        self.event_tx.send(TestNodeEvent::NodeRemoved(node_id)).ok();
        Ok(())
    }
}
