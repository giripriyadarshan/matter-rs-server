//! The `node_updated` debounce of `WebSocketControllerHandler` (ticket 43, ADR-0002 Architectural
//! Guardrail 3), after matterjs-server: a change of a Commissioned Node's structure or
//! BasicInformation reaches every WebSocket Session as one `node_updated`, built when it falls
//! due, [`NODE_UPDATED_DEBOUNCE_MS`] after the node's last AttributeCache update and at most
//! [`NODE_UPDATED_MAX_DEFERRAL_MS`] after the first change. `endpoint_added` follows a
//! `node_updated` that newly serves an endpoint, and `endpoint_removed` goes out at once. A
//! `node_updated` that the handler sends at once (`interview_node`, `register_icd`, and
//! `unregister_icd`) takes over the node's pending one.
//!
//! The reference behavior is matterjs-server's (`matter-js/matterjs-server@0bd06f2`):
//! `packages/ws-controller/src/controller/applyAttributeChange.ts` (lines 18-63) decides which
//! changes need a full refresh, and `ControllerCommandHandler.ts` (lines 179-183, 619-628,
//! 913-939, and 995-1098) debounces the refresh per node and orders the endpoint events.

use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use rs_matter_controller::rs_matter::dm::clusters::decl::{
    BASIC_INFORMATION_CLUSTER_ID, BRIDGED_DEVICE_BASIC_INFORMATION_CLUSTER_ID,
};
use rs_matter_controller::subscription::{
    AttributeCache, AttributeUpdate, DESCRIPTOR_ATTR_PARTS_LIST, DESCRIPTOR_CLUSTER_ID,
};
use rs_matter_ws_client::{
    AttributePath, AttributesData, EndpointEventData, EventMessage, EventName, MatterNodeData,
};
use serde::Deserialize;
use tokio::sync::watch;
use tokio::time::MissedTickBehavior;

use crate::codec::{
    GLOBAL_ATTR_ACCEPTED_COMMAND_LIST, GLOBAL_ATTR_ATTRIBUTE_LIST, GLOBAL_ATTR_CLUSTER_REVISION,
    GLOBAL_ATTR_FEATURE_MAP,
};
use crate::handler::ServerCommandError;
use crate::session::{NODE_UPDATED_DEBOUNCE_MS, NODE_UPDATED_MAX_DEFERRAL_MS};
use crate::test_nodes::is_test_node_id;

/// NodeLabel, attribute `0x0005` of both BasicInformation clusters.
const NODE_LABEL_ATTRIBUTE_ID: u32 = 0x0005;

/// Interval (`100` ms) at which the handler's flush task sends every debounced `node_updated`
/// that has fallen due, so one goes out at most this long after its due time.
pub const NODE_UPDATED_FLUSH_INTERVAL_MS: u64 = 100;

/// Whether a change of attribute `attribute_id` of cluster `cluster_id` changes the shape of a
/// Commissioned Node, so that clients need its whole `MatterNodeData` again (ticket 43).
///
/// The rule is matterjs-server's `describesNodeStructure`
/// (`packages/ws-controller/src/controller/applyAttributeChange.ts` at
/// `matter-js/matterjs-server@0bd06f2`, lines 18-46): every BasicInformation and
/// BridgedDeviceBasicInformation attribute but NodeLabel; the Descriptor DeviceTypeList,
/// ServerList, ClientList, and PartsList; and the ClusterRevision, FeatureMap, AttributeList, and
/// AcceptedCommandList of any cluster.
#[must_use]
pub const fn is_node_structure_attribute(cluster_id: u32, attribute_id: u32) -> bool {
    match cluster_id {
        BASIC_INFORMATION_CLUSTER_ID | BRIDGED_DEVICE_BASIC_INFORMATION_CLUSTER_ID
            if attribute_id != NODE_LABEL_ATTRIBUTE_ID =>
        {
            true
        }
        DESCRIPTOR_CLUSTER_ID if attribute_id <= DESCRIPTOR_ATTR_PARTS_LIST => true,
        _ => matches!(
            attribute_id,
            GLOBAL_ATTR_ACCEPTED_COMMAND_LIST
                | GLOBAL_ATTR_ATTRIBUTE_LIST
                | GLOBAL_ATTR_FEATURE_MAP
                | GLOBAL_ATTR_CLUSTER_REVISION
        ),
    }
}

