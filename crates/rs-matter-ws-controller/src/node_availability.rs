//! The connectivity watcher (ticket 30): it keeps each Commissioned Node's
//! `MatterNodeData.available` from the node's Node Subscription and announces every change to
//! every WebSocket Session as a `node_updated`.

use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::sync::{Arc, Mutex, Weak};

use rs_matter_controller::controller::{CommissionedNode, MatterController, NodeEvent};
use rs_matter_controller::subscription::NodeConnectivity;
use rs_matter_ws_client::EventMessage;
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::{mpsc, watch};
use tokio::task::{AbortHandle, JoinSet};

use crate::session::WebSocketSession;

/// Number of `NodeConnectivity::Reconnecting` attempts during which a Commissioned Node keeps its
/// `available` value (ticket 30): python-matter-server 8.1.2 marks a node unavailable on its third
/// resubscription attempt (`NODE_RESUBSCRIBE_ATTEMPTS_UNAVAILABLE = 2`, compared with a 0-based
/// attempt index in `matter_server/server/device_controller.py` at `8dd49d5`, lines 93 and
/// 1287-1306), and `rs-matter-controller` counts `Reconnecting` attempts from 1.
pub const RECONNECT_ATTEMPTS_KEEPING_AVAILABILITY: u32 = 2;

/// The next `MatterNodeData.available` of a Commissioned Node whose Node Subscription reports
/// `connectivity`, given its `previous` value, which is `false` before the first one (at startup
/// and for a newly commissioned node), as the ADR-0002 availability amendment defines it
/// (ticket 30).
///
/// `Connected` and `SleepingIcd` (a LIT ICD between check-ins) are available. `Reconnecting`
/// keeps `previous` for its first [`RECONNECT_ATTEMPTS_KEEPING_AVAILABILITY`] attempts and is
/// unavailable from the next one on. `Connecting` keeps `previous`, so establishing or
/// re-establishing a subscription changes nothing. `Disconnected` is unavailable.
#[must_use]
pub fn next_node_availability(previous: bool, connectivity: &NodeConnectivity) -> bool {
    match connectivity {
        NodeConnectivity::Connected { .. } | NodeConnectivity::SleepingIcd { .. } => true,
        NodeConnectivity::Reconnecting { attempt, .. } => {
            previous && *attempt <= RECONNECT_ATTEMPTS_KEEPING_AVAILABILITY
        }
        NodeConnectivity::Connecting => previous,
        NodeConnectivity::Disconnected => false,
    }
}

/// What the connectivity watcher needs from the WebSocket controller handler that owns it.
pub(crate) trait NodeAvailabilityHost: Send + Sync + 'static {
    /// The controller whose Commissioned Nodes the watcher follows.
    fn controller(&self) -> &MatterController;

    /// The `node_updated` that announces `available` for `node_id`: the node's `MatterNodeData`
    /// as it is served now, with `available` replaced. `None` when `/ws` leaves the node out
    /// because its `MatterNodeData` breaks an invariant, which the host has already logged once
    /// per node and process (ticket 41).
    fn node_updated(
        &self,
        node_id: u64,
        available: bool,
    ) -> impl Future<Output = Result<Option<EventMessage>, String>> + Send;

    /// Call `deliver` with every WebSocket Session while no session can register, so that each
    /// session either receives what `deliver` gives it or registers afterwards.
    fn for_each_session(&self, deliver: &mut dyn FnMut(&WebSocketSession));
}

/// A Commissioned Node's connectivity watch, handed to the watcher's task.
type NodeConnectivityWatch = (u64, watch::Receiver<NodeConnectivity>);

/// The connectivity watcher (ticket 30): it watches every Commissioned Node's Node Subscription,
/// keeps each node's `available`, and announces each change to every WebSocket Session.
///
/// The task that [`Self::start`] spawns learns about nodes from `MatterController::nodes()` when
/// it starts (after it subscribes to `NodeEvent`s, so no node falls in between), from
/// `NodeEvent::Commissioned`, and from the watches that [`Self::watch_and_read`] starts. It stops
/// watching a node on `NodeEvent::Decommissioned` or when the node's watch channel closes,
/// re-lists the nodes when it misses `NodeEvent`s, and ends, aborting its node watches, on
/// [`Self::stop`] or when the watcher is dropped.
pub(crate) struct NodeAvailabilityWatcher {
    nodes: WatchedNodes,
    /// Fired by [`Self::stop`]; dropping it ends the task as well.
    stop: watch::Sender<bool>,
    /// The receiving end of [`WatchedNodes::started_tx`], taken once by [`Self::start`].
    started_rx: Mutex<Option<mpsc::UnboundedReceiver<NodeConnectivityWatch>>>,
}

