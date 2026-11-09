//! Static web dashboard asset handler (`StaticFileHandler`) and `--production-mode` script injection.

use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::cli::CliOptions;

/// Exact production-mode script snippet injected immediately before `</head>` in `index.html`.
pub const PRODUCTION_MODE_SCRIPT: &str =
    "<script>window.__MATTERJS_PRODUCTION_MODE__ = true;</script>\n";

/// Raw HTTP 1.1 response sent to unclaimed `Upgrade: websocket` requests.
pub const UNCLAIMED_WEBSOCKET_UPGRADE_HTTP_RESPONSE: &[u8] =
    b"HTTP/1.1 404 Not Found\r\nConnection: close\r\n\r\n";

/// Embedded `@matter-server/dashboard` `index.html` asset.
pub const EMBEDDED_INDEX_HTML: &str = r##"<!DOCTYPE html>
<html lang="en">
<head>
  <meta charset="utf-8" />
  <meta name="viewport" content="width=device-width, initial-scale=1.0" />
  <title>Matter Server Dashboard</title>
  <link rel="icon" href="/favicon.ico" />
  <link rel="stylesheet" href="/styles.css" />
</head>
<body>
  <matter-dashboard-app id="dashboard-root">
    <header class="app-header">
      <div class="brand">
        <h1>Matter Server Dashboard</h1>
        <span id="production-badge" class="badge badge-prod" hidden>Production Mode</span>
        <span id="ws-status-badge" class="badge badge-disconnected">Disconnected</span>
      </div>
      <div class="header-actions">
        <button id="btn-reconnect" type="button" class="btn btn-secondary">Reconnect /ws</button>
      </div>
    </header>
    <main class="dashboard-layout">
      <section class="panel server-info-panel" aria-label="Server Information">
        <h2>Server Info (<code id="sdk-version">-</code>)</h2>
        <dl class="kv-grid" id="server-info-grid">
          <dt>Fabric ID</dt><dd id="info-fabric-id">-</dd>
          <dt>Compressed Fabric ID</dt><dd id="info-compressed-fabric-id">-</dd>
          <dt>Schema Version</dt><dd id="info-schema-version">-</dd>
          <dt>Wi-Fi Credentials</dt><dd id="info-wifi-creds">Not Set</dd>
          <dt>Thread Credentials</dt><dd id="info-thread-creds">Not Set</dd>
          <dt>Bluetooth / BLE Proxy</dt><dd id="info-ble-status">Disabled</dd>
        </dl>
      </section>

      <section class="panel actions-panel" aria-label="Controller Actions">
        <h2>Commissioning &amp; Controller Operations</h2>
        <div class="action-cards">
          <form id="form-commission-code" class="action-card">
            <h3>Commission with Code</h3>
            <label>Setup QR / Manual Code
              <input id="input-commission-code" name="code" type="text" placeholder="MT:... or 11/21-digit code" required />
            </label>
            <label class="checkbox-label">
              <input id="input-network-only" name="network_only" type="checkbox" checked />
              Network Only (IP / mDNS)
            </label>
            <button type="submit" class="btn btn-primary">Commission (`commission_with_code`)</button>
          </form>

          <form id="form-commission-network" class="action-card">
            <h3>Commission on Network</h3>
            <label>Setup PIN Code
              <input id="input-pin-code" name="setup_pin_code" type="number" min="1" max="99999998" placeholder="20202021" required />
            </label>
            <label>Discriminator Filter (optional)
              <input id="input-discriminator" name="filter" type="number" min="0" max="4095" placeholder="3840" />
            </label>
            <label>IP Address (optional)
              <input id="input-ip-addr" name="ip_addr" type="text" placeholder="192.168.1.50" />
            </label>
            <button type="submit" class="btn btn-primary">Commission (`commission_on_network`)</button>
          </form>

          <form id="form-ota-upload" class="action-card">
            <h3>OTA Firmware Upload</h3>
            <label>Matter `.ota` Image File
              <input id="input-ota-file" name="ota_file" type="file" accept=".ota,application/octet-stream" required />
            </label>
            <button type="submit" class="btn btn-primary">Upload (`initiate_ota_upload` + `/ota-upload/:ticket_id`)</button>
          </form>

          <form id="form-import-test-node" class="action-card">
            <h3>Import Diagnostics Dump</h3>
            <label>Node Dump JSON
              <textarea id="input-test-node-dump" name="dump" rows="3" placeholder='{"node":{"node_id":1,"attributes":{}}}'></textarea>
            </label>
            <button type="submit" class="btn btn-secondary">Import (`import_test_node`)</button>
          </form>
        </div>
      </section>

      <section class="panel nodes-panel" aria-label="Commissioned Nodes">
        <div class="panel-header">
          <h2>Nodes (<span id="node-count">0</span>)</h2>
          <input id="input-attribute-filter" type="search" placeholder="Filter attributes by path or value..." />
        </div>
        <div id="nodes-container" class="nodes-list"></div>
      </section>

      <section class="panel selected-node-panel" id="selected-node-panel" hidden>
        <div class="panel-header">
          <h2 id="selected-node-title">Node Inspector</h2>
          <div class="node-actions">
            <button id="btn-ping-node" type="button" class="btn btn-secondary">Ping (`ping_node`)</button>
            <button id="btn-open-cw" type="button" class="btn btn-secondary">Open Commissioning Window (`open_commissioning_window`)</button>
            <button id="btn-remove-node" type="button" class="btn btn-danger">Remove (`remove_node`)</button>
          </div>
        </div>
        <div id="selected-node-attributes" class="attributes-table-wrapper"></div>
      </section>

      <section class="panel log-panel" aria-label="Activity Log">
        <h2>Event &amp; Command Log</h2>
        <pre id="activity-log" class="activity-log"></pre>
      </section>
    </main>
  </matter-dashboard-app>
  <script type="module" src="/app.js"></script>