/// When the pending `node_updated` of a Commissioned Node first marked at `first_marked_at_ms`
/// falls due after a report of the node at `now_ms`: [`NODE_UPDATED_DEBOUNCE_MS`] after `now_ms`,
/// but no later than [`NODE_UPDATED_MAX_DEFERRAL_MS`] after the first mark (ticket 43).
#[must_use]
pub const fn next_node_updated_due_ms(first_marked_at_ms: u64, now_ms: u64) -> u64 {
    let debounced = now_ms.saturating_add(NODE_UPDATED_DEBOUNCE_MS);
    let deadline = first_marked_at_ms.saturating_add(NODE_UPDATED_MAX_DEFERRAL_MS);
    if debounced < deadline {
        debounced
    } else {
        deadline
    }
}

/// The endpoint that `key`, an Attribute Path key of `MatterNodeData.attributes`, names, or
/// `None` when it names the wildcard endpoint ([`AttributePath::WILDCARD_ENDPOINT`]) or does not
/// parse as an Attribute Path.
fn key_endpoint(key: &str) -> Option<u16> {
    AttributePath::parse(key).ok()?.endpoint_id()
}

/// The endpoints that `attributes`, a `MatterNodeData.attributes`, serves.
fn served_endpoints(attributes: &AttributesData) -> BTreeSet<u16> {
    attributes
        .keys()
        .filter_map(|key| key_endpoint(key))
        .collect()
}

/// Keep in `attributes` only the Attribute Paths of endpoint `0` and of the endpoints that
/// `parts_list`, the PartsList of the root node endpoint, lists (ticket 43). A key on the wildcard
/// endpoint ([`AttributePath::WILDCARD_ENDPOINT`], `65535`) and a key that does not parse as an
/// Attribute Path stay, so that the invariant of `MatterNodeData` still leaves a node with such
/// corrupt stored data out (ticket 41) instead of this rule hiding the corruption.
pub fn retain_parts_list_endpoints(attributes: &mut AttributesData, parts_list: &[u16]) {
    attributes.retain(|key, _| match key_endpoint(key) {
        None | Some(0) => true,
        Some(endpoint_id) => parts_list.contains(&endpoint_id),
    });
}

/// The serve-time rule of ticket 43: when the Attribute Cache holds a well-formed root PartsList
/// (`0/29/3`, a list of endpoint IDs) for `node_id`, keep only endpoint `0` and the endpoints it
/// lists in `attributes` (see [`retain_parts_list_endpoints`]); otherwise change nothing.
/// Upstream keeps the records and attributes of an endpoint that left the PartsList, and a client
/// adds back an endpoint that any later `MatterNodeData` carries, so without this rule an endpoint
/// announced as removed would return.
pub(crate) fn serve_cached_parts_list_endpoints(
    cache: &AttributeCache,
    node_id: u64,
    attributes: &mut AttributesData,
) {
    let parts_list = cache
        .get_cached_tlv(
            node_id,
            0,
            DESCRIPTOR_CLUSTER_ID,
            DESCRIPTOR_ATTR_PARTS_LIST,
        )
        .and_then(|tlv| tlv.as_u16_list().ok());
    if let Some(parts_list) = parts_list {
        retain_parts_list_endpoints(attributes, &parts_list);
    }
}

/// `endpoint_added` or `endpoint_removed` for `endpoint_id` of `node_id`.
fn endpoint_event(event: EventName, node_id: u64, endpoint_id: u16) -> Option<EventMessage> {
    let data = serde_json::to_value(EndpointEventData {
        node_id,
        endpoint_id,
    })
    .ok()?;
    EventMessage::try_new(event, data).ok()
}

/// The `MatterNodeData` that a `node_added` or `node_updated` event carries, when the event is
/// about a Commissioned Node: Test Nodes are not debounced.
fn commissioned_node_data(event: &EventMessage) -> Option<MatterNodeData> {
    MatterNodeData::deserialize(&event.data)
        .ok()
        .filter(|node| !is_test_node_id(node.node_id))
}