/// What the watcher shares with its task.
#[derive(Clone)]
struct WatchedNodes {
    /// `available` last served or announced per Commissioned Node; once a node has an entry, only
    /// the node's connectivity watch changes it.
    kept: Arc<Mutex<BTreeMap<u64, bool>>>,
    /// Hands the task each node watch that [`Self::watch_and_read`] starts.
    started_tx: mpsc::UnboundedSender<NodeConnectivityWatch>,
}

impl NodeAvailabilityWatcher {
    /// A watcher whose task has not started yet.
    #[must_use]
    pub(crate) fn new() -> Self {
        let (stop, _) = watch::channel(false);
        let (started_tx, started_rx) = mpsc::unbounded_channel();
        Self {
            nodes: WatchedNodes {
                kept: Arc::default(),
                started_tx,
            },
            stop,
            started_rx: Mutex::new(Some(started_rx)),
        }
    }

    /// Spawn the watcher's task on `rt` for `host`; only the first call spawns one.
    pub(crate) fn start<H: NodeAvailabilityHost>(
        &self,
        rt: &tokio::runtime::Handle,
        host: &Arc<H>,
    ) {
        let Some(mut started_watches) = self
            .started_rx
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
        else {
            return;
        };
        let mut node_events = host.controller().subscribe_node_events();
        let mut stop = self.stop.subscribe();
        let host = Arc::downgrade(host);
        let nodes = self.nodes.clone();
        rt.spawn(async move {
            let mut node_watches = JoinSet::new();
            let mut watched: BTreeMap<u64, AbortHandle> = BTreeMap::new();
            nodes.watch_listed(&host).await;
            loop {
                tokio::select! {
                    stopped = stop.changed() => {
                        if stopped.is_err() || *stop.borrow() {
                            break;
                        }
                    }
                    started = started_watches.recv() => {
                        let Some((node_id, connectivity)) = started else {
                            break;
                        };
                        if let Entry::Vacant(slot) = watched.entry(node_id) {
                            let follow = nodes.clone().follow(host.clone(), node_id, connectivity);
                            slot.insert(node_watches.spawn(follow));
                        }
                    }
                    node_event = node_events.recv() => match node_event {
                        Ok(NodeEvent::Commissioned { node_id }) => {
                            nodes.watch_commissioned(&host, node_id).await;
                        }
                        Ok(NodeEvent::Decommissioned { node_id }) => {
                            if let Some(watch) = watched.remove(&node_id) {
                                watch.abort();
                            }
                            nodes.forget(node_id);
                        }
                        Ok(NodeEvent::IcdCheckedIn { .. }) => {}
                        Err(RecvError::Lagged(_)) => {
                            let Some(listed) = nodes.watch_listed(&host).await else {
                                continue;
                            };
                            watched.retain(|node_id, watch| {
                                let still_listed = listed.contains(node_id);
                                if !still_listed {
                                    watch.abort();
                                    nodes.forget(*node_id);
                                }
                                still_listed
                            });
                        }
                        Err(RecvError::Closed) => break,
                    },
                    Some(ended) = node_watches.join_next() => {
                        if let Ok(node_id) = ended {
                            watched.remove(&node_id);
                        }
                    }
                }
            }
        });
    }

    /// Fire the stop signal that ends the watcher's task.
    pub(crate) fn stop(&self) {
        self.stop.send_modify(|stopped| *stopped = true);
    }

    /// Watch `node` unless the watcher already does, and return its kept `available`.
    ///
    /// A node without a kept value has its connectivity watch started here: the watch marks the
    /// node's current `NodeConnectivity` as seen, keeps `next_node_availability(false, ..)` for
    /// it, and goes to the watcher's task, so no value is served without a watch that announces
    /// its next change.
    pub(crate) fn watch_and_read(&self, node: &CommissionedNode) -> bool {
        self.nodes.watch_and_read(node)
    }
}