</body>
</html>
"##;

/// Embedded `@matter-server/dashboard` `app.js` asset.
pub const EMBEDDED_APP_JS: &str = r##"// @matter-server/dashboard embedded web bundle
export const DASHBOARD_BUNDLE = "@matter-server/dashboard";

export class MatterDashboardClient {
  constructor(options = {}) {
    this.wsUrl = options.wsUrl || MatterDashboardClient.defaultWsUrl();
    this.productionMode = Boolean(
      options.productionMode ??
        (typeof window !== "undefined" && window.__MATTERJS_PRODUCTION_MODE__)
    );
    this.ws = null;
    this.seq = 1;
    this.pending = new Map();
    this.serverInfo = null;
    this.nodes = new Map();
    this.selectedNodeId = null;
    this.attributeFilter = "";
    this.listeners = new Set();
  }

  static defaultWsUrl() {
    if (typeof window === "undefined" || !window.location) {
      return "ws://127.0.0.1:5580/ws";
    }
    const proto = window.location.protocol === "https:" ? "wss:" : "ws:";
    return `${proto}//${window.location.host}/ws`;
  }

  onChange(listener) {
    this.listeners.add(listener);
    return () => this.listeners.delete(listener);
  }

  emitChange(eventType, detail) {
    for (const listener of this.listeners) {
      listener(eventType, detail, this);
    }
  }

  connect() {
    if (typeof WebSocket === "undefined") {
      return;
    }
    if (this.ws) {
      try {
        this.ws.close();
      } catch (_err) {
        // Ignore close errors on stale socket
      }
    }
    let receivedGreeting = false;
    const ws = new WebSocket(this.wsUrl);
    this.ws = ws;

    ws.addEventListener("open", () => {
      this.emitChange("ws_open", { url: this.wsUrl });
    });

    ws.addEventListener("message", async (ev) => {
      let msg;
      try {
        msg = JSON.parse(String(ev.data));
      } catch (err) {
        this.emitChange("error", { message: `Invalid JSON frame: ${err}` });
        return;
      }

      if (!receivedGreeting && msg && typeof msg.fabric_id === "number" && typeof msg.schema_version === "number") {
        receivedGreeting = true;
        this.serverInfo = msg;
        this.emitChange("server_info", msg);
        try {
          const nodeList = await this.startListening();
          if (Array.isArray(nodeList)) {
            this.nodes.clear();
            for (const node of nodeList) {
              if (node && typeof node.node_id === "number") {
                this.nodes.set(node.node_id, node);
              }
            }
            if (this.selectedNodeId === null && nodeList.length > 0) {
              this.selectedNodeId = nodeList[0].node_id;
            }
            this.emitChange("nodes_loaded", nodeList);
          }
        } catch (err) {
          this.emitChange("error", { message: `start_listening failed: ${err.message || err}` });
        }
        return;
      }

      if (msg && typeof msg.event === "string") {
        this.handleEventMessage(msg);
        return;
      }

      if (msg && typeof msg.message_id === "string") {
        const entry = this.pending.get(msg.message_id);
        if (entry) {
          this.pending.delete(msg.message_id);
          if (typeof msg.error_code === "number") {
            const error = new Error(msg.details || `Command failed with error_code ${msg.error_code}`);
            error.errorCode = msg.error_code;
            entry.reject(error);
          } else {
            entry.resolve(msg.result);
          }
        }
      }
    });

    ws.addEventListener("close", (ev) => {
      for (const [, entry] of this.pending) {
        entry.reject(new Error(`WebSocket closed (${ev.code})`));
      }
      this.pending.clear();
      this.emitChange("ws_close", { code: ev.code, reason: ev.reason });
    });
  }

  handleEventMessage(msg) {
    const { event, data } = msg;
    switch (event) {
      case "node_added":
      case "node_updated": {
        if (data && typeof data.node_id === "number") {
          this.nodes.set(data.node_id, data);
          if (this.selectedNodeId === null) {
            this.selectedNodeId = data.node_id;
          }
        }
        break;
      }
      case "node_removed": {
        const removedId = typeof data === "number" ? data : data?.node_id;
        if (typeof removedId === "number") {
          this.nodes.delete(removedId);
          if (this.selectedNodeId === removedId) {
            const first = this.nodes.keys().next();
            this.selectedNodeId = first.done ? null : first.value;
          }
        }
        break;
      }
      case "attribute_updated": {
        if (Array.isArray(data) && data.length === 3) {
          const [nodeId, attrPath, value] = data;
          const existing = this.nodes.get(nodeId);
          if (existing) {
            existing.attributes = existing.attributes || {};
            existing.attributes[attrPath] = value;
          }
        }
        break;
      }
      case "server_info_updated": {
        if (data && typeof data === "object") {
          this.serverInfo = data;
        }
        break;
      }
      default:
        break;
    }
    this.emitChange("event", msg);
  }