/// The Node ID that a `node_removed` event carries.
fn removed_node_id(event: &EventMessage) -> Option<u64> {
    u64::deserialize(&event.data).ok()
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A pending `node_updated`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct PendingNodeUpdated {
    first_marked_at_ms: u64,
    due_at_ms: u64,
}

/// The per-node `node_updated` debounce over an explicit clock (ticket 43): which Commissioned
/// Nodes have a pending `node_updated`, and when each falls due. Every method takes the current
/// time in milliseconds, so the debounce runs the same under a test's clock as under the
/// handler's.
#[derive(Debug, Clone, Default)]
pub struct NodeUpdatedDebounce {
    pending: BTreeMap<u64, PendingNodeUpdated>,
}

impl NodeUpdatedDebounce {
    /// An empty debounce.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Mark `node_id` for a `node_updated` at `now_ms`. A node without a pending one falls due
    /// [`NODE_UPDATED_DEBOUNCE_MS`] later, and a pending one is extended as by [`Self::extend`].
    /// Returns whether `node_id` had no pending `node_updated` before.
    pub fn mark(&mut self, node_id: u64, now_ms: u64) -> bool {
        if self.extend(node_id, now_ms) {
            return false;
        }
        self.pending.insert(
            node_id,
            PendingNodeUpdated {
                first_marked_at_ms: now_ms,
                due_at_ms: next_node_updated_due_ms(now_ms, now_ms),
            },
        );
        true
    }

    /// Defer the pending `node_updated` of `node_id`, if any, because a report of the node
    /// arrived at `now_ms`, as [`next_node_updated_due_ms`] says. Returns whether `node_id` had a
    /// pending `node_updated`.
    pub fn extend(&mut self, node_id: u64, now_ms: u64) -> bool {
        let Some(pending) = self.pending.get_mut(&node_id) else {
            return false;
        };
        pending.due_at_ms = next_node_updated_due_ms(pending.first_marked_at_ms, now_ms);
        true
    }

    /// When the pending `node_updated` of `node_id` falls due, if it has one.
    #[must_use]
    pub fn due_at_ms(&self, node_id: u64) -> Option<u64> {
        self.pending.get(&node_id).map(|pending| pending.due_at_ms)
    }

    /// Remove and return, in ascending order, every node whose `node_updated` falls due at or
    /// before `now_ms`.
    pub fn take_due(&mut self, now_ms: u64) -> Vec<u64> {
        let mut due = Vec::new();
        self.pending.retain(|&node_id, pending| {
            let waiting = pending.due_at_ms > now_ms;
            if !waiting {
                due.push(node_id);
            }
            waiting
        });
        due
    }

    /// Remove the pending `node_updated` of `node_id`, due or not, as a `node_updated` that the
    /// handler sends at once takes it over. Returns whether it had one.
    pub fn take(&mut self, node_id: u64) -> bool {
        self.pending.remove(&node_id).is_some()
    }

    /// The number of Commissioned Nodes with a pending `node_updated`.
    #[must_use]
    pub fn pending_count(&self) -> usize {
        self.pending.len()
    }
}

/// What the WebSocket Sessions hold of one Commissioned Node (ticket 43).
#[derive(Debug, Default)]
struct SentNode {
    /// The endpoints that clients hold: every endpoint that a `node_added` or `node_updated` they
    /// were sent carried, less those announced as removed since. A client's node model drops an
    /// endpoint only on `endpoint_removed` (matter-python-client 1.5.5, `MatterNode.update` and
    /// `MatterNode._remove_endpoint`).
    endpoints: BTreeSet<u16>,
    /// The latest known value of each structure attribute, by Attribute Path: the one a frame
    /// carried, or the one the AttributeCache bridge observed since.
    values: BTreeMap<String, serde_json::Value>,
    /// How many `node_added` and `node_updated` frames of the node went out, so that a flush can
    /// tell that another one went out while it built its own.
    frames_sent: u64,
}

impl SentNode {
    /// Record a `node_added` or `node_updated` frame that carried `attributes`: its endpoints join
    /// those that clients hold, and its structure attribute values become the latest known ones.
    fn record_frame(&mut self, attributes: &AttributesData) {
        self.frames_sent = self.frames_sent.wrapping_add(1);
        self.endpoints.extend(served_endpoints(attributes));
        for (key, value) in attributes {
            let structure_attribute = AttributePath::parse_concrete(key).is_ok_and(|path| {
                matches!(
                    (path.cluster_id(), path.attribute_id()),
                    (Some(cluster_id), Some(attribute_id))
                        if is_node_structure_attribute(cluster_id, attribute_id)
                )
            });
            if structure_attribute {
                self.values.insert(key.clone(), value.clone());
            }
        }
    }

    /// Whether `attributes` serves the latest known value of every structure attribute that it
    /// holds, so that a `MatterNodeData` with `attributes` includes every structure change
    /// observed so far.
    fn includes_known_changes(&self, attributes: &AttributesData) -> bool {
        self.values
            .iter()
            .all(|(key, value)| attributes.get(key).is_none_or(|served| served == value))
    }

    /// Forget `endpoint_id`, which clients were told is removed.
    fn forget_endpoint(&mut self, endpoint_id: u16) {
        self.endpoints.remove(&endpoint_id);
        self.values
            .retain(|key, _| key_endpoint(key) != Some(endpoint_id));
    }
}

/// What the `node_updated` debounce needs from the WebSocket controller handler that owns it.
pub(crate) trait NodeUpdatesHost: Send + Sync + 'static {
    /// The debounce of this host.
    fn node_updates(&self) -> &NodeUpdates;

    /// The `MatterNodeData` of `node_id` as it is served now, or `None` when `/ws` does not serve
    /// the node (it no longer exists, or ticket 41 leaves it out, which the host has already
    /// logged).
    fn node_data(
        &self,
        node_id: u64,
    ) -> impl Future<Output = Result<Option<MatterNodeData>, ServerCommandError>> + Send;

    /// The Node IDs of every Commissioned Node.
    fn commissioned_node_ids(&self) -> impl Future<Output = Vec<u64>> + Send;

    /// Deliver `event` to every WebSocket Session as it is.
    fn deliver(&self, event: &EventMessage);
}