impl WatchedNodes {
    /// See [`NodeAvailabilityWatcher::watch_and_read`].
    fn watch_and_read(&self, node: &CommissionedNode) -> bool {
        let node_id = node.id();
        if let Some(kept) = self.kept(node_id) {
            return kept;
        }
        let mut connectivity = node.watch_connectivity();
        let seen = connectivity.borrow_and_update().clone();
        let available = next_node_availability(false, &seen);
        match self
            .kept
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .entry(node_id)
        {
            Entry::Occupied(kept) => return *kept.get(),
            Entry::Vacant(slot) => {
                slot.insert(available);
            }
        }
        self.started_tx.send((node_id, connectivity)).ok();
        available
    }

    /// The kept `available` of `node_id`, if the node is watched.
    fn kept(&self, node_id: u64) -> Option<bool> {
        self.kept
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&node_id)
            .copied()
    }

    /// Drop the kept `available` of a node that is no longer watched.
    fn forget(&self, node_id: u64) {
        self.kept
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&node_id);
    }

    /// Watch every Commissioned Node that `MatterController::nodes()` lists, and return their IDs.
    async fn watch_listed<H: NodeAvailabilityHost>(&self, host: &Weak<H>) -> Option<BTreeSet<u64>> {
        let host = host.upgrade()?;
        let nodes = host.controller().nodes().await.ok()?;
        let mut listed = BTreeSet::new();
        for node in nodes {
            self.watch_and_read(&node);
            listed.insert(node.id());
        }
        Some(listed)
    }

    /// Watch the Commissioned Node `node_id`.
    async fn watch_commissioned<H: NodeAvailabilityHost>(&self, host: &Weak<H>, node_id: u64) {
        let Some(host) = host.upgrade() else {
            return;
        };
        if let Ok(node) = host.controller().node(node_id).await {
            self.watch_and_read(&node);
        }
    }

    /// Follow one Commissioned Node's `NodeConnectivity` until its watch channel closes, which
    /// happens when `purge_node_subscription_state` drops the sender, and return its ID. The node's
    /// connectivity is not read again after that, because reading it would re-create the purged
    /// Node Subscription (ticket 30, upstream item U5).
    async fn follow<H: NodeAvailabilityHost>(
        self,
        host: Weak<H>,
        node_id: u64,
        mut connectivity: watch::Receiver<NodeConnectivity>,
    ) -> u64 {
        while connectivity.changed().await.is_ok() {
            let seen = connectivity.borrow_and_update().clone();
            let Some(host) = host.upgrade() else {
                break;
            };
            self.apply(host.as_ref(), node_id, &seen).await;
        }
        node_id
    }

    /// Apply `seen` to the kept `available` of `node_id` through [`next_node_availability`]. On a
    /// change, keep the new value and give it to every WebSocket Session while the kept values
    /// stay locked, so that no `MatterNodeData` built afterwards carries the old value and every
    /// session records the new one before anything else can send the node.
    ///
    /// Each session receives the node's `node_updated` with the new value. When that cannot be
    /// built (the node's stored record cannot be read), each session records the new value
    /// without a frame ([`WebSocketSession::record_node_availability`]), so no later frame carries
    /// the old one, and a warning names the node and the error. A node that `/ws` leaves out
    /// (ticket 41) is recorded the same way, without a warning of its own.
    async fn apply<H: NodeAvailabilityHost>(
        &self,
        host: &H,
        node_id: u64,
        seen: &NodeConnectivity,
    ) {
        let Some(previous) = self.kept(node_id) else {
            return;
        };
        let next = next_node_availability(previous, seen);
        if next == previous {
            return;
        }
        let announcement = host.node_updated(node_id, next).await;
        {
            let mut kept = self.kept.lock().unwrap_or_else(|e| e.into_inner());
            match kept.get_mut(&node_id) {
                Some(value) if *value == previous => *value = next,
                _ => return,
            }
            host.for_each_session(&mut |session| match &announcement {
                Ok(Some(node_updated)) => {
                    session.deliver_availability_announcement(node_updated).ok();
                }
                Ok(None) | Err(_) => {
                    session.record_node_availability(node_id, next).ok();
                }
            });
        }
        if let Err(error) = announcement {
            tracing::warn!(
                node_id,
                available = next,
                %error,
                "cannot build the node_updated that announces a Commissioned Node's new availability; every WebSocket Session records the new value without a frame"
            );
        }
    }
}