  sendCommand(command, args) {
    if (!this.ws || this.ws.readyState !== 1) {
      return Promise.reject(new Error("WebSocket is not connected"));
    }
    const messageId = `dashboard-${this.seq++}`;
    const payload = { message_id: messageId, command };
    if (args !== undefined) {
      payload.args = args;
    }
    return new Promise((resolve, reject) => {
      this.pending.set(messageId, { resolve, reject });
      this.ws.send(JSON.stringify(payload));
    });
  }

  startListening() {
    return this.sendCommand("start_listening");
  }

  commissionWithCode(code, networkOnly = true) {
    return this.sendCommand("commission_with_code", {
      code: String(code).trim(),
      network_only: Boolean(networkOnly),
    });
  }

  commissionOnNetwork(setupPinCode, filter, ipAddr) {
    const args = { setup_pin_code: Number(setupPinCode) };
    if (filter !== undefined && filter !== null && String(filter).trim() !== "") {
      args.filter_type = 2;
      args.filter = Number(filter);
    } else {
      args.filter_type = 0;
      args.filter = null;
    }
    if (ipAddr && String(ipAddr).trim() !== "") {
      args.ip_addr = String(ipAddr).trim();
    }
    return this.sendCommand("commission_on_network", args);
  }

  openCommissioningWindow(nodeId, timeout = 300, iteration = 1000, option = 1, discriminator = null) {
    return this.sendCommand("open_commissioning_window", {
      node_id: Number(nodeId),
      timeout: Number(timeout),
      iteration: Number(iteration),
      option: Number(option),
      discriminator,
    });
  }

  async uploadOtaImage(fileOrBytes) {
    const ticket = await this.sendCommand("initiate_ota_upload");
    const uploadId = ticket.upload_id;
    const response = await fetch(`/ota-upload/${encodeURIComponent(uploadId)}`, {
      method: "POST",
      headers: { "Content-Type": "application/octet-stream" },
      body: fileOrBytes,
    });
    if (!response.ok) {
      const errBody = await response.text();
      throw new Error(`OTA HTTP upload failed (${response.status}): ${errBody}`);
    }
    return response.json();
  }

  importTestNode(dump) {
    const dumpStr = typeof dump === "string" ? dump : JSON.stringify(dump);
    return this.sendCommand("import_test_node", { dump: dumpStr });
  }

  pingNode(nodeId, attempts = 1) {
    return this.sendCommand("ping_node", {
      node_id: Number(nodeId),
      attempts: Number(attempts),
    });
  }

  removeNode(nodeId) {
    return this.sendCommand("remove_node", {
      node_id: Number(nodeId),
    });
  }

  readAttribute(nodeId, attributePath) {
    return this.sendCommand("read_attribute", {
      node_id: Number(nodeId),
      attribute_path: attributePath,
    });
  }

  writeAttribute(nodeId, attributePath, value) {
    return this.sendCommand("write_attribute", {
      node_id: Number(nodeId),
      attribute_path: String(attributePath),
      value,
    });
  }

  deviceCommand(nodeId, endpointId, clusterId, commandName, payload = {}) {
    return this.sendCommand("device_command", {
      node_id: Number(nodeId),
      endpoint_id: Number(endpointId),
      cluster_id: Number(clusterId),
      command_name: String(commandName),
      payload,
    });
  }
}