/// Deliver `endpoint_added` or `endpoint_removed` for `endpoint_id` of `node_id` through `host`.
fn deliver_endpoint_event<H: NodeUpdatesHost>(
    host: &H,
    event: EventName,
    node_id: u64,
    endpoint_id: u16,
) {
    if let Some(event) = endpoint_event(event, node_id, endpoint_id) {
        host.deliver(&event);
    }
}

/// The `node_updated` debounce of the handler (ticket 43): which Commissioned Nodes have a
/// pending `node_updated`, what the WebSocket Sessions hold of each node, and the flush task.
///
/// The AttributeCache bridge feeds it every attribute update through [`Self::observe`], which
/// marks a node when a structure attribute (see [`is_node_structure_attribute`]) changes, extends
/// a pending node on every other update of it, and sends `endpoint_removed` at once when the root
/// PartsList drops an endpoint that clients hold. `broadcast_event` sends every event through
/// [`Self::broadcast`], which keeps the record and lets a `node_updated` that the handler sends at
/// once take over the node's pending one. The task that [`Self::start`] spawns sends every pending
/// `node_updated` that has fallen due, built at that moment, with the endpoint events around it.
pub(crate) struct NodeUpdates {
    debounce: Mutex<NodeUpdatedDebounce>,
    /// What the WebSocket Sessions hold of each Commissioned Node. A send of a node's frames holds
    /// it from computing the endpoint events to recording them, so the frames of one send reach
    /// every WebSocket Session together and in order.
    sent: Mutex<BTreeMap<u64, SentNode>>,
    /// Orders each flush, from building a node's `MatterNodeData` to sending it, against the
    /// `endpoint_removed` that [`Self::observe`] announces, so a `node_updated` built before a
    /// removal cannot follow that removal's `endpoint_removed`.
    flush_and_removal_order: tokio::sync::Mutex<()>,
    /// Zero of the handler's clock: milliseconds since the handler was built, monotonic, so a
    /// step of the wall clock cannot stretch or collapse a deferral window.
    clock_base: Instant,
    /// Fired by [`Self::stop`]; dropping it ends the flush task as well.
    stop: watch::Sender<bool>,
}