export function bindDashboardDom(root, client) {
  if (!root) {
    return;
  }
  const prodBadge = root.querySelector("#production-badge");
  const importForm = root.querySelector("#form-import-test-node");
  if (client.productionMode) {
    if (prodBadge) prodBadge.hidden = false;
    if (importForm) importForm.hidden = true;
  }

  const wsBadge = root.querySelector("#ws-status-badge");
  const logEl = root.querySelector("#activity-log");
  const appendLog = (line) => {
    if (!logEl) return;
    const stamp = new Date().toISOString();
    logEl.textContent = `[${stamp}] ${line}\n` + logEl.textContent.slice(0, 8192);
  };

  const renderServerInfo = () => {
    const info = client.serverInfo;
    if (!info) return;
    const setText = (sel, val) => {
      const el = root.querySelector(sel);
      if (el) el.textContent = String(val ?? "-");
    };
    setText("#sdk-version", info.sdk_version);
    setText("#info-fabric-id", info.fabric_id);
    setText("#info-compressed-fabric-id", info.compressed_fabric_id);
    setText("#info-schema-version", `${info.schema_version} (min ${info.min_supported_schema_version})`);
    setText("#info-wifi-creds", info.wifi_credentials_set ? "Configured" : "Not Set");
    setText("#info-thread-creds", info.thread_credentials_set ? "Configured" : "Not Set");
    setText(
      "#info-ble-status",
      info.ble_proxy_enabled ? "BLE Proxy Enabled" : info.bluetooth_enabled ? "Adapter Enabled" : "Disabled"
    );
  };

  const renderNodes = () => {
    const countEl = root.querySelector("#node-count");
    if (countEl) countEl.textContent = String(client.nodes.size);

    const listEl = root.querySelector("#nodes-container");
    if (listEl) {
      listEl.innerHTML = "";
      for (const [nodeId, node] of client.nodes.entries()) {
        const attrs = node.attributes || {};
        const vendorName = attrs["0/40/1"] || "Matter Vendor";
        const productName = attrs["0/40/3"] || "Matter Node";
        const label = attrs["0/40/5"] ? ` (${attrs["0/40/5"]})` : "";
        const card = document.createElement("button");
        card.type = "button";
        card.className = `node-card ${client.selectedNodeId === nodeId ? "selected" : ""}`;
        card.textContent = `Node #${nodeId}: ${vendorName} ${productName}${label} [${node.available ? "Online" : "Offline"}]`;
        card.addEventListener("click", () => {
          client.selectedNodeId = nodeId;
          renderNodes();
        });
        listEl.appendChild(card);
      }
    }

    const inspector = root.querySelector("#selected-node-panel");
    const titleEl = root.querySelector("#selected-node-title");
    const attrWrapper = root.querySelector("#selected-node-attributes");
    const selected = client.selectedNodeId !== null ? client.nodes.get(client.selectedNodeId) : null;
    if (!inspector || !attrWrapper) return;
    if (!selected) {
      inspector.hidden = true;
      return;
    }
    inspector.hidden = false;
    if (titleEl) {
      titleEl.textContent = `Node #${selected.node_id} (${selected.available ? "Available" : "Unavailable"})`;
    }
    const filter = (client.attributeFilter || "").toLowerCase();
    const entries = Object.entries(selected.attributes || {}).filter(([path, val]) => {
      if (!filter) return true;
      return path.toLowerCase().includes(filter) || JSON.stringify(val).toLowerCase().includes(filter);
    });
    const rows = entries
      .map(
        ([path, val]) =>
          `<tr><td><code>${path}</code></td><td><code>${JSON.stringify(val)}</code></td></tr>`
      )
      .join("");
    attrWrapper.innerHTML = `<table class="attributes-table"><thead><tr><th>Attribute Path</th><th>Value (MatterNodeData)</th></tr></thead><tbody>${rows}</tbody></table>`;
  };

  client.onChange((type, detail) => {
    if (type === "ws_open" && wsBadge) {
      wsBadge.textContent = "Connected";
      wsBadge.className = "badge badge-connected";
      appendLog(`Connected to ${detail.url}`);
    } else if (type === "ws_close" && wsBadge) {
      wsBadge.textContent = "Disconnected";
      wsBadge.className = "badge badge-disconnected";
      appendLog(`Disconnected (${detail.code})`);
    } else if (type === "server_info") {
      renderServerInfo();
      appendLog(`Received ServerInfoMessage (fabric_id=${detail.fabric_id}, schema=${detail.schema_version})`);
    } else if (type === "nodes_loaded") {
      renderNodes();
      appendLog(`Loaded ${detail.length} node(s) via start_listening`);
    } else if (type === "event") {
      renderServerInfo();
      renderNodes();
      appendLog(`Event: ${detail.event}`);
    } else if (type === "error") {
      appendLog(`Error: ${detail.message}`);
    }
  });

  root.querySelector("#btn-reconnect")?.addEventListener("click", () => client.connect());
  root.querySelector("#input-attribute-filter")?.addEventListener("input", (ev) => {
    client.attributeFilter = ev.target.value || "";
    renderNodes();
  });

  root.querySelector("#form-commission-code")?.addEventListener("submit", async (ev) => {
    ev.preventDefault();
    const code = root.querySelector("#input-commission-code")?.value || "";
    const networkOnly = Boolean(root.querySelector("#input-network-only")?.checked);
    try {
      const node = await client.commissionWithCode(code, networkOnly);
      appendLog(`Commissioned node #${node?.node_id}`);
    } catch (err) {
      appendLog(`commission_with_code error: ${err.message}`);
    }
  });

  root.querySelector("#form-commission-network")?.addEventListener("submit", async (ev) => {
    ev.preventDefault();
    const pin = root.querySelector("#input-pin-code")?.value || "";
    const filter = root.querySelector("#input-discriminator")?.value || "";
    const ip = root.querySelector("#input-ip-addr")?.value || "";
    try {
      const node = await client.commissionOnNetwork(pin, filter, ip);
      appendLog(`Commissioned on-network node #${node?.node_id}`);
    } catch (err) {
      appendLog(`commission_on_network error: ${err.message}`);
    }
  });

  root.querySelector("#form-ota-upload")?.addEventListener("submit", async (ev) => {
    ev.preventDefault();
    const fileInput = root.querySelector("#input-ota-file");
    const file = fileInput?.files?.[0];
    if (!file) return;
    try {
      const result = await client.uploadOtaImage(file);
      appendLog(`Uploaded OTA image v${result.software_version_string} (VID=${result.vid}, PID=${result.pid})`);
    } catch (err) {
      appendLog(`OTA upload error: ${err.message}`);
    }
  });

  root.querySelector("#form-import-test-node")?.addEventListener("submit", async (ev) => {
    ev.preventDefault();
    const dump = root.querySelector("#input-test-node-dump")?.value || "";
    try {
      await client.importTestNode(dump);
      appendLog("Imported test node dump");
    } catch (err) {
      appendLog(`import_test_node error: ${err.message}`);
    }
  });

  root.querySelector("#btn-ping-node")?.addEventListener("click", async () => {
    if (client.selectedNodeId === null) return;
    try {
      const res = await client.pingNode(client.selectedNodeId);
      appendLog(`Ping node #${client.selectedNodeId}: ${JSON.stringify(res)}`);
    } catch (err) {
      appendLog(`ping_node error: ${err.message}`);
    }
  });

  root.querySelector("#btn-open-cw")?.addEventListener("click", async () => {
    if (client.selectedNodeId === null) return;
    try {
      const res = await client.openCommissioningWindow(client.selectedNodeId);
      appendLog(`Opened commissioning window for node #${client.selectedNodeId}: ${JSON.stringify(res)}`);
    } catch (err) {
      appendLog(`open_commissioning_window error: ${err.message}`);
    }
  });

  root.querySelector("#btn-remove-node")?.addEventListener("click", async () => {
    if (client.selectedNodeId === null) return;
    try {
      const removedId = client.selectedNodeId;
      await client.removeNode(removedId);
      appendLog(`Removed node #${removedId}`);
    } catch (err) {
      appendLog(`remove_node error: ${err.message}`);
    }
  });
}

if (typeof window !== "undefined") {
  window.__MATTER_DASHBOARD_LOADED__ = true;
  window.MatterDashboardClient = MatterDashboardClient;
  if (typeof document !== "undefined") {
    const boot = () => {
      const root = document.querySelector("matter-dashboard-app");
      if (root && !root.__matterDashboardClient) {
        const client = new MatterDashboardClient();
        root.__matterDashboardClient = client;
        bindDashboardDom(root, client);
        client.connect();
      }
    };
    if (document.readyState === "loading") {
      document.addEventListener("DOMContentLoaded", boot, { once: true });
    } else {
      boot();
    }
  }
}
"##;

/// Embedded `@matter-server/dashboard` `styles.css` asset.
pub const EMBEDDED_STYLES_CSS: &str = r##":root {
  color-scheme: light dark;
  font-family: system-ui, -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, sans-serif;
  --bg-page: #f5f7fa;
  --bg-panel: #ffffff;
  --text-main: #1a202c;
  --text-muted: #4a5568;
  --border-color: #e2e8f0;
  --accent: #2563eb;
  --danger: #dc2626;
  --success: #16a34a;
}
@media (prefers-color-scheme: dark) {
  :root {
    --bg-page: #0f172a;
    --bg-panel: #1e293b;
    --text-main: #f8fafc;
    --text-muted: #94a3b8;
    --border-color: #334155;
    --accent: #3b82f6;
  }
}
body {
  margin: 0;
  padding: 0;
  background: var(--bg-page);
  color: var(--text-main);
}
.app-header {
  display: flex;
  align-items: center;
  justify-content: space-between;
  padding: 0.875rem 1.5rem;
  background: var(--bg-panel);
  border-bottom: 1px solid var(--border-color);
}
.brand {
  display: flex;
  align-items: center;
  gap: 0.75rem;
}
.brand h1 {
  font-size: 1.25rem;
  margin: 0;
}
.badge {
  display: inline-block;
  padding: 0.2rem 0.6rem;
  border-radius: 999px;
  font-size: 0.75rem;
  font-weight: 600;
}
.badge-connected {
  background: rgba(22, 163, 74, 0.15);
  color: var(--success);
}
.badge-disconnected {
  background: rgba(220, 38, 38, 0.15);
  color: var(--danger);
}
.badge-prod {
  background: rgba(37, 99, 235, 0.15);
  color: var(--accent);
}
.dashboard-layout {
  max-width: 1280px;
  margin: 1.25rem auto;
  padding: 0 1rem;
  display: grid;
  gap: 1.25rem;
}
.panel {
  background: var(--bg-panel);
  border: 1px solid var(--border-color);
  border-radius: 0.5rem;
  padding: 1rem 1.25rem;
}
.panel h2 {
  margin-top: 0;
  font-size: 1.05rem;
}
.panel-header {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 1rem;
  margin-bottom: 0.75rem;
}
.kv-grid {
  display: grid;
  grid-template-columns: repeat(auto-fit, minmax(180px, 1fr));
  gap: 0.5rem 1rem;
  margin: 0;
}
.kv-grid dt {
  font-size: 0.75rem;
  color: var(--text-muted);
}
.kv-grid dd {
  margin: 0 0 0.5rem 0;
  font-weight: 600;
}
.action-cards {
  display: grid;
  grid-template-columns: repeat(auto-fit, minmax(260px, 1fr));
  gap: 1rem;
}
.action-card {
  border: 1px solid var(--border-color);
  border-radius: 0.375rem;
  padding: 0.875rem;
  display: flex;
  flex-direction: column;
  gap: 0.6rem;
}
.action-card h3 {
  margin: 0;
  font-size: 0.95rem;
}
.action-card label {
  display: flex;
  flex-direction: column;
  font-size: 0.8rem;
  gap: 0.25rem;
}
.action-card label.checkbox-label {
  flex-direction: row;
  align-items: center;
  gap: 0.5rem;
}
input, textarea {
  padding: 0.45rem 0.6rem;
  border: 1px solid var(--border-color);
  border-radius: 0.25rem;
  background: transparent;
  color: inherit;
}
.btn {
  padding: 0.45rem 0.85rem;
  border-radius: 0.25rem;
  border: 1px solid transparent;
  font-weight: 600;
  cursor: pointer;
}
.btn-primary {
  background: var(--accent);
  color: #ffffff;
}
.btn-secondary {
  background: transparent;
  border-color: var(--border-color);
  color: inherit;
}
.btn-danger {
  background: var(--danger);
  color: #ffffff;
}
.nodes-list {
  display: flex;
  flex-wrap: wrap;
  gap: 0.5rem;
}
.node-card {
  padding: 0.5rem 0.75rem;
  border: 1px solid var(--border-color);
  border-radius: 0.375rem;
  background: transparent;
  color: inherit;
  cursor: pointer;
}
.node-card.selected {
  border-color: var(--accent);
  font-weight: 600;
}
.attributes-table {
  width: 100%;
  border-collapse: collapse;
  font-size: 0.85rem;
}
.attributes-table th, .attributes-table td {
  text-align: left;
  padding: 0.4rem 0.5rem;
  border-bottom: 1px solid var(--border-color);
}
.activity-log {
  margin: 0;
  max-height: 220px;
  overflow-y: auto;
  font-size: 0.8rem;
}
"##;