impl NodeUpdates {
    /// A debounce without pending nodes whose flush task has not started.
    pub(crate) fn new() -> Self {
        let (stop, _) = watch::channel(false);
        Self {
            debounce: Mutex::new(NodeUpdatedDebounce::new()),
            sent: Mutex::new(BTreeMap::new()),
            flush_and_removal_order: tokio::sync::Mutex::new(()),
            clock_base: Instant::now(),
            stop,
        }
    }

    /// Now on the handler's clock, in milliseconds since the handler was built.
    pub(crate) fn now_ms(&self) -> u64 {
        u64::try_from(self.clock_base.elapsed().as_millis()).unwrap_or(u64::MAX)
    }

    /// Mark `node_id` for a `node_updated` at `now_ms` on the handler's clock.
    pub(crate) fn schedule_at(&self, node_id: u64, now_ms: u64) {
        lock(&self.debounce).mark(node_id, now_ms);
    }

    /// The number of Commissioned Nodes with a pending `node_updated`.
    pub(crate) fn pending_count(&self) -> usize {
        lock(&self.debounce).pending_count()
    }

    /// Fire the stop signal that ends the flush task.
    pub(crate) fn stop(&self) {
        self.stop.send_modify(|stopped| *stopped = true);
    }

    /// Spawn the flush task on `rt` for `host`: every [`NODE_UPDATED_FLUSH_INTERVAL_MS`] it sends
    /// the pending `node_updated` that have fallen due. It ends on [`Self::stop`] and when the
    /// host is dropped.
    pub(crate) fn start<H: NodeUpdatesHost>(&self, rt: &tokio::runtime::Handle, host: &Arc<H>) {
        let mut stop = self.stop.subscribe();
        if *stop.borrow_and_update() {
            return;
        }
        let host = Arc::downgrade(host);
        rt.spawn(async move {
            let mut ticks =
                tokio::time::interval(Duration::from_millis(NODE_UPDATED_FLUSH_INTERVAL_MS));
            ticks.set_missed_tick_behavior(MissedTickBehavior::Delay);
            loop {
                tokio::select! {
                    stopped = stop.changed() => {
                        if stopped.is_err() || *stop.borrow() {
                            break;
                        }
                    }
                    _ = ticks.tick() => {
                        let Some(host) = host.upgrade() else {
                            break;
                        };
                        let updates = host.node_updates();
                        updates.flush_due(host.as_ref(), updates.now_ms()).await;
                    }
                }
            }
        });
    }

    /// Record what the WebSocket Sessions hold of every Commissioned Node: its `MatterNodeData` as
    /// served now, which is what `start_listening` serves. The AttributeCache bridge calls it
    /// before its first update.
    pub(crate) async fn seed<H: NodeUpdatesHost>(&self, host: &H) {
        for node_id in host.commissioned_node_ids().await {
            if let Ok(Some(node)) = host.node_data(node_id).await {
                lock(&self.sent)
                    .entry(node_id)
                    .or_default()
                    .record_frame(&node.attributes);
            }
        }
    }

    /// Send `event` to every WebSocket Session through `host` and keep the record of what they
    /// hold; `broadcast_event` sends every event through it.
    ///
    /// A `node_updated` of a Commissioned Node that includes every structure change observed so
    /// far takes over the node's pending `node_updated` and goes out with the endpoint events
    /// around it, as a flush sends them ([`Self::send_node_updated`]). One that predates such a
    /// change goes out as it is, and the node's pending `node_updated`, which follows it, carries
    /// the change and the endpoint events.
    pub(crate) fn broadcast<H: NodeUpdatesHost>(&self, host: &H, event: &EventMessage) {
        match event.event {
            EventName::NodeUpdated => {
                if let Some(node) = commissioned_node_data(event) {
                    let mut sent = lock(&self.sent);
                    let takes_over = sent
                        .get(&node.node_id)
                        .is_none_or(|record| record.includes_known_changes(&node.attributes));
                    if takes_over {
                        lock(&self.debounce).take(node.node_id);
                        Self::send_node_updated(host, &mut sent, &node, event);
                    } else {
                        host.deliver(event);
                        let record = sent.entry(node.node_id).or_default();
                        record.frames_sent = record.frames_sent.wrapping_add(1);
                        record.endpoints.extend(served_endpoints(&node.attributes));
                        lock(&self.debounce).mark(node.node_id, self.now_ms());
                    }
                    return;
                }
            }
            EventName::NodeAdded => {
                if let Some(node) = commissioned_node_data(event) {
                    let mut sent = lock(&self.sent);
                    host.deliver(event);
                    sent.entry(node.node_id)
                        .or_default()
                        .record_frame(&node.attributes);
                    return;
                }
            }
            EventName::NodeRemoved => {
                if let Some(node_id) = removed_node_id(event) {
                    let mut sent = lock(&self.sent);
                    sent.remove(&node_id);
                    lock(&self.debounce).take(node_id);
                    host.deliver(event);
                    return;
                }
            }
            _ => {}
        }
        host.deliver(event);
    }