/// Embedded `@matter-server/dashboard` `favicon.ico` binary asset (minimal 1x1 ICO header).
pub const EMBEDDED_FAVICON_ICO: &[u8] = &[
    0x00, 0x00, 0x01, 0x00, 0x01, 0x00, 0x01, 0x01, 0x00, 0x00, 0x01, 0x00, 0x18, 0x00, 0x30, 0x00,
    0x00, 0x00, 0x16, 0x00, 0x00, 0x00,
];

/// Raw serde representation for [`DashboardConfig`].
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RawDashboardConfig {
    #[serde(default)]
    pub disable_dashboard: bool,
    #[serde(default)]
    pub production_mode: bool,
    #[serde(default)]
    pub disable_ota: bool,
    #[serde(default)]
    pub ble_proxy: bool,
    #[serde(default)]
    pub override_dir: Option<PathBuf>,
}

/// Configuration for [`StaticFileHandler`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "RawDashboardConfig", into = "RawDashboardConfig")]
pub struct DashboardConfig {
    /// Disable static web dashboard serving (`--disable-dashboard`).
    pub disable_dashboard: bool,
    /// Inject `window.__MATTERJS_PRODUCTION_MODE__ = true` before `</head>` in `index.html` (`--production-mode`).
    pub production_mode: bool,
    /// Whether OTA updates and `/ota-upload` are disabled (`--disable-ota`).
    pub disable_ota: bool,
    /// Whether `/ble` WebSocket BLE Proxy is enabled (`--ble-proxy`).
    pub ble_proxy: bool,
    /// Optional filesystem directory overriding embedded `@matter-server/dashboard` assets.
    pub override_dir: Option<PathBuf>,
}

impl From<RawDashboardConfig> for DashboardConfig {
    fn from(raw: RawDashboardConfig) -> Self {
        Self {
            disable_dashboard: raw.disable_dashboard,
            production_mode: raw.production_mode,
            disable_ota: raw.disable_ota,
            ble_proxy: raw.ble_proxy,
            override_dir: raw.override_dir,
        }
    }
}

impl From<DashboardConfig> for RawDashboardConfig {
    fn from(cfg: DashboardConfig) -> Self {
        Self {
            disable_dashboard: cfg.disable_dashboard,
            production_mode: cfg.production_mode,
            disable_ota: cfg.disable_ota,
            ble_proxy: cfg.ble_proxy,
            override_dir: cfg.override_dir,
        }
    }
}

/// HTTP response returned by [`StaticFileHandler`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DashboardResponse {
    /// HTTP status code (`200` or `404`).
    pub status: u16,
    /// HTTP reason phrase (`"OK"` or `"Not Found"`).
    pub status_text: &'static str,
    /// MIME Content-Type header value.
    pub content_type: &'static str,
    /// Additional HTTP response headers (such as `("Connection", "close")`).
    pub headers: Vec<(&'static str, String)>,
    /// Response payload bytes.
    pub body: Vec<u8>,
    /// Whether this response terminates an unclaimed `Upgrade: websocket` connection.
    pub is_unclaimed_websocket_upgrade: bool,
}

impl DashboardResponse {
    /// Construct a `200 OK` response with the given `content_type` and `body`.
    #[must_use]
    pub fn ok(content_type: &'static str, body: Vec<u8>) -> Self {
        Self {
            status: 200,
            status_text: "OK",
            content_type,
            headers: Vec::new(),
            body,
            is_unclaimed_websocket_upgrade: false,
        }
    }

    /// Construct a standard `404 Not Found` response.
    #[must_use]
    pub fn not_found() -> Self {
        Self {
            status: 404,
            status_text: "Not Found",
            content_type: "text/plain; charset=utf-8",
            headers: Vec::new(),
            body: b"404 Not Found".to_vec(),
            is_unclaimed_websocket_upgrade: false,
        }
    }

    /// Construct the immediate `404 Not Found` (`Connection: close`) response for unclaimed WebSocket upgrades.
    #[must_use]
    pub fn unclaimed_websocket_upgrade() -> Self {
        Self {
            status: 404,
            status_text: "Not Found",
            content_type: "text/plain; charset=utf-8",
            headers: vec![("Connection", "close".to_string())],
            body: Vec::new(),
            is_unclaimed_websocket_upgrade: true,
        }
    }