    /// Send `frame`, the `node_updated` of `node`, through `host` with the endpoint events around
    /// it, and record what the WebSocket Sessions now hold: `endpoint_removed` for every endpoint
    /// other than `0` that clients hold and `node` no longer serves, then `frame`, then
    /// `endpoint_added` for every endpoint other than `0` that `node` serves and clients did not
    /// hold, in ascending order. A node without a record gets `frame` only.
    fn send_node_updated<H: NodeUpdatesHost>(
        host: &H,
        sent: &mut BTreeMap<u64, SentNode>,
        node: &MatterNodeData,
        frame: &EventMessage,
    ) {
        let served = served_endpoints(&node.attributes);
        let (removed, added): (Vec<u16>, Vec<u16>) =
            sent.get(&node.node_id)
                .map_or_else(Default::default, |record| {
                    (
                        record
                            .endpoints
                            .difference(&served)
                            .copied()
                            .filter(|&endpoint_id| endpoint_id != 0)
                            .collect(),
                        served
                            .difference(&record.endpoints)
                            .copied()
                            .filter(|&endpoint_id| endpoint_id != 0)
                            .collect(),
                    )
                });
        for &endpoint_id in &removed {
            deliver_endpoint_event(host, EventName::EndpointRemoved, node.node_id, endpoint_id);
        }
        host.deliver(frame);
        let record = sent.entry(node.node_id).or_default();
        for &endpoint_id in &removed {
            record.forget_endpoint(endpoint_id);
        }
        record.record_frame(&node.attributes);
        for &endpoint_id in &added {
            deliver_endpoint_event(host, EventName::EndpointAdded, node.node_id, endpoint_id);
        }
    }

    /// Mark every Commissioned Node for a `node_updated`, so clients resync after the
    /// AttributeCache bridge missed updates.
    pub(crate) async fn resync<H: NodeUpdatesHost>(&self, host: &H) {
        let node_ids = host.commissioned_node_ids().await;
        let now_ms = self.now_ms();
        let mut debounce = lock(&self.debounce);
        for node_id in node_ids {
            debounce.mark(node_id, now_ms);
        }
    }

    /// Observe one AttributeCache `update` at the concrete Attribute Path `path`, whose value
    /// `value` the bridge sends as `attribute_updated` right after this returns.
    ///
    /// A structure attribute whose value differs from the latest known one marks the node; every
    /// other update extends the node's pending `node_updated`, if any. A root PartsList (`0/29/3`)
    /// that no longer lists an endpoint that clients hold sends `endpoint_removed` for it at once
    /// and marks the node.
    pub(crate) async fn observe<H: NodeUpdatesHost>(
        &self,
        host: &H,
        update: &AttributeUpdate,
        path: &AttributePath,
        value: &serde_json::Value,
    ) {
        let node_id = update.node_id;
        let (Some(endpoint_id), Some(cluster_id), Some(attribute_id)) =
            (path.endpoint_id(), path.cluster_id(), path.attribute_id())
        else {
            return;
        };
        if is_test_node_id(node_id) {
            return;
        }
        let structure_attribute = is_node_structure_attribute(cluster_id, attribute_id);
        let mut changed = structure_attribute && self.observe_value(node_id, path, value);
        if structure_attribute
            && endpoint_id == 0
            && cluster_id == DESCRIPTOR_CLUSTER_ID
            && attribute_id == DESCRIPTOR_ATTR_PARTS_LIST
            && let Ok(parts_list) = update.value_tlv.as_u16_list()
        {
            let _order = self.flush_and_removal_order.lock().await;
            changed |= self.announce_removed_endpoints(host, node_id, &parts_list);
        }
        let now_ms = self.now_ms();
        let mut debounce = lock(&self.debounce);
        if changed {
            debounce.mark(node_id, now_ms);
        } else {
            debounce.extend(node_id, now_ms);
        }
    }