    /// Return the response body decoded as UTF-8 if valid.
    #[must_use]
    pub fn body_str(&self) -> Option<&str> {
        std::str::from_utf8(&self.body).ok()
    }

    /// Look up a header value by case-insensitive header name.
    #[must_use]
    pub fn header(&self, name: &str) -> Option<&str> {
        if name.eq_ignore_ascii_case("content-type") && !self.is_unclaimed_websocket_upgrade {
            return Some(self.content_type);
        }
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    /// Serialize this response as raw HTTP/1.1 wire bytes.
    #[must_use]
    pub fn to_http_bytes(&self) -> Vec<u8> {
        if self.is_unclaimed_websocket_upgrade {
            return UNCLAIMED_WEBSOCKET_UPGRADE_HTTP_RESPONSE.to_vec();
        }
        let mut head = format!(
            "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nContent-Length: {}\r\n",
            self.status,
            self.status_text,
            self.content_type,
            self.body.len()
        );
        for (k, v) in &self.headers {
            head.push_str(&format!("{k}: {v}\r\n"));
        }
        head.push_str("\r\n");
        let mut out = head.into_bytes();
        out.extend_from_slice(&self.body);
        out
    }
}

/// Inject `<script>window.__MATTERJS_PRODUCTION_MODE__ = true;</script>\n` immediately before `</head>`
/// when `production_mode` is `true`.
#[must_use]
pub fn inject_production_mode_script(index_html: &str, production_mode: bool) -> String {
    if !production_mode {
        return index_html.to_string();
    }
    if let Some(pos) = index_html
        .find("</head>")
        .or_else(|| index_html.to_ascii_lowercase().find("</head>"))
    {
        let mut out = String::with_capacity(index_html.len() + PRODUCTION_MODE_SCRIPT.len());
        out.push_str(&index_html[..pos]);
        out.push_str(PRODUCTION_MODE_SCRIPT);
        out.push_str(&index_html[pos..]);
        out
    } else {
        format!("{PRODUCTION_MODE_SCRIPT}{index_html}")
    }
}

/// Static web dashboard handler (`StaticFileHandler`) serving embedded `@matter-server/dashboard`
/// assets, optional filesystem override assets, `reserved_prefixes` enforcement, unclaimed WebSocket
/// upgrade `404` rejection, and `--production-mode` `index.html` script injection.
#[derive(Debug, Clone)]
pub struct StaticFileHandler {
    config: DashboardConfig,
    reserved_prefixes: Vec<String>,
    cached_index_html: Arc<str>,
}

impl Default for StaticFileHandler {
    fn default() -> Self {
        Self::new(DashboardConfig::default())
    }
}

impl StaticFileHandler {
    /// Construct a [`StaticFileHandler`] from [`DashboardConfig`].
    #[must_use]
    pub fn new(config: DashboardConfig) -> Self {
        let mut reserved_prefixes = vec!["/ws".to_string(), "/health".to_string()];
        if !config.disable_ota {
            reserved_prefixes.push("/ota-upload".to_string());
        }
        if config.ble_proxy {
            reserved_prefixes.push("/ble".to_string());
        }

        let base_index = config
            .override_dir
            .as_ref()
            .and_then(|dir| fs::read_to_string(dir.join("index.html")).ok())
            .unwrap_or_else(|| EMBEDDED_INDEX_HTML.to_string());

        let rendered_index = inject_production_mode_script(&base_index, config.production_mode);

        Self {
            config,
            reserved_prefixes,
            cached_index_html: Arc::from(rendered_index),
        }
    }

    /// Construct a [`StaticFileHandler`] directly from [`CliOptions`] and an optional override directory.
    #[must_use]
    pub fn from_cli_options(options: &CliOptions, override_dir: Option<PathBuf>) -> Self {
        Self::new(DashboardConfig {
            disable_dashboard: options.disable_dashboard,
            production_mode: options.production_mode,
            disable_ota: options.disable_ota,
            ble_proxy: options.ble_proxy,
            override_dir,
        })
    }

    /// Return the active [`DashboardConfig`].
    #[must_use]
    pub const fn config(&self) -> &DashboardConfig {
        &self.config
    }

    /// Return the active reserved route prefixes (`["/ws", "/health"]`, plus `"/ota-upload"` when
    /// `!disable_ota`, plus `"/ble"` when `ble_proxy`).
    #[must_use]
    pub fn reserved_prefixes(&self) -> &[String] {
        &self.reserved_prefixes
    }

    /// Return the cached `index.html` document (including `--production-mode` injection if enabled).
    #[must_use]
    pub fn index_html(&self) -> &str {
        &self.cached_index_html
    }

    /// Check whether `raw_path` matches or lies under any active `reserved_prefixes` entry.
    #[must_use]
    pub fn is_reserved_path(&self, raw_path: &str) -> bool {
        let clean = strip_query_and_fragment(raw_path);
        self.reserved_prefixes.iter().any(|prefix| {
            clean == prefix
                || clean
                    .strip_prefix(prefix.as_str())
                    .is_some_and(|rest| rest.starts_with('/'))
        })
    }

    /// Check whether an HTTP request carrying `Upgrade: websocket` targets a claimed WebSocket endpoint
    /// (`/ws`, or `/ble` when `ble_proxy == true`).
    #[must_use]
    pub fn is_claimed_websocket_upgrade(&self, raw_path: &str) -> bool {
        let clean = strip_query_and_fragment(raw_path);
        clean == "/ws" || (self.config.ble_proxy && clean == "/ble")
    }

    /// Handle an HTTP request with method, URI path, and optional headers.
    ///
    /// - Any unclaimed request carrying `Upgrade: websocket` immediately returns `404 Not Found`
    ///   with `Connection: close`.
    /// - When `disable_dashboard` is `true`, or `raw_path` matches `reserved_prefixes`, or the
    ///   requested asset does not exist (such as disabled `/ble` or `/ota-upload`), returns `404 Not Found`.
    /// - Serves `GET /` and `GET /index.html` from cached `index.html` and static assets by path.
    #[must_use]
    pub fn handle_request<K, V>(
        &self,
        method: &str,
        raw_path: &str,
        headers: &[(K, V)],
    ) -> DashboardResponse
    where
        K: AsRef<str>,
        V: AsRef<str>,
    {
        let has_ws_upgrade = headers.iter().any(|(k, v)| {
            k.as_ref().eq_ignore_ascii_case("upgrade")
                && v.as_ref().trim().eq_ignore_ascii_case("websocket")
        });

        if has_ws_upgrade {
            return DashboardResponse::unclaimed_websocket_upgrade();
        }

        if self.config.disable_dashboard {
            return DashboardResponse::not_found();
        }

        if !method.eq_ignore_ascii_case("GET") && !method.eq_ignore_ascii_case("HEAD") {
            return DashboardResponse::not_found();
        }

        let clean_path = strip_query_and_fragment(raw_path);
        if self.is_reserved_path(clean_path) {
            return DashboardResponse::not_found();
        }

        let is_head = method.eq_ignore_ascii_case("HEAD");

        if clean_path == "/" || clean_path == "/index.html" {
            let body = if is_head {
                Vec::new()
            } else {
                self.cached_index_html.as_bytes().to_vec()
            };
            return DashboardResponse::ok("text/html; charset=utf-8", body);
        }

        let Some(rel_path) = sanitize_relative_asset_path(clean_path) else {
            return DashboardResponse::not_found();
        };

        if let Some(override_dir) = &self.config.override_dir {
            let candidate = override_dir.join(&rel_path);
            if let Ok(meta) = fs::metadata(&candidate) {
                if meta.is_file() {
                    if let Ok(bytes) = fs::read(&candidate) {
                        let mime = content_type_for_path(&rel_path);
                        let body = if is_head { Vec::new() } else { bytes };
                        return DashboardResponse::ok(mime, body);
                    }
                }
            }
        }

        let rel_str = rel_path.to_string_lossy();
        match rel_str.as_ref() {
            "app.js" => {
                let body = if is_head {
                    Vec::new()
                } else {
                    EMBEDDED_APP_JS.as_bytes().to_vec()
                };
                DashboardResponse::ok("application/javascript; charset=utf-8", body)
            }
            "styles.css" => {
                let body = if is_head {
                    Vec::new()
                } else {
                    EMBEDDED_STYLES_CSS.as_bytes().to_vec()
                };
                DashboardResponse::ok("text/css; charset=utf-8", body)
            }
            "favicon.ico" => {
                let body = if is_head {
                    Vec::new()
                } else {
                    EMBEDDED_FAVICON_ICO.to_vec()
                };
                DashboardResponse::ok("image/x-icon", body)
            }
            _ => DashboardResponse::not_found(),
        }
    }

    /// Convenience wrapper for handling a `GET` request without custom headers.
    #[must_use]
    pub fn get(&self, raw_path: &str) -> DashboardResponse {
        let empty_headers: [(&str, &str); 0] = [];
        self.handle_request("GET", raw_path, &empty_headers)
    }
}

fn strip_query_and_fragment(raw_path: &str) -> &str {
    let without_query = raw_path.split('?').next().unwrap_or(raw_path);
    without_query.split('#').next().unwrap_or(without_query)
}

fn sanitize_relative_asset_path(clean_path: &str) -> Option<PathBuf> {
    let trimmed = clean_path.strip_prefix('/')?;
    if trimmed.is_empty() || trimmed.contains('\\') || trimmed.contains('\0') {
        return None;
    }
    let candidate = Path::new(trimmed);
    let mut clean = PathBuf::new();
    for comp in candidate.components() {
        match comp {
            Component::Normal(part) => clean.push(part),
            Component::CurDir
            | Component::ParentDir
            | Component::RootDir
            | Component::Prefix(_) => {
                return None;
            }
        }
    }
    (!clean.as_os_str().is_empty()).then_some(clean)
}

/// Return the MIME `Content-Type` header string for an asset path extension.
#[must_use]
pub fn content_type_for_path(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|ext| ext.to_str())
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("html" | "htm") => "text/html; charset=utf-8",
        Some("js" | "mjs") => "application/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("json" | "map") => "application/json; charset=utf-8",
        Some("ico") => "image/x-icon",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("webp") => "image/webp",
        Some("woff2") => "font/woff2",
        Some("woff") => "font/woff",
        Some("ttf") => "font/ttf",
        Some("wasm") => "application/wasm",
        Some("txt") => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}