    /// Record `value` as the latest known value of the structure attribute at `path` of
    /// `node_id`, and return whether it differs from the one known before. A node without a
    /// record counts as changed and gets none here: its next `node_added` or `node_updated`
    /// records it whole.
    fn observe_value(&self, node_id: u64, path: &AttributePath, value: &serde_json::Value) -> bool {
        let mut sent = lock(&self.sent);
        let Some(node) = sent.get_mut(&node_id) else {
            return true;
        };
        if node.values.get(path.as_str()) == Some(value) {
            return false;
        }
        node.values.insert(path.as_str().to_owned(), value.clone());
        true
    }

    /// Send `endpoint_removed` at once for every endpoint other than `0` of `node_id` that clients
    /// hold and `parts_list` no longer lists, and return whether there was one.
    fn announce_removed_endpoints<H: NodeUpdatesHost>(
        &self,
        host: &H,
        node_id: u64,
        parts_list: &[u16],
    ) -> bool {
        let mut sent = lock(&self.sent);
        let Some(record) = sent.get_mut(&node_id) else {
            return false;
        };
        let removed: Vec<u16> = record
            .endpoints
            .iter()
            .copied()
            .filter(|&endpoint_id| endpoint_id != 0 && !parts_list.contains(&endpoint_id))
            .collect();
        for &endpoint_id in &removed {
            deliver_endpoint_event(host, EventName::EndpointRemoved, node_id, endpoint_id);
            record.forget_endpoint(endpoint_id);
        }
        !removed.is_empty()
    }

    /// Send every pending `node_updated` due at or before `now_ms` on the handler's clock, in
    /// ascending node order, and return how many were sent.
    pub(crate) async fn flush_due<H: NodeUpdatesHost>(&self, host: &H, now_ms: u64) -> usize {
        let due = lock(&self.debounce).take_due(now_ms);
        let mut flushed = 0;
        for node_id in due {
            if self.flush_node(host, node_id).await {
                flushed += 1;
            }
        }
        flushed
    }

    /// Build the `MatterNodeData` of `node_id` now and send its `node_updated` with the endpoint
    /// events around it ([`Self::send_node_updated`]), and return whether it was sent. Nothing is
    /// sent for a node that `/ws` no longer serves, for one whose `node_updated` cannot be built
    /// (with a warning), or when another frame of the node went out while this one was built:
    /// that frame either took over with what this one would carry, or left the node pending.
    async fn flush_node<H: NodeUpdatesHost>(&self, host: &H, node_id: u64) -> bool {
        let _order = self.flush_and_removal_order.lock().await;
        let frames_before = self.frames_sent(node_id);
        let node = match host.node_data(node_id).await {
            Ok(Some(node)) => node,
            Ok(None) => return false,
            Err(error) => {
                tracing::warn!(
                    node_id,
                    %error,
                    "cannot build the debounced node_updated of a Commissioned Node; none is sent"
                );
                return false;
            }
        };
        let frame = match EventMessage::node_updated(&node) {
            Ok(frame) => frame,
            Err(error) => {
                tracing::warn!(
                    node_id,
                    %error,
                    "cannot serialize the debounced node_updated of a Commissioned Node; none is sent"
                );
                return false;
            }
        };
        let mut sent = lock(&self.sent);
        if sent.get(&node_id).map(|record| record.frames_sent) != frames_before {
            return false;
        }
        Self::send_node_updated(host, &mut sent, &node, &frame);
        true
    }

    /// How many frames of `node_id` went out, if it has a record.
    fn frames_sent(&self, node_id: u64) -> Option<u64> {
        lock(&self.sent)
            .get(&node_id)
            .map(|record| record.frames_sent)
    }
}
