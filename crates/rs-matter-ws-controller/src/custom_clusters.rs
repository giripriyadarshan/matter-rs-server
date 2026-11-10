//! Custom vendor and draft Matter cluster definitions (`CustomClusterSchema`).

use serde::{Deserialize, Serialize};

/// Canonical alias matching [`CustomClusterSchema`] (`GLOSSARY.md`).
pub type ClusterSchema = CustomClusterSchema;

const fn default_true() -> bool {
    true
}

/// Normalize a cluster, command, event, or field identifier by stripping non-alphanumeric
/// characters and converting ASCII letters to lowercase.
#[must_use]
pub fn normalize_cluster_identifier(raw: &str) -> String {
    raw.chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// Matter cluster attribute, command field, or event field data type.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ClusterFieldType {
    Bool,
    UInt8,
    UInt16,
    UInt32,
    UInt64,
    Int8,
    Int16,
    Int32,
    Int64,
    Float32,
    Float64,
    Utf8String,
    OctetString,
    EpochS,
    EpochUs,
    Bitmap32,
    Struct(Vec<ClusterFieldSchema>),
    Array(Box<ClusterFieldType>),
    Nullable(Box<ClusterFieldType>),
}

impl ClusterFieldType {
    /// Wrap `item_type` in [`ClusterFieldType::Array`].
    #[must_use]
    pub fn array(item_type: Self) -> Self {
        Self::Array(Box::new(item_type))
    }

    /// Wrap `inner_type` in [`ClusterFieldType::Nullable`].
    #[must_use]
    pub fn nullable(inner_type: Self) -> Self {
        Self::Nullable(Box::new(inner_type))
    }

    /// Wrap `fields` in [`ClusterFieldType::Struct`].
    #[must_use]
    pub fn structure(fields: Vec<ClusterFieldSchema>) -> Self {
        Self::Struct(fields)
    }

    /// Return `true` if this field type is wrapped in [`ClusterFieldType::Nullable`].
    #[must_use]
    pub const fn is_nullable(&self) -> bool {
        matches!(self, Self::Nullable(_))
    }

    /// Peel any outer [`ClusterFieldType::Nullable`] wrapper and return the underlying type.
    #[must_use]
    pub fn non_null_type(&self) -> &Self {
        let mut current = self;
        while let Self::Nullable(inner) = current {
            current = inner;
        }
        current
    }
}

/// Schema for a single TLV context-tagged field inside a Matter struct, command, or event.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClusterFieldSchema {
    pub tag: u8,
    pub name: String,
    pub field_type: ClusterFieldType,
    #[serde(default)]
    pub optional: bool,
}

impl ClusterFieldSchema {
    /// Construct a required [`ClusterFieldSchema`].
    #[must_use]
    pub fn new(tag: u8, name: impl Into<String>, field_type: ClusterFieldType) -> Self {
        Self {
            tag,
            name: name.into(),
            field_type,
            optional: false,
        }
    }

    /// Construct an optional [`ClusterFieldSchema`].
    #[must_use]
    pub fn optional(tag: u8, name: impl Into<String>, field_type: ClusterFieldType) -> Self {
        Self {
            tag,
            name: name.into(),
            field_type,
            optional: true,
        }
    }
}

/// Definition of a cluster attribute in [`CustomClusterSchema`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CustomAttributeDef {
    pub id: u32,
    pub name: String,
    pub field_type: ClusterFieldType,
    #[serde(default)]
    pub writable: bool,
    #[serde(default = "default_true")]
    pub subscribable: bool,
}

impl CustomAttributeDef {
    /// Construct a [`CustomAttributeDef`] with explicit `writable` flag (`subscribable = true`).
    #[must_use]
    pub fn new(
        id: u32,
        name: impl Into<String>,
        field_type: ClusterFieldType,
        writable: bool,
    ) -> Self {
        Self {
            id,
            name: name.into(),
            field_type,
            writable,
            subscribable: true,
        }
    }

    /// Construct a read-only subscribable [`CustomAttributeDef`].
    #[must_use]
    pub fn read_only(id: u32, name: impl Into<String>, field_type: ClusterFieldType) -> Self {
        Self::new(id, name, field_type, false)
    }

    /// Construct a read-write subscribable [`CustomAttributeDef`].
    #[must_use]
    pub fn read_write(id: u32, name: impl Into<String>, field_type: ClusterFieldType) -> Self {
        Self::new(id, name, field_type, true)
    }

    /// Construct a non-subscribable read-only [`CustomAttributeDef`] (polled by `CustomClusterPoller`).
    #[must_use]
    pub fn polled_read_only(
        id: u32,
        name: impl Into<String>,
        field_type: ClusterFieldType,
    ) -> Self {
        Self {
            id,
            name: name.into(),
            field_type,
            writable: false,
            subscribable: false,
        }
    }
}

/// Definition of a cluster command in [`CustomClusterSchema`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CustomCommandDef {
    pub id: u32,
    pub name: String,
    #[serde(default)]
    pub request_fields: Vec<ClusterFieldSchema>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub response_id: Option<u32>,
    #[serde(default)]
    pub response_fields: Vec<ClusterFieldSchema>,
    #[serde(default)]
    pub requires_timed_invoke: bool,
}

impl CustomCommandDef {
    /// Construct a [`CustomCommandDef`] with request fields and no response payload.
    #[must_use]
    pub fn new(id: u32, name: impl Into<String>, request_fields: Vec<ClusterFieldSchema>) -> Self {
        Self {
            id,
            name: name.into(),
            request_fields,
            response_id: None,
            response_fields: Vec::new(),
            requires_timed_invoke: false,
        }
    }

    /// Attach a response command ID and response struct fields.
    #[must_use]
    pub fn with_response(
        mut self,
        response_id: u32,
        response_fields: Vec<ClusterFieldSchema>,
    ) -> Self {
        self.response_id = Some(response_id);
        self.response_fields = response_fields;
        self
    }

    /// Mark whether this command requires a Matter Timed Invoke handshake.
    #[must_use]
    pub const fn with_timed_invoke(mut self, requires_timed_invoke: bool) -> Self {
        self.requires_timed_invoke = requires_timed_invoke;
        self
    }
}

/// Definition of a cluster event in [`CustomClusterSchema`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CustomEventDef {
    pub id: u32,
    pub name: String,
    #[serde(default)]
    pub fields: Vec<ClusterFieldSchema>,
}

impl CustomEventDef {
    /// Construct a [`CustomEventDef`].
    #[must_use]
    pub fn new(id: u32, name: impl Into<String>, fields: Vec<ClusterFieldSchema>) -> Self {
        Self {
            id,
            name: name.into(),
            fields,
        }
    }
}

/// Complete schema definition for a standard or custom vendor Matter cluster.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CustomClusterSchema {
    pub id: u32,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vendor_id: Option<u16>,
    #[serde(default)]
    pub is_custom: bool,
    #[serde(default)]
    pub is_extension: bool,
    #[serde(default)]
    pub aliases: Vec<String>,
    #[serde(default)]
    pub attributes: Vec<CustomAttributeDef>,
    #[serde(default)]
    pub commands: Vec<CustomCommandDef>,
    #[serde(default)]
    pub events: Vec<CustomEventDef>,
}

impl CustomClusterSchema {
    /// Construct a custom vendor or draft cluster schema (`is_custom = true`).
    #[must_use]
    pub fn new_custom(id: u32, name: impl Into<String>, vendor_id: Option<u16>) -> Self {
        Self {
            id,
            name: name.into(),
            vendor_id,
            is_custom: true,
            is_extension: false,
            aliases: Vec::new(),
            attributes: Vec::new(),
            commands: Vec::new(),
            events: Vec::new(),
        }
    }

    /// Construct a standard Matter 1.6 cluster schema (`is_custom = false`).
    #[must_use]
    pub fn new_standard(id: u32, name: impl Into<String>) -> Self {
        Self {
            id,
            name: name.into(),
            vendor_id: None,
            is_custom: false,
            is_extension: false,
            aliases: Vec::new(),
            attributes: Vec::new(),
            commands: Vec::new(),
            events: Vec::new(),
        }
    }

    /// Construct a vendor extension targeting an existing standard cluster (`is_extension = true`).
    #[must_use]
    pub fn new_extension(id: u32, name: impl Into<String>, vendor_id: u16) -> Self {
        Self {
            id,
            name: name.into(),
            vendor_id: Some(vendor_id),
            is_custom: true,
            is_extension: true,
            aliases: Vec::new(),
            attributes: Vec::new(),
            commands: Vec::new(),
            events: Vec::new(),
        }
    }

    /// Add alternative lookup names for this cluster.
    #[must_use]
    pub fn with_aliases(mut self, aliases: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.aliases = aliases.into_iter().map(Into::into).collect();
        self
    }

    /// Set the cluster's attribute definitions.
    #[must_use]
    pub fn with_attributes(mut self, attributes: Vec<CustomAttributeDef>) -> Self {
        self.attributes = attributes;
        self
    }

    /// Set the cluster's command definitions.
    #[must_use]
    pub fn with_commands(mut self, commands: Vec<CustomCommandDef>) -> Self {
        self.commands = commands;
        self
    }

    /// Set the cluster's event definitions.
    #[must_use]
    pub fn with_events(mut self, events: Vec<CustomEventDef>) -> Self {
        self.events = events;
        self
    }

    /// Look up an attribute definition by numeric `attr_id`.
    #[must_use]
    pub fn attribute(&self, attr_id: u32) -> Option<&CustomAttributeDef> {
        self.attributes.iter().find(|a| a.id == attr_id)
    }

    /// Look up an attribute definition by name (case- and separator-insensitive).
    #[must_use]
    pub fn attribute_by_name(&self, name: &str) -> Option<&CustomAttributeDef> {
        let target = normalize_cluster_identifier(name);
        self.attributes
            .iter()
            .find(|a| normalize_cluster_identifier(&a.name) == target)
    }

    /// Look up a command definition by numeric `command_id`.
    #[must_use]
    pub fn command(&self, command_id: u32) -> Option<&CustomCommandDef> {
        self.commands.iter().find(|c| c.id == command_id)
    }

    /// Look up a command definition whose `response_id` equals `response_id`.
    #[must_use]
    pub fn response_command(&self, response_id: u32) -> Option<&CustomCommandDef> {
        self.commands
            .iter()
            .find(|c| c.response_id == Some(response_id))
    }

    /// Look up a command definition by name (matching camelCase, snake_case, or decimal command ID).
    #[must_use]
    pub fn command_by_name(&self, command_name: &str) -> Option<&CustomCommandDef> {
        let trimmed = command_name.trim();
        if let Ok(id) = trimmed.parse::<u32>()
            && let Some(cmd) = self.command(id)
        {
            return Some(cmd);
        }
        if let Some(hex_part) = trimmed
            .strip_prefix("0x")
            .or_else(|| trimmed.strip_prefix("0X"))
            && let Ok(id) = u32::from_str_radix(hex_part, 16)
            && let Some(cmd) = self.command(id)
        {
            return Some(cmd);
        }
        let target = normalize_cluster_identifier(trimmed);
        self.commands
            .iter()
            .find(|c| normalize_cluster_identifier(&c.name) == target)
    }

    /// Look up an event definition by numeric `event_id`.
    #[must_use]
    pub fn event(&self, event_id: u32) -> Option<&CustomEventDef> {
        self.events.iter().find(|e| e.id == event_id)
    }

    /// Look up an event definition by name (case- and separator-insensitive).
    #[must_use]
    pub fn event_by_name(&self, name: &str) -> Option<&CustomEventDef> {
        let target = normalize_cluster_identifier(name);
        self.events
            .iter()
            .find(|e| normalize_cluster_identifier(&e.name) == target)
    }

    /// Merge attributes, commands, events, and aliases from `extension` into `self`.
    pub fn merge_extension(&mut self, extension: &Self) {
        for alias in &extension.aliases {
            if !self.aliases.contains(alias) {
                self.aliases.push(alias.clone());
            }
        }
        if !self.aliases.contains(&extension.name) && extension.name != self.name {
            self.aliases.push(extension.name.clone());
        }
        for attr in &extension.attributes {
            if let Some(existing) = self.attributes.iter_mut().find(|a| a.id == attr.id) {
                *existing = attr.clone();
            } else {
                self.attributes.push(attr.clone());
            }
        }
        for cmd in &extension.commands {
            if let Some(existing) = self.commands.iter_mut().find(|c| c.id == cmd.id) {
                *existing = cmd.clone();
            } else {
                self.commands.push(cmd.clone());
            }
        }
        for evt in &extension.events {
            if let Some(existing) = self.events.iter_mut().find(|e| e.id == evt.id) {
                *existing = evt.clone();
            } else {
                self.events.push(evt.clone());
            }
        }
    }
}

// ============================================================================
// Vendor IDs & Custom Cluster ID Constants
// ============================================================================

/// Aqara (Lumi United) vendor ID (`0x115f` = `4447`).
pub const VENDOR_ID_AQARA: u16 = 0x115f;
/// IKEA of Sweden vendor ID (`0x117c` = `4476`).
pub const VENDOR_ID_IKEA: u16 = 0x117c;
/// Heiman vendor ID (`0x120b` = `4619`).
pub const VENDOR_ID_HEIMAN: u16 = 0x120b;
/// Inovelli vendor ID (`0x122f` = `4655`).
pub const VENDOR_ID_INOVELLI: u16 = 0x122f;
/// Neo vendor ID (`0x125d` = `4701`).
pub const VENDOR_ID_NEO: u16 = 0x125d;
/// Eve Systems vendor ID (`0x130a` = `4874`).
pub const VENDOR_ID_EVE: u16 = 0x130a;
/// ThirdReality vendor ID (`0x130d` = `4877`).
pub const VENDOR_ID_THIRD_REALITY: u16 = 0x130d;
/// Yeelight vendor ID (`0x1312` = `4882`).
pub const VENDOR_ID_YEELIGHT: u16 = 0x1312;
/// TCL vendor ID (`0x1334` = `4916`).
pub const VENDOR_ID_TCL: u16 = 0x1334;
/// WAGO vendor ID (`0x1534` = `5428`).
pub const VENDOR_ID_WAGO: u16 = 0x1534;
/// CHIP Test Vendor #1 ID (`0xfff1` = `65521`).
pub const VENDOR_ID_CHIP_TEST: u16 = 0xfff1;

/// Aqara generic custom cluster ID (`0x115ffc01` = `291503105`).
pub const AQARA_CUSTOM_CLUSTER_ID: u32 = 0x115f_fc01;
/// Aqara `AqaraAmbientSensingConfigurationCluster` ID (`0x115ffc0a` = `291503114`).
pub const AQARA_AMBIENT_SENSING_CONFIGURATION_CLUSTER_ID: u32 = 0x115f_fc0a;
/// Aqara `AqaraRadarSensingUnionCluster` ID (`0x115ffc0b` = `291503115`).
pub const AQARA_RADAR_SENSING_UNION_CLUSTER_ID: u32 = 0x115f_fc0b;
/// Aqara `AqaraOccupantLocationCluster` ID (`0x115ffc0c` = `291503116`).
pub const AQARA_OCCUPANT_LOCATION_CLUSTER_ID: u32 = 0x115f_fc0c;
/// Aqara `AqaraLedStripCluster` ID (`0x115ffc0f` = `291503119`).
pub const AQARA_LED_STRIP_CLUSTER_ID: u32 = 0x115f_fc0f;
/// Standard `DoorLock` cluster ID extended by Aqara (`0x0101` = `257`).
pub const DOOR_LOCK_CLUSTER_ID: u32 = 0x0101;

/// Draft `ElectricalMeasurement` cluster ID (`0x00000b04` = `2820`).
pub const DRAFT_ELECTRICAL_MEASUREMENT_CLUSTER_ID: u32 = 0x0000_0b04;

/// Eve Energy / `EveCluster` ID (`0x130afc01` = `319486977`).
pub const EVE_CLUSTER_ID: u32 = 0x130a_fc01;
/// Eve Weather custom cluster ID (`0x130afc02` = `319486978`).
pub const EVE_WEATHER_CLUSTER_ID: u32 = 0x130a_fc02;
/// Eve `voltage` attribute ID (`0x130a0008` = `319422472`).
pub const EVE_ATTR_VOLTAGE: u32 = 0x130a_0008;
/// Eve `current` attribute ID (`0x130a0009` = `319422473`).
pub const EVE_ATTR_CURRENT: u32 = 0x130a_0009;
/// Eve `watt` attribute ID (`0x130a000a` = `319422474`).
pub const EVE_ATTR_WATT: u32 = 0x130a_000a;
/// Eve `wattAccumulated` attribute ID (`0x130a000b` = `319422475`).
pub const EVE_ATTR_WATT_ACCUMULATED: u32 = 0x130a_000b;

/// Heiman custom cluster ID (`0x120bfc01` = `302775297`).
pub const HEIMAN_CLUSTER_ID: u32 = 0x120b_fc01;

/// IKEA Valve Calibration cluster ID (`0x117cfc01` = `293403649`).
pub const IKEA_VALVE_CALIBRATION_CLUSTER_ID: u32 = 0x117c_fc01;
/// IKEA alternative vendor cluster ID (`0x117cfa01` = `293403137`).
pub const IKEA_CUSTOM_CLUSTER_ID: u32 = 0x117c_fa01;

/// Inovelli custom cluster ID (`0x122ffc31` = `305134641`).
pub const INOVELLI_CLUSTER_ID: u32 = 0x122f_fc31;
/// Inovelli alternative custom cluster ID (`0x122ffc01` = `305134593`).
pub const INOVELLI_ALT_CLUSTER_ID: u32 = 0x122f_fc01;

/// Neo custom cluster ID (`0x125dfc11` = `308149265`).
pub const NEO_CLUSTER_ID: u32 = 0x125d_fc11;
/// Neo alternative custom cluster ID (`0x131dfc01` = `320732161`).
pub const NEO_ALT_CLUSTER_ID: u32 = 0x131d_fc01;

/// TCL Dehumidifier custom cluster ID (`0x1334fc03` = `322239491`).
pub const TCL_DEHUMIDIFIER_CLUSTER_ID: u32 = 0x1334_fc03;
/// TCL alternative custom cluster ID (`0x125dfc01` = `308149249`).
pub const TCL_ALT_CLUSTER_ID: u32 = 0x125d_fc01;

/// ThirdReality Metering custom cluster ID (`0x130dfc02` = `319683586`).
pub const THIRD_REALITY_METERING_CLUSTER_ID: u32 = 0x130d_fc02;
/// ThirdReality alternative custom cluster ID (`0x1233fc01` = `305396737`).
pub const THIRD_REALITY_ALT_CLUSTER_ID: u32 = 0x1233_fc01;
/// ThirdReality Radar custom cluster ID (`0x1407fc01` = `336067585`).
pub const THIRD_REALITY_RADAR_CLUSTER_ID: u32 = 0x1407_fc01;

/// CHIP UnitTesting cluster ID (`0xfff1fc05` = `4294048773`).
pub const UNIT_TESTING_CLUSTER_ID: u32 = 0xfff1_fc05;
/// CHIP FaultInjection cluster ID (`0xfff1fc06` = `4294048774`).
pub const FAULT_INJECTION_CLUSTER_ID: u32 = 0xfff1_fc06;
/// CHIP SampleMei cluster ID (`0xfff1fc20` = `4294048800`).
pub const SAMPLE_MEI_CLUSTER_ID: u32 = 0xfff1_fc20;

/// WAGO custom cluster ID (`0x1534fc00` = `355793920`).
pub const WAGO_CLUSTER_ID: u32 = 0x1534_fc00;
/// WAGO alternative custom cluster ID (`0x132cfc01` = `321715201`).
pub const WAGO_ALT_CLUSTER_ID: u32 = 0x132c_fc01;
/// Standard `WindowCovering` cluster ID extended by WAGO (`0x0102` = `258`).
pub const WINDOW_COVERING_CLUSTER_ID: u32 = 0x0102;
/// WAGO `WagoTravelTimeUp` extension attribute ID (`0x15340001`).
pub const WAGO_ATTR_TRAVEL_TIME_UP: u32 = 0x1534_0001;
/// WAGO `WagoTravelTimeDown` extension attribute ID (`0x15340002`).
pub const WAGO_ATTR_TRAVEL_TIME_DOWN: u32 = 0x1534_0002;
/// WAGO `WagoSlatRotationTime` extension attribute ID (`0x15340003`).
pub const WAGO_ATTR_SLAT_ROTATION_TIME: u32 = 0x1534_0003;
/// WAGO `WagoManualMode` extension attribute ID (`0x15340004`).
pub const WAGO_ATTR_MANUAL_MODE: u32 = 0x1534_0004;
/// WAGO `WagoBlindType` extension attribute ID (`0x15340005`).
pub const WAGO_ATTR_BLIND_TYPE: u32 = 0x1534_0005;

/// Yeelight Basic cluster ID (`0x1312fc00` = `320011264`).
pub const YEELIGHT_BASIC_CLUSTER_ID: u32 = 0x1312_fc00;
/// Yeelight Basic Config cluster ID (`0x1312fc01` = `320011265`).
pub const YEELIGHT_BASIC_CONFIG_CLUSTER_ID: u32 = 0x1312_fc01;
/// Yeelight Cube Control cluster ID (`0x1312fc02` = `320011266`).
pub const YEELIGHT_CUBE_CONTROL_CLUSTER_ID: u32 = 0x1312_fc02;
/// Yeelight Enhanced Color Effect Config V2 cluster ID (`0x1312fc05` = `320011269`).
pub const YEELIGHT_ENHANCED_COLOR_EFFECT_CONFIG_V2_CLUSTER_ID: u32 = 0x1312_fc05;
/// Yeelight Over The Air cluster ID (`0x1312fc11` = `320011281`).
pub const YEELIGHT_OVER_THE_AIR_CLUSTER_ID: u32 = 0x1312_fc11;

/// Matter 1.6 `CameraAVStreamManagement` cluster ID (`0x0551` = `1361`).
pub const CAMERA_AV_STREAM_MANAGEMENT_CLUSTER_ID: u32 = 0x0551;
/// Matter 1.6 `WebRTCTransportProvider` cluster ID (`0x0553` = `1363`).
pub const WEBRTC_TRANSPORT_PROVIDER_CLUSTER_ID: u32 = 0x0553;
/// Matter 1.6 `WebRTCTransportRequestor` cluster ID (`0x0554` = `1364`).
pub const WEBRTC_TRANSPORT_REQUESTOR_CLUSTER_ID: u32 = 0x0554;
/// Matter 1.6 `Chime` cluster ID (`0x0556` = `1366`).
pub const CHIME_CLUSTER_ID: u32 = 0x0556;

// ============================================================================
// Reusable Struct Field Schemas
// ============================================================================

/// `AqaraZoneStruct` fields used by `AqaraAmbientSensingConfigurationCluster` (`0x115ffc0a`).
#[must_use]
pub fn aqara_zone_struct_fields() -> Vec<ClusterFieldSchema> {
    vec![
        ClusterFieldSchema::new(0, "zoneId", ClusterFieldType::UInt8),
        ClusterFieldSchema::new(1, "zoneType", ClusterFieldType::UInt8),
        ClusterFieldSchema::optional(2, "sensitivity", ClusterFieldType::UInt8),
        ClusterFieldSchema::optional(3, "xMin", ClusterFieldType::Int16),
        ClusterFieldSchema::optional(4, "xMax", ClusterFieldType::Int16),
        ClusterFieldSchema::optional(5, "yMin", ClusterFieldType::Int16),
        ClusterFieldSchema::optional(6, "yMax", ClusterFieldType::Int16),
        ClusterFieldSchema::optional(7, "zMin", ClusterFieldType::Int16),
        ClusterFieldSchema::optional(8, "zMax", ClusterFieldType::Int16),
        ClusterFieldSchema::optional(9, "regionBitmask", ClusterFieldType::OctetString),
    ]
}

/// `AqaraTargetStruct` fields used by `AqaraOccupantLocationCluster` (`0x115ffc0c`).
#[must_use]
pub fn aqara_target_struct_fields() -> Vec<ClusterFieldSchema> {
    vec![
        ClusterFieldSchema::new(0, "targetId", ClusterFieldType::UInt8),
        ClusterFieldSchema::new(1, "x", ClusterFieldType::Int16),
        ClusterFieldSchema::new(2, "y", ClusterFieldType::Int16),
        ClusterFieldSchema::new(3, "z", ClusterFieldType::Int16),
        ClusterFieldSchema::optional(4, "activityState", ClusterFieldType::UInt8),
    ]
}

/// `UnitTestingSimpleStruct` fields used by `UnitTestingCluster` (`0xfff1fc05`).
#[must_use]
pub fn unit_testing_simple_struct_fields() -> Vec<ClusterFieldSchema> {
    vec![
        ClusterFieldSchema::new(0, "a", ClusterFieldType::UInt8),
        ClusterFieldSchema::new(1, "b", ClusterFieldType::Bool),
        ClusterFieldSchema::new(2, "c", ClusterFieldType::UInt8),
        ClusterFieldSchema::new(3, "d", ClusterFieldType::OctetString),
        ClusterFieldSchema::new(4, "e", ClusterFieldType::Utf8String),
        ClusterFieldSchema::new(5, "f", ClusterFieldType::Bitmap32),
        ClusterFieldSchema::new(6, "g", ClusterFieldType::Float32),
        ClusterFieldSchema::new(7, "h", ClusterFieldType::Float64),
        ClusterFieldSchema::optional(8, "i", ClusterFieldType::UInt8),
    ]
}

// ============================================================================
// Custom Cluster Schema Builders
// ============================================================================

/// 1. `AqaraAmbientSensingConfigurationCluster` (`0x115ffc0a` / `291503114`).
#[must_use]
pub fn aqara_ambient_sensing_configuration_cluster() -> CustomClusterSchema {
    let zone_struct = ClusterFieldType::structure(aqara_zone_struct_fields());
    let zone_resp_fields = vec![
        ClusterFieldSchema::new(0, "zoneId", ClusterFieldType::UInt8),
        ClusterFieldSchema::new(1, "status", ClusterFieldType::UInt8),
    ];

    CustomClusterSchema::new_custom(
        AQARA_AMBIENT_SENSING_CONFIGURATION_CLUSTER_ID,
        "AqaraAmbientSensingConfigurationCluster",
        Some(VENDOR_ID_AQARA),
    )
    .with_aliases(["AqaraAmbientSensingConfiguration", "AqaraAmbientSensing"])
    .with_attributes(vec![
        CustomAttributeDef::read_write(0x0000, "installMode", ClusterFieldType::UInt8),
        CustomAttributeDef::read_only(
            0x0001,
            "supportedInstallModes",
            ClusterFieldType::array(ClusterFieldType::UInt8),
        ),
        CustomAttributeDef::read_write(0x0002, "sideInstall", ClusterFieldType::UInt8),
        CustomAttributeDef::read_only(
            0x0003,
            "supportedSideInstalls",
            ClusterFieldType::array(ClusterFieldType::UInt8),
        ),
        CustomAttributeDef::read_write(0x0004, "installHeight", ClusterFieldType::UInt16),
        CustomAttributeDef::read_only(0x0005, "installHeightMin", ClusterFieldType::UInt16),
        CustomAttributeDef::read_only(0x0006, "installHeightMax", ClusterFieldType::UInt16),
        CustomAttributeDef::read_only(0x0007, "installStatus", ClusterFieldType::UInt8),
        CustomAttributeDef::read_only(0x0008, "installAngle", ClusterFieldType::UInt8),
        CustomAttributeDef::read_only(
            0x0010,
            "zones",
            ClusterFieldType::array(zone_struct.clone()),
        ),
        CustomAttributeDef::read_only(0x0011, "maxZones", ClusterFieldType::UInt8),
        CustomAttributeDef::read_write(
            0x0012,
            "entryExitRegionBitmask",
            ClusterFieldType::OctetString,
        ),
        CustomAttributeDef::read_write(
            0x0013,
            "interferenceRegionBitmask",
            ClusterFieldType::OctetString,
        ),
        CustomAttributeDef::read_write(0x0014, "edgeRegionBitmask", ClusterFieldType::OctetString),
        CustomAttributeDef::read_only(0x0016, "learningReportingTimeout", ClusterFieldType::UInt8),
        CustomAttributeDef::read_write(0x0023, "enableHumanCountDetection", ClusterFieldType::Bool),
        CustomAttributeDef::read_write(
            0x0029,
            "enableAiHighPrecisionRecognition",
            ClusterFieldType::Bool,
        ),
        CustomAttributeDef::read_write(
            0x002a,
            "enableAiAdaptiveSensitivity",
            ClusterFieldType::Bool,
        ),
        CustomAttributeDef::read_write(
            0x002b,
            "enableAiEntryExitRegionRecognition",
            ClusterFieldType::Bool,
        ),
        CustomAttributeDef::read_write(
            0x002c,
            "enableAiInterferenceSourceRecognition",
            ClusterFieldType::Bool,
        ),
        CustomAttributeDef::read_write(0x002d, "coordinateReverse", ClusterFieldType::UInt8),
        CustomAttributeDef::read_write(0x002e, "detectionDirection", ClusterFieldType::UInt8),
        CustomAttributeDef::read_write(0x002f, "proximityDistanceLevel", ClusterFieldType::UInt8),
    ])
    .with_commands(vec![
        CustomCommandDef::new(
            0x00,
            "subscribeAutoInterferenceSourceRecognitionData",
            Vec::new(),
        ),
        CustomCommandDef::new(
            0x01,
            "subscribeAutoEdgeRecognitionData",
            vec![ClusterFieldSchema::new(
                0,
                "timeout",
                ClusterFieldType::UInt16,
            )],
        ),
        CustomCommandDef::new(
            0x02,
            "subscribeAiEntryExitRegionRecognitionData",
            Vec::new(),
        ),
        CustomCommandDef::new(0x03, "enableAiSpaceBackgroundLearning", Vec::new()),
        CustomCommandDef::new(
            0x04,
            "appendZone",
            vec![ClusterFieldSchema::new(0, "zone", zone_struct.clone())],
        )
        .with_response(0x05, zone_resp_fields.clone()),
        CustomCommandDef::new(
            0x06,
            "updateZone",
            vec![ClusterFieldSchema::new(0, "zone", zone_struct.clone())],
        )
        .with_response(0x07, zone_resp_fields.clone()),
        CustomCommandDef::new(
            0x08,
            "removeZone",
            vec![ClusterFieldSchema::new(
                0,
                "zoneId",
                ClusterFieldType::UInt8,
            )],
        )
        .with_response(0x09, zone_resp_fields),
        CustomCommandDef::new(
            0x0a,
            "setZones",
            vec![ClusterFieldSchema::new(
                0,
                "zones",
                ClusterFieldType::array(zone_struct),
            )],
        )
        .with_response(
            0x0b,
            vec![ClusterFieldSchema::new(
                0,
                "status",
                ClusterFieldType::UInt8,
            )],
        ),
    ])
}

/// 2. `AqaraRadarSensingUnionCluster` (`0x115ffc0b` / `291503115`).
#[must_use]
pub fn aqara_radar_sensing_union_cluster() -> CustomClusterSchema {
    CustomClusterSchema::new_custom(
        AQARA_RADAR_SENSING_UNION_CLUSTER_ID,
        "AqaraRadarSensingUnionCluster",
        Some(VENDOR_ID_AQARA),
    )
    .with_aliases(["AqaraRadarSensingUnion"])
    .with_attributes(vec![
        CustomAttributeDef::read_only(
            0x0000,
            "childEndpointList",
            ClusterFieldType::array(ClusterFieldType::UInt16),
        ),
        CustomAttributeDef::read_only(0x0001, "zoneId", ClusterFieldType::UInt8),
        CustomAttributeDef::read_only(0x0002, "currentHumanCount", ClusterFieldType::UInt8),
    ])
    .with_events(vec![CustomEventDef::new(
        0x00,
        "motionDetected",
        vec![ClusterFieldSchema::new(
            0,
            "motion",
            ClusterFieldType::UInt8,
        )],
    )])
}

/// 3. `AqaraOccupantLocationCluster` (`0x115ffc0c` / `291503116`).
#[must_use]
pub fn aqara_occupant_location_cluster() -> CustomClusterSchema {
    let target_struct = ClusterFieldType::structure(aqara_target_struct_fields());
    CustomClusterSchema::new_custom(
        AQARA_OCCUPANT_LOCATION_CLUSTER_ID,
        "AqaraOccupantLocationCluster",
        Some(VENDOR_ID_AQARA),
    )
    .with_aliases(["AqaraOccupantLocation"])
    .with_attributes(vec![
        CustomAttributeDef::read_only(0x0000, "maxDetectionTargets", ClusterFieldType::UInt8),
        CustomAttributeDef::read_only(0x0007, "activityState", ClusterFieldType::UInt8),
    ])
    .with_commands(vec![
        CustomCommandDef::new(
            0x00,
            "subscribeLocationData",
            vec![ClusterFieldSchema::new(
                0,
                "timeout",
                ClusterFieldType::UInt16,
            )],
        ),
        CustomCommandDef::new(
            0x01,
            "removeDetectionTarget",
            vec![ClusterFieldSchema::new(
                0,
                "targetId",
                ClusterFieldType::UInt8,
            )],
        ),
    ])
    .with_events(vec![CustomEventDef::new(
        0x00,
        "locationInfo",
        vec![ClusterFieldSchema::new(
            0,
            "targets",
            ClusterFieldType::array(target_struct),
        )],
    )])
}

/// 4. `AqaraLedStripCluster` (`0x115ffc0f` / `291503119`).
#[must_use]
pub fn aqara_led_strip_cluster() -> CustomClusterSchema {
    CustomClusterSchema::new_custom(
        AQARA_LED_STRIP_CLUSTER_ID,
        "AqaraLedStripCluster",
        Some(VENDOR_ID_AQARA),
    )
    .with_aliases(["AqaraLedStrip"])
    .with_attributes(vec![
        CustomAttributeDef::read_write(0x0013, "musicSyncEnabled", ClusterFieldType::Bool),
        CustomAttributeDef::read_write(0x0015, "musicSyncEffect", ClusterFieldType::UInt8),
        CustomAttributeDef::read_write(0x0016, "musicSyncSensitivity", ClusterFieldType::UInt8),
    ])
}

/// Aqara generic custom cluster (`0x115ffc01` / `291503105`).
#[must_use]
pub fn aqara_custom_cluster() -> CustomClusterSchema {
    let mut schema = aqara_ambient_sensing_configuration_cluster();
    schema.id = AQARA_CUSTOM_CLUSTER_ID;
    schema.name = "AqaraCluster".to_string();
    schema.aliases = vec!["AqaraCustomCluster".to_string(), "Aqara".to_string()];
    for extra in [
        CustomAttributeDef::read_write(0x0013, "musicSyncEnabled", ClusterFieldType::Bool),
        CustomAttributeDef::read_write(0x0015, "musicSyncEffect", ClusterFieldType::UInt8),
        CustomAttributeDef::read_write(0x0016, "musicSyncSensitivity", ClusterFieldType::UInt8),
    ] {
        if !schema.attributes.iter().any(|a| a.id == extra.id) {
            schema.attributes.push(extra);
        }
    }
    schema
}

/// Aqara `DoorLock` (`0x0101` / `257`) vendor extension attributes (`0x115f0001..=0x115f0004`).
#[must_use]
pub fn aqara_door_lock_extension() -> CustomClusterSchema {
    CustomClusterSchema::new_extension(
        DOOR_LOCK_CLUSTER_ID,
        "AqaraDoorLockExtension",
        VENDOR_ID_AQARA,
    )
    .with_attributes(vec![
        CustomAttributeDef::read_write(0x115f_0001, "aqaraAutoLockEnabled", ClusterFieldType::Bool),
        CustomAttributeDef::read_write(0x115f_0002, "aqaraPassageMode", ClusterFieldType::Bool),
        CustomAttributeDef::read_write(
            0x115f_0003,
            "aqaraLockSoundVolume",
            ClusterFieldType::UInt8,
        ),
        CustomAttributeDef::read_only(0x115f_0004, "aqaraDoorState", ClusterFieldType::UInt8),
    ])
}

/// 5. `DraftElectricalMeasurementCluster` (`0x00000b04` / `2820`).
#[must_use]
pub fn draft_electrical_measurement_cluster() -> CustomClusterSchema {
    CustomClusterSchema::new_custom(
        DRAFT_ELECTRICAL_MEASUREMENT_CLUSTER_ID,
        "DraftElectricalMeasurementCluster",
        None,
    )
    .with_aliases(["DraftElectricalMeasurement", "ElectricalMeasurement"])
    .with_attributes(vec![
        CustomAttributeDef::read_only(0x0505, "rmsVoltage", ClusterFieldType::UInt32),
        CustomAttributeDef::read_only(0x0508, "rmsCurrent", ClusterFieldType::UInt32),
        CustomAttributeDef::read_only(0x050b, "activePower", ClusterFieldType::Int32),
        CustomAttributeDef::read_only(0x0600, "acVoltageMultiplier", ClusterFieldType::UInt32),
        CustomAttributeDef::read_only(0x0601, "acVoltageDivisor", ClusterFieldType::UInt32),
        CustomAttributeDef::read_only(0x0602, "acCurrentMultiplier", ClusterFieldType::UInt32),
        CustomAttributeDef::read_only(0x0603, "acCurrentDivisor", ClusterFieldType::UInt32),
        CustomAttributeDef::read_only(0x0604, "acPowerMultiplier", ClusterFieldType::UInt32),
        CustomAttributeDef::read_only(0x0605, "acPowerDivisor", ClusterFieldType::UInt32),
    ])
}

/// 6. `EveCluster` (`0x130afc01` / `319486977`, vendor `0x130a` / `4874`).
#[must_use]
pub fn eve_cluster() -> CustomClusterSchema {
    CustomClusterSchema::new_custom(EVE_CLUSTER_ID, "EveCluster", Some(VENDOR_ID_EVE))
        .with_aliases(["Eve", "EveEnergy", "EveEnergyCluster"])
        .with_attributes(vec![
            CustomAttributeDef::read_only(0x130a_0000, "getConfig", ClusterFieldType::OctetString),
            CustomAttributeDef::read_write(0x130a_0001, "setConfig", ClusterFieldType::OctetString),
            CustomAttributeDef::read_only(
                0x130a_0002,
                "loggingMetadata",
                ClusterFieldType::OctetString,
            ),
            CustomAttributeDef::read_only(
                0x130a_0003,
                "loggingData",
                ClusterFieldType::OctetString,
            ),
            CustomAttributeDef::read_only(0x130a_0006, "timesOpened", ClusterFieldType::UInt32),
            CustomAttributeDef::read_only(0x130a_0007, "lastEventTime", ClusterFieldType::UInt32),
            CustomAttributeDef::polled_read_only(
                EVE_ATTR_VOLTAGE,
                "voltage",
                ClusterFieldType::Float32,
            ),
            CustomAttributeDef::polled_read_only(
                EVE_ATTR_CURRENT,
                "current",
                ClusterFieldType::Float32,
            ),
            CustomAttributeDef::polled_read_only(EVE_ATTR_WATT, "watt", ClusterFieldType::Float32),
            CustomAttributeDef::polled_read_only(
                EVE_ATTR_WATT_ACCUMULATED,
                "wattAccumulated",
                ClusterFieldType::Float32,
            ),
            CustomAttributeDef::read_only(0x130a_000c, "statusFault", ClusterFieldType::UInt8),
            CustomAttributeDef::read_only(
                0x130a_000d,
                "motionSensitivity",
                ClusterFieldType::UInt32,
            ),
            CustomAttributeDef::read_only(
                0x130a_000e,
                "wattAccumulatedControlPoint",
                ClusterFieldType::UInt32,
            ),
            CustomAttributeDef::read_only(
                0x130a_0010,
                "obstructionDetected",
                ClusterFieldType::Bool,
            ),
            CustomAttributeDef::read_write(0x130a_0011, "childLock", ClusterFieldType::Bool),
            CustomAttributeDef::read_only(0x130a_0012, "rloc16", ClusterFieldType::UInt16),
            CustomAttributeDef::read_only(0x130a_0013, "altitude", ClusterFieldType::Float32),
            CustomAttributeDef::read_only(0x130a_0014, "pressure", ClusterFieldType::Float32),
            CustomAttributeDef::read_only(0x130a_0015, "weatherTrend", ClusterFieldType::UInt32),
            CustomAttributeDef::read_only(0x130a_0017, "windowOpenMode", ClusterFieldType::Bool),
            CustomAttributeDef::read_only(0x130a_0018, "valvePosition", ClusterFieldType::UInt32),
        ])
}

/// Eve Weather custom cluster (`0x130afc02` / `319486978`, vendor `0x130a`).
#[must_use]
pub fn eve_weather_cluster() -> CustomClusterSchema {
    CustomClusterSchema::new_custom(
        EVE_WEATHER_CLUSTER_ID,
        "EveWeatherCluster",
        Some(VENDOR_ID_EVE),
    )
    .with_aliases(["EveWeather"])
    .with_attributes(vec![
        CustomAttributeDef::read_only(0x130a_0013, "altitude", ClusterFieldType::Float32),
        CustomAttributeDef::read_only(0x130a_0014, "pressure", ClusterFieldType::Float32),
        CustomAttributeDef::read_only(0x130a_0015, "weatherTrend", ClusterFieldType::UInt32),
        CustomAttributeDef::read_only(0x0000, "temperature", ClusterFieldType::Float32),
        CustomAttributeDef::read_only(0x0001, "humidity", ClusterFieldType::Float32),
    ])
}

/// 7. `HeimanCluster` (`0x120bfc01` / `302775297`, vendor `0x120b`).
#[must_use]
pub fn heiman_cluster() -> CustomClusterSchema {
    CustomClusterSchema::new_custom(HEIMAN_CLUSTER_ID, "HeimanCluster", Some(VENDOR_ID_HEIMAN))
        .with_aliases(["Heiman"])
        .with_attributes(vec![
            CustomAttributeDef::read_only(0x0010, "tamperAlarm", ClusterFieldType::UInt8),
            CustomAttributeDef::read_only(0x0011, "preheatingState", ClusterFieldType::UInt8),
            CustomAttributeDef::read_only(0x0012, "noDisturbingState", ClusterFieldType::UInt8),
            CustomAttributeDef::read_only(0x0013, "sensorType", ClusterFieldType::UInt8),
            CustomAttributeDef::read_write(0x0014, "sirenActive", ClusterFieldType::UInt8),
            CustomAttributeDef::read_write(0x0015, "alarmMute", ClusterFieldType::UInt8),
            CustomAttributeDef::read_write(0x0016, "lowPowerMode", ClusterFieldType::UInt8),
            CustomAttributeDef::read_write(0x1004, "indicatorEnable", ClusterFieldType::UInt8),
        ])
        .with_commands(vec![
            CustomCommandDef::new(
                0x00,
                "mutingSensor",
                vec![ClusterFieldSchema::new(
                    0,
                    "mutingTime",
                    ClusterFieldType::UInt16,
                )],
            ),
            CustomCommandDef::new(
                0x01,
                "sirenActivate",
                vec![
                    ClusterFieldSchema::new(0, "sirenType", ClusterFieldType::UInt8),
                    ClusterFieldSchema::new(1, "volume", ClusterFieldType::UInt8),
                    ClusterFieldSchema::new(2, "duration", ClusterFieldType::UInt16),
                ],
            ),
        ])
}

/// 8. `IkeaValveCalibrationCluster` (`0x117cfc01` / `293403649`, vendor `0x117c`).
#[must_use]
pub fn ikea_valve_calibration_cluster() -> CustomClusterSchema {
    CustomClusterSchema::new_custom(
        IKEA_VALVE_CALIBRATION_CLUSTER_ID,
        "IkeaValveCalibrationCluster",
        Some(VENDOR_ID_IKEA),
    )
    .with_aliases(["IkeaValveCalibration", "IkeaCluster"])
    .with_attributes(vec![
        CustomAttributeDef::read_only(0x0000, "calibrationStatus", ClusterFieldType::UInt8),
        CustomAttributeDef::read_only(0x0001, "lastCalibrationError", ClusterFieldType::UInt8),
    ])
    .with_commands(vec![CustomCommandDef::new(
        0x00,
        "triggerCalibration",
        Vec::new(),
    )])
}

/// IKEA alternative vendor cluster (`0x117cfa01` / `293403137`, vendor `0x117c`).
#[must_use]
pub fn ikea_custom_cluster() -> CustomClusterSchema {
    let mut schema = ikea_valve_calibration_cluster();
    schema.id = IKEA_CUSTOM_CLUSTER_ID;
    schema.name = "IkeaCustomCluster".to_string();
    schema.aliases = vec!["Ikea".to_string()];
    schema
}

/// 9. `InovelliCluster` (`0x122ffc31` / `305134641`, vendor `0x122f`).
#[must_use]
pub fn inovelli_cluster() -> CustomClusterSchema {
    CustomClusterSchema::new_custom(
        INOVELLI_CLUSTER_ID,
        "InovelliCluster",
        Some(VENDOR_ID_INOVELLI),
    )
    .with_aliases(["Inovelli"])
    .with_attributes(vec![
        CustomAttributeDef::read_write(
            0x122f_0061,
            "ledIndicatorIntensityOn",
            ClusterFieldType::UInt32,
        ),
        CustomAttributeDef::read_write(
            0x122f_0062,
            "ledIndicatorIntensityOff",
            ClusterFieldType::UInt32,
        ),
        CustomAttributeDef::read_write(
            0x122f_0106,
            "clearNotificationWithConfigDoubleTap",
            ClusterFieldType::Bool,
        ),
    ])
}

/// Inovelli alternative cluster (`0x122ffc01` / `305134593`, vendor `0x122f`).
#[must_use]
pub fn inovelli_alt_cluster() -> CustomClusterSchema {
    let mut schema = inovelli_cluster();
    schema.id = INOVELLI_ALT_CLUSTER_ID;
    schema.name = "InovelliAltCluster".to_string();
    schema.aliases = vec!["InovelliCustom".to_string()];
    schema
}

/// 10. `NeoCluster` (`0x125dfc11` / `308149265`, vendor `0x125d`).
#[must_use]
pub fn neo_cluster() -> CustomClusterSchema {
    CustomClusterSchema::new_custom(NEO_CLUSTER_ID, "NeoCluster", Some(VENDOR_ID_NEO))
        .with_aliases(["Neo"])
        .with_attributes(vec![
            CustomAttributeDef::read_only(0x125d_0021, "wattAccumulated", ClusterFieldType::UInt32),
            CustomAttributeDef::read_only(0x125d_0022, "current", ClusterFieldType::UInt32),
            CustomAttributeDef::read_only(0x125d_0023, "watt", ClusterFieldType::UInt32),
            CustomAttributeDef::read_only(0x125d_0024, "voltage", ClusterFieldType::UInt32),
        ])
}

/// Neo alternative cluster (`0x131dfc01` / `320732161`).
#[must_use]
pub fn neo_alt_cluster() -> CustomClusterSchema {
    let mut schema = neo_cluster();
    schema.id = NEO_ALT_CLUSTER_ID;
    schema.name = "NeoAltCluster".to_string();
    schema.vendor_id = Some(0x131d);
    schema.aliases = vec!["NeoCustom".to_string()];
    schema
}

/// 11. `TclDehumidifierCluster` (`0x1334fc03` / `322239491`, vendor `0x1334`).
#[must_use]
pub fn tcl_dehumidifier_cluster() -> CustomClusterSchema {
    CustomClusterSchema::new_custom(
        TCL_DEHUMIDIFIER_CLUSTER_ID,
        "TclDehumidifierCluster",
        Some(VENDOR_ID_TCL),
    )
    .with_aliases(["TclDehumidifier", "TclCluster"])
    .with_attributes(vec![
        CustomAttributeDef::read_write(0x0000, "mode", ClusterFieldType::UInt8),
        CustomAttributeDef::read_write(0x0001, "targetHumidity", ClusterFieldType::UInt8),
        CustomAttributeDef::read_only(0x0002, "currentHumidity", ClusterFieldType::UInt8),
        CustomAttributeDef::read_only(0x0003, "waterBucketFull", ClusterFieldType::Bool),
        CustomAttributeDef::read_only(0x0004, "filterAlert", ClusterFieldType::Bool),
        CustomAttributeDef::read_only(0x0005, "errorCodes", ClusterFieldType::Utf8String),
        CustomAttributeDef::read_only(0x0006, "featureSet", ClusterFieldType::Utf8String),
    ])
}

/// TCL alternative cluster (`0x125dfc01` / `308149249`).
#[must_use]
pub fn tcl_alt_cluster() -> CustomClusterSchema {
    let mut schema = tcl_dehumidifier_cluster();
    schema.id = TCL_ALT_CLUSTER_ID;
    schema.name = "TclAltCluster".to_string();
    schema.vendor_id = Some(0x125d);
    schema.aliases = vec!["TclCustom".to_string()];
    schema
}

/// 12. `ThirdRealityMeteringCluster` (`0x130dfc02` / `319683586`, vendor `0x130d`).
#[must_use]
pub fn third_reality_metering_cluster() -> CustomClusterSchema {
    CustomClusterSchema::new_custom(
        THIRD_REALITY_METERING_CLUSTER_ID,
        "ThirdRealityMeteringCluster",
        Some(VENDOR_ID_THIRD_REALITY),
    )
    .with_aliases(["ThirdRealityMetering", "ThirdRealityCluster"])
    .with_attributes(vec![
        CustomAttributeDef::read_only(
            0x0000,
            "currentSummationDelivered",
            ClusterFieldType::UInt32,
        ),
        CustomAttributeDef::read_only(0x0400, "instantaneousDemand", ClusterFieldType::Int32),
        CustomAttributeDef::read_only(0x0301, "multiplier", ClusterFieldType::UInt32),
        CustomAttributeDef::read_only(0x0302, "divisor", ClusterFieldType::UInt32),
    ])
}

/// ThirdReality alternative cluster (`0x1233fc01` / `305396737`).
#[must_use]
pub fn third_reality_alt_cluster() -> CustomClusterSchema {
    let mut schema = third_reality_metering_cluster();
    schema.id = THIRD_REALITY_ALT_CLUSTER_ID;
    schema.name = "ThirdRealityAltCluster".to_string();
    schema.vendor_id = Some(0x1233);
    schema.aliases = vec!["ThirdRealityCustom".to_string()];
    schema
}

/// ThirdReality Radar custom cluster (`0x1407fc01` / `336067585`).
#[must_use]
pub fn third_reality_radar_cluster() -> CustomClusterSchema {
    CustomClusterSchema::new_custom(
        THIRD_REALITY_RADAR_CLUSTER_ID,
        "ThirdRealityRadarCluster",
        Some(0x1407),
    )
    .with_aliases(["ThirdRealityRadar"])
    .with_attributes(vec![
        CustomAttributeDef::read_write(0x0000, "radarSensitivity", ClusterFieldType::UInt8),
        CustomAttributeDef::read_only(0x0001, "presenceDetected", ClusterFieldType::Bool),
        CustomAttributeDef::read_write(0x0002, "detectionDistance", ClusterFieldType::UInt16),
    ])
}

/// 13. `UnitTestingCluster` (`0xfff1fc05` / `4294048773`, vendor `0xfff1`).
#[must_use]
pub fn unit_testing_cluster() -> CustomClusterSchema {
    let simple_struct = ClusterFieldType::structure(unit_testing_simple_struct_fields());
    CustomClusterSchema::new_custom(
        UNIT_TESTING_CLUSTER_ID,
        "UnitTestingCluster",
        Some(VENDOR_ID_CHIP_TEST),
    )
    .with_aliases(["UnitTesting", "TestCluster"])
    .with_attributes(vec![
        CustomAttributeDef::read_write(0x0000, "boolean", ClusterFieldType::Bool),
        CustomAttributeDef::read_write(0x0001, "bitmap8", ClusterFieldType::Bitmap32),
        CustomAttributeDef::read_write(0x0002, "bitmap16", ClusterFieldType::Bitmap32),
        CustomAttributeDef::read_write(0x0003, "bitmap32", ClusterFieldType::Bitmap32),
        CustomAttributeDef::read_write(0x0005, "int8u", ClusterFieldType::UInt8),
        CustomAttributeDef::read_write(0x0006, "int16u", ClusterFieldType::UInt16),
        CustomAttributeDef::read_write(0x0007, "int32u", ClusterFieldType::UInt32),
        CustomAttributeDef::read_write(0x0008, "int64u", ClusterFieldType::UInt64),
        CustomAttributeDef::read_write(0x0009, "int8s", ClusterFieldType::Int8),
        CustomAttributeDef::read_write(0x000a, "int16s", ClusterFieldType::Int16),
        CustomAttributeDef::read_write(0x000b, "int32s", ClusterFieldType::Int32),
        CustomAttributeDef::read_write(0x000c, "int64s", ClusterFieldType::Int64),
        CustomAttributeDef::read_write(0x0017, "floatSingle", ClusterFieldType::Float32),
        CustomAttributeDef::read_write(0x0018, "floatDouble", ClusterFieldType::Float64),
        CustomAttributeDef::read_write(0x0019, "octetString", ClusterFieldType::OctetString),
        CustomAttributeDef::read_write(0x001f, "charString", ClusterFieldType::Utf8String),
        CustomAttributeDef::read_write(0x0020, "epochUs", ClusterFieldType::EpochUs),
        CustomAttributeDef::read_write(0x0021, "epochS", ClusterFieldType::EpochS),
        CustomAttributeDef::read_write(0x0025, "structAttr", simple_struct.clone()),
        CustomAttributeDef::read_write(
            0x002a,
            "listLongOctetString",
            ClusterFieldType::array(ClusterFieldType::OctetString),
        ),
        CustomAttributeDef::read_write(0x0030, "timedWriteBoolean", ClusterFieldType::Bool),
        CustomAttributeDef::read_write(0x0031, "generalErrorBoolean", ClusterFieldType::Bool),
        CustomAttributeDef::read_write(
            0x4005,
            "nullableFloatSingle",
            ClusterFieldType::nullable(ClusterFieldType::Float32),
        ),
        CustomAttributeDef::read_write(
            0x4019,
            "nullableStruct",
            ClusterFieldType::nullable(simple_struct.clone()),
        ),
    ])
    .with_commands(vec![
        CustomCommandDef::new(0x00, "test", Vec::new()),
        CustomCommandDef::new(
            0x04,
            "testAddArguments",
            vec![
                ClusterFieldSchema::new(0, "arg1", ClusterFieldType::UInt8),
                ClusterFieldSchema::new(1, "arg2", ClusterFieldType::UInt8),
            ],
        )
        .with_response(
            0x01,
            vec![ClusterFieldSchema::new(
                0,
                "returnValue",
                ClusterFieldType::UInt8,
            )],
        ),
        CustomCommandDef::new(
            0x05,
            "testSimpleArgumentRequest",
            vec![ClusterFieldSchema::new(0, "arg1", ClusterFieldType::Bool)],
        )
        .with_response(
            0x02,
            vec![ClusterFieldSchema::new(
                0,
                "returnValue",
                ClusterFieldType::Bool,
            )],
        ),
        CustomCommandDef::new(
            0x06,
            "testStructArrayArgumentRequest",
            vec![
                ClusterFieldSchema::new(0, "arg1", ClusterFieldType::array(simple_struct.clone())),
                ClusterFieldSchema::new(1, "arg2", ClusterFieldType::array(ClusterFieldType::Bool)),
            ],
        )
        .with_response(
            0x03,
            vec![
                ClusterFieldSchema::new(0, "arg1", ClusterFieldType::array(simple_struct)),
                ClusterFieldSchema::new(1, "arg6", ClusterFieldType::Bool),
            ],
        ),
    ])
    .with_events(vec![CustomEventDef::new(
        0x01,
        "testEvent",
        vec![
            ClusterFieldSchema::new(1, "arg1", ClusterFieldType::UInt8),
            ClusterFieldSchema::new(2, "arg2", ClusterFieldType::UInt8),
            ClusterFieldSchema::new(3, "arg3", ClusterFieldType::Bool),
        ],
    )])
}

/// CHIP `FaultInjectionCluster` (`0xfff1fc06` / `4294048774`, vendor `0xfff1`).
#[must_use]
pub fn fault_injection_cluster() -> CustomClusterSchema {
    CustomClusterSchema::new_custom(
        FAULT_INJECTION_CLUSTER_ID,
        "FaultInjectionCluster",
        Some(VENDOR_ID_CHIP_TEST),
    )
    .with_aliases(["FaultInjection"])
    .with_commands(vec![
        CustomCommandDef::new(
            0x00,
            "failAtFault",
            vec![
                ClusterFieldSchema::new(0, "type", ClusterFieldType::UInt8),
                ClusterFieldSchema::new(1, "id", ClusterFieldType::UInt32),
                ClusterFieldSchema::new(2, "numCallsToSkip", ClusterFieldType::UInt32),
                ClusterFieldSchema::new(3, "numCallsToFail", ClusterFieldType::UInt32),
                ClusterFieldSchema::new(4, "takeMutex", ClusterFieldType::Bool),
            ],
        ),
        CustomCommandDef::new(
            0x01,
            "failRandomlyAtFault",
            vec![
                ClusterFieldSchema::new(0, "type", ClusterFieldType::UInt8),
                ClusterFieldSchema::new(1, "id", ClusterFieldType::UInt32),
                ClusterFieldSchema::new(2, "percentage", ClusterFieldType::UInt8),
            ],
        ),
    ])
}

/// CHIP `SampleMeiCluster` (`0xfff1fc20` / `4294048800`, vendor `0xfff1`).
#[must_use]
pub fn sample_mei_cluster() -> CustomClusterSchema {
    CustomClusterSchema::new_custom(
        SAMPLE_MEI_CLUSTER_ID,
        "SampleMeiCluster",
        Some(VENDOR_ID_CHIP_TEST),
    )
    .with_aliases(["SampleMei"])
    .with_attributes(vec![CustomAttributeDef::read_write(
        0x0000,
        "flipFlop",
        ClusterFieldType::Bool,
    )])
    .with_commands(vec![
        CustomCommandDef::new(0x00, "ping", Vec::new()).with_response(
            0x01,
            vec![ClusterFieldSchema::new(
                0,
                "count",
                ClusterFieldType::UInt32,
            )],
        ),
        CustomCommandDef::new(
            0x02,
            "addArguments",
            vec![
                ClusterFieldSchema::new(0, "arg1", ClusterFieldType::UInt8),
                ClusterFieldSchema::new(1, "arg2", ClusterFieldType::UInt8),
            ],
        )
        .with_response(
            0x03,
            vec![ClusterFieldSchema::new(
                0,
                "returnValue",
                ClusterFieldType::UInt8,
            )],
        ),
    ])
    .with_events(vec![CustomEventDef::new(
        0x00,
        "pingCountEvent",
        vec![
            ClusterFieldSchema::new(1, "count", ClusterFieldType::UInt32),
            ClusterFieldSchema::new(2, "fabricIndex", ClusterFieldType::UInt8),
        ],
    )])
}

/// 14. `WagoCluster` (`0x1534fc00` / `355793920`, vendor `0x1534`).
#[must_use]
pub fn wago_cluster() -> CustomClusterSchema {
    CustomClusterSchema::new_custom(WAGO_CLUSTER_ID, "WagoCluster", Some(VENDOR_ID_WAGO))
        .with_aliases(["Wago", "WagoCustomCluster"])
        .with_attributes(vec![
            CustomAttributeDef::read_write(
                0x0000_0000,
                "directlyConnected",
                ClusterFieldType::Bool,
            ),
            CustomAttributeDef::read_write(0x0000_0001, "switchType", ClusterFieldType::UInt8),
        ])
}

/// WAGO alternative custom cluster (`0x132cfc01` / `321715201`).
#[must_use]
pub fn wago_alt_cluster() -> CustomClusterSchema {
    let mut schema = wago_cluster();
    schema.id = WAGO_ALT_CLUSTER_ID;
    schema.name = "WagoAltCluster".to_string();
    schema.vendor_id = Some(0x132c);
    schema.aliases = vec!["WagoAlt".to_string()];
    schema
}

/// WAGO `WindowCovering` (`0x0102` / `258`) vendor extension attributes (`0x15340001..=0x15340005`).
#[must_use]
pub fn wago_window_covering_extension() -> CustomClusterSchema {
    CustomClusterSchema::new_extension(
        WINDOW_COVERING_CLUSTER_ID,
        "WagoWindowCoveringExtension",
        VENDOR_ID_WAGO,
    )
    .with_attributes(vec![
        CustomAttributeDef::read_write(
            WAGO_ATTR_TRAVEL_TIME_UP,
            "WagoTravelTimeUp",
            ClusterFieldType::UInt32,
        ),
        CustomAttributeDef::read_write(
            WAGO_ATTR_TRAVEL_TIME_DOWN,
            "WagoTravelTimeDown",
            ClusterFieldType::UInt32,
        ),
        CustomAttributeDef::read_write(
            WAGO_ATTR_SLAT_ROTATION_TIME,
            "WagoSlatRotationTime",
            ClusterFieldType::UInt32,
        ),
        CustomAttributeDef::read_write(
            WAGO_ATTR_MANUAL_MODE,
            "WagoManualMode",
            ClusterFieldType::Bool,
        ),
        CustomAttributeDef::read_write(
            WAGO_ATTR_BLIND_TYPE,
            "WagoBlindType",
            ClusterFieldType::UInt8,
        ),
    ])
}

/// 15. `YeelightBasicCluster` (`0x1312fc00` / `320011264`, vendor `0x1312`).
#[must_use]
pub fn yeelight_basic_cluster() -> CustomClusterSchema {
    CustomClusterSchema::new_custom(
        YEELIGHT_BASIC_CLUSTER_ID,
        "YeelightBasicCluster",
        Some(VENDOR_ID_YEELIGHT),
    )
    .with_aliases(["YeelightBasic"])
    .with_attributes(vec![
        CustomAttributeDef::read_only(0x1312_0000, "yeelightId", ClusterFieldType::UInt32),
        CustomAttributeDef::read_only(0x1312_0001, "softwareVersion", ClusterFieldType::UInt32),
        CustomAttributeDef::read_only(
            0x1312_0002,
            "softwareVersionString",
            ClusterFieldType::Utf8String,
        ),
    ])
}

/// 16. `YeelightBasicConfigCluster` (`0x1312fc01` / `320011265`, vendor `0x1312`).
#[must_use]
pub fn yeelight_basic_config_cluster() -> CustomClusterSchema {
    CustomClusterSchema::new_custom(
        YEELIGHT_BASIC_CONFIG_CLUSTER_ID,
        "YeelightBasicConfigCluster",
        Some(VENDOR_ID_YEELIGHT),
    )
    .with_aliases(["YeelightBasicConfig", "YeelightCluster", "Yeelight"])
    .with_attributes(vec![
        CustomAttributeDef::read_write(0x1312_0001, "lanControl", ClusterFieldType::Bool),
        CustomAttributeDef::read_only(0x1312_0002, "micMusicOnOff", ClusterFieldType::Bool),
        CustomAttributeDef::read_only(0x1312_0003, "micMusicEffectId", ClusterFieldType::UInt64),
    ])
    .with_commands(vec![CustomCommandDef::new(
        0x1312_0000,
        "setMicMusicMode",
        vec![
            ClusterFieldSchema::new(0, "on", ClusterFieldType::Bool),
            ClusterFieldSchema::optional(1, "effectId", ClusterFieldType::UInt64),
            ClusterFieldSchema::optional(
                2,
                "palette",
                ClusterFieldType::array(ClusterFieldType::UInt32),
            ),
        ],
    )])
}

/// 17. `YeelightCubeControlCluster` (`0x1312fc02` / `320011266`, vendor `0x1312`).
#[must_use]
pub fn yeelight_cube_control_cluster() -> CustomClusterSchema {
    CustomClusterSchema::new_custom(
        YEELIGHT_CUBE_CONTROL_CLUSTER_ID,
        "YeelightCubeControlCluster",
        Some(VENDOR_ID_YEELIGHT),
    )
    .with_aliases(["YeelightCubeControl"])
    .with_attributes(vec![
        CustomAttributeDef::read_only(
            0x1312_0000,
            "cubeTopology",
            ClusterFieldType::array(ClusterFieldType::UInt8),
        ),
        CustomAttributeDef::read_write(0x1312_0001, "rotationAngle", ClusterFieldType::UInt8),
    ])
    .with_commands(vec![CustomCommandDef::new(
        0x1312_0002,
        "updateTopology",
        vec![ClusterFieldSchema::new(
            0,
            "topology",
            ClusterFieldType::array(ClusterFieldType::UInt8),
        )],
    )])
}

/// 18a. `YeelightEnhancedColorEffectConfigV2Cluster` (`0x1312fc05` / `320011269`, vendor `0x1312`).
#[must_use]
pub fn yeelight_enhanced_color_effect_config_v2_cluster() -> CustomClusterSchema {
    CustomClusterSchema::new_custom(
        YEELIGHT_ENHANCED_COLOR_EFFECT_CONFIG_V2_CLUSTER_ID,
        "YeelightEnhancedColorEffectConfigV2Cluster",
        Some(VENDOR_ID_YEELIGHT),
    )
    .with_aliases(["YeelightEnhancedColorEffectConfigV2"])
    .with_attributes(vec![
        CustomAttributeDef::read_only(0x1312_0000, "effectId", ClusterFieldType::UInt64),
        CustomAttributeDef::read_only(0x1312_0001, "customId", ClusterFieldType::UInt64),
    ])
    .with_commands(vec![
        CustomCommandDef::new(
            0x1312_0000,
            "setEffect",
            vec![
                ClusterFieldSchema::new(0, "effectId", ClusterFieldType::UInt64),
                ClusterFieldSchema::optional(1, "customId", ClusterFieldType::UInt64),
            ],
        ),
        CustomCommandDef::new(
            0x1312_0002,
            "setRate",
            vec![ClusterFieldSchema::new(0, "rate", ClusterFieldType::UInt8)],
        ),
        CustomCommandDef::new(
            0x1312_0006,
            "setMixer",
            vec![ClusterFieldSchema::new(0, "mixer", ClusterFieldType::UInt8)],
        ),
        CustomCommandDef::new(
            0x1312_0007,
            "setData",
            vec![ClusterFieldSchema::new(
                0,
                "data",
                ClusterFieldType::OctetString,
            )],
        ),
        CustomCommandDef::new(
            0x1312_0008,
            "setDirection",
            vec![ClusterFieldSchema::new(
                0,
                "direction",
                ClusterFieldType::UInt8,
            )],
        ),
        CustomCommandDef::new(0x1312_0009, "resetEffect", Vec::new()),
        CustomCommandDef::new(
            0x1312_000a,
            "updatePersistEffectList",
            vec![ClusterFieldSchema::new(
                0,
                "effects",
                ClusterFieldType::array(ClusterFieldType::UInt64),
            )],
        ),
        CustomCommandDef::new(0x1312_000b, "getPersistEffectList", Vec::new()).with_response(
            0x1312_0001,
            vec![ClusterFieldSchema::new(
                0,
                "effects",
                ClusterFieldType::array(ClusterFieldType::UInt64),
            )],
        ),
        CustomCommandDef::new(
            0x1312_000c,
            "deletePersistEffect",
            vec![ClusterFieldSchema::new(
                0,
                "effectId",
                ClusterFieldType::UInt64,
            )],
        ),
        CustomCommandDef::new(0x1312_000d, "getCurrentEffect", Vec::new()).with_response(
            0x1312_0003,
            vec![
                ClusterFieldSchema::new(0, "effectId", ClusterFieldType::UInt64),
                ClusterFieldSchema::new(1, "customId", ClusterFieldType::UInt64),
            ],
        ),
        CustomCommandDef::new(
            0x1312_000e,
            "setPresetsEffect",
            vec![ClusterFieldSchema::new(
                0,
                "presetId",
                ClusterFieldType::UInt8,
            )],
        ),
        CustomCommandDef::new(
            0x1312_000f,
            "sendGifDataFragment",
            vec![
                ClusterFieldSchema::new(0, "offset", ClusterFieldType::UInt32),
                ClusterFieldSchema::new(1, "data", ClusterFieldType::OctetString),
            ],
        )
        .with_response(
            0x1312_0004,
            vec![ClusterFieldSchema::new(
                0,
                "status",
                ClusterFieldType::UInt8,
            )],
        ),
    ])
}

/// 18b. `YeelightOverTheAirCluster` (`0x1312fc11` / `320011281`, vendor `0x1312`).
#[must_use]
pub fn yeelight_over_the_air_cluster() -> CustomClusterSchema {
    CustomClusterSchema::new_custom(
        YEELIGHT_OVER_THE_AIR_CLUSTER_ID,
        "YeelightOverTheAirCluster",
        Some(VENDOR_ID_YEELIGHT),
    )
    .with_aliases(["YeelightOverTheAir"])
    .with_attributes(vec![
        CustomAttributeDef::read_only(0x1312_0000, "yeeUpdateState", ClusterFieldType::UInt8),
        CustomAttributeDef::read_only(
            0x1312_0001,
            "progress",
            ClusterFieldType::nullable(ClusterFieldType::UInt8),
        ),
    ])
}

// ============================================================================
// Matter 1.6 Camera & WebRTC Cluster Schemas (`0x0551`, `0x0553`, `0x0554`, `0x0556`)
// ============================================================================

/// Resolution struct (`VideoResolutionStruct`: tag `0` `width: uint16`, tag `1` `height: uint16`).
#[must_use]
pub fn camera_resolution_struct_fields() -> Vec<ClusterFieldSchema> {
    vec![
        ClusterFieldSchema::new(0, "width", ClusterFieldType::UInt16),
        ClusterFieldSchema::new(1, "height", ClusterFieldType::UInt16),
    ]
}

/// Matter 1.6 `CameraAVStreamManagement` (`0x0551` / `1361`) cluster schema.
#[must_use]
pub fn camera_av_stream_management_cluster() -> CustomClusterSchema {
    let res_struct = ClusterFieldType::structure(camera_resolution_struct_fields());
    let rate_distortion_struct = ClusterFieldType::structure(vec![
        ClusterFieldSchema::new(0, "codec", ClusterFieldType::UInt8),
        ClusterFieldSchema::new(1, "resolution", res_struct.clone()),
        ClusterFieldSchema::new(2, "minBitRate", ClusterFieldType::UInt32),
    ]);
    let mic_caps_struct = ClusterFieldType::structure(vec![
        ClusterFieldSchema::new(
            0,
            "supportedCodecs",
            ClusterFieldType::array(ClusterFieldType::UInt8),
        ),
        ClusterFieldSchema::new(1, "maxNumberOfChannels", ClusterFieldType::UInt8),
        ClusterFieldSchema::new(
            2,
            "supportedSampleRates",
            ClusterFieldType::array(ClusterFieldType::UInt32),
        ),
        ClusterFieldSchema::new(
            3,
            "supportedBitDepths",
            ClusterFieldType::array(ClusterFieldType::UInt8),
        ),
    ]);
    let snapshot_cap_struct = ClusterFieldType::structure(vec![
        ClusterFieldSchema::new(0, "resolution", res_struct.clone()),
        ClusterFieldSchema::new(1, "maxFrameRate", ClusterFieldType::UInt16),
        ClusterFieldSchema::new(2, "imageCodec", ClusterFieldType::UInt8),
        ClusterFieldSchema::new(3, "requiresEncodedPixels", ClusterFieldType::Bool),
        ClusterFieldSchema::optional(4, "requiresHardwareEncoder", ClusterFieldType::Bool),
    ]);
    let video_stream_struct = ClusterFieldType::structure(vec![
        ClusterFieldSchema::new(0, "videoStreamId", ClusterFieldType::UInt16),
        ClusterFieldSchema::new(1, "streamUsage", ClusterFieldType::UInt8),
        ClusterFieldSchema::new(2, "videoCodec", ClusterFieldType::UInt8),
        ClusterFieldSchema::new(3, "minFrameRate", ClusterFieldType::UInt16),
        ClusterFieldSchema::new(4, "maxFrameRate", ClusterFieldType::UInt16),
        ClusterFieldSchema::new(5, "minResolution", res_struct.clone()),
        ClusterFieldSchema::new(6, "maxResolution", res_struct.clone()),
        ClusterFieldSchema::new(7, "minBitRate", ClusterFieldType::UInt32),
        ClusterFieldSchema::new(8, "maxBitRate", ClusterFieldType::UInt32),
        ClusterFieldSchema::new(9, "keyFrameInterval", ClusterFieldType::UInt32),
        ClusterFieldSchema::optional(10, "watermarkEnabled", ClusterFieldType::Bool),
        ClusterFieldSchema::optional(11, "osdEnabled", ClusterFieldType::Bool),
        ClusterFieldSchema::optional(12, "referenceCount", ClusterFieldType::UInt16),
    ]);
    let audio_stream_struct = ClusterFieldType::structure(vec![
        ClusterFieldSchema::new(0, "audioStreamId", ClusterFieldType::UInt16),
        ClusterFieldSchema::new(1, "streamUsage", ClusterFieldType::UInt8),
        ClusterFieldSchema::new(2, "audioCodec", ClusterFieldType::UInt8),
        ClusterFieldSchema::new(3, "channelCount", ClusterFieldType::UInt8),
        ClusterFieldSchema::new(4, "sampleRate", ClusterFieldType::UInt32),
        ClusterFieldSchema::new(5, "bitRate", ClusterFieldType::UInt32),
        ClusterFieldSchema::new(6, "bitDepth", ClusterFieldType::UInt8),
        ClusterFieldSchema::optional(7, "referenceCount", ClusterFieldType::UInt16),
    ]);
    let snapshot_stream_struct = ClusterFieldType::structure(vec![
        ClusterFieldSchema::new(0, "snapshotStreamId", ClusterFieldType::UInt16),
        ClusterFieldSchema::new(1, "imageCodec", ClusterFieldType::UInt8),
        ClusterFieldSchema::new(2, "frameRate", ClusterFieldType::UInt16),
        ClusterFieldSchema::new(3, "minResolution", res_struct.clone()),
        ClusterFieldSchema::new(4, "maxResolution", res_struct.clone()),
        ClusterFieldSchema::new(5, "quality", ClusterFieldType::UInt8),
        ClusterFieldSchema::optional(6, "referenceCount", ClusterFieldType::UInt16),
        ClusterFieldSchema::optional(7, "encodedPixels", ClusterFieldType::Bool),
        ClusterFieldSchema::optional(8, "hardwareEncoder", ClusterFieldType::Bool),
        ClusterFieldSchema::optional(9, "watermarkEnabled", ClusterFieldType::Bool),
        ClusterFieldSchema::optional(10, "osdEnabled", ClusterFieldType::Bool),
    ]);

    CustomClusterSchema::new_standard(
        CAMERA_AV_STREAM_MANAGEMENT_CLUSTER_ID,
        "CameraAVStreamManagement",
    )
    .with_aliases([
        "CameraAvStreamManagement",
        "CameraAVStreamManagementCluster",
    ])
    .with_attributes(vec![
        CustomAttributeDef::read_only(0x0000, "maxConcurrentEncoders", ClusterFieldType::UInt32),
        CustomAttributeDef::read_only(0x0001, "maxEncodedPixelRate", ClusterFieldType::UInt64),
        CustomAttributeDef::read_only(0x0002, "videoSensorParams", res_struct.clone()),
        CustomAttributeDef::read_only(0x0003, "nightVisionUsesInfrared", ClusterFieldType::Bool),
        CustomAttributeDef::read_only(0x0004, "minViewportResolution", res_struct.clone()),
        CustomAttributeDef::read_only(
            0x0005,
            "rateDistortionTradeOffPoints",
            ClusterFieldType::array(rate_distortion_struct),
        ),
        CustomAttributeDef::read_only(0x0006, "maxContentBufferSize", ClusterFieldType::UInt32),
        CustomAttributeDef::read_only(0x0007, "microphoneCapabilities", mic_caps_struct),
        CustomAttributeDef::read_only(0x0009, "twoWayTalkSupport", ClusterFieldType::UInt8),
        CustomAttributeDef::read_only(
            0x000a,
            "snapshotCapabilities",
            ClusterFieldType::array(snapshot_cap_struct),
        ),
        CustomAttributeDef::read_only(0x000b, "maxNetworkBandwidth", ClusterFieldType::UInt32),
        CustomAttributeDef::read_only(0x000c, "currentFrameRate", ClusterFieldType::UInt16),
        CustomAttributeDef::read_write(0x000d, "hdrModeEnabled", ClusterFieldType::Bool),
        CustomAttributeDef::read_only(
            0x000e,
            "supportedStreamUsages",
            ClusterFieldType::array(ClusterFieldType::UInt8),
        ),
        CustomAttributeDef::read_only(
            0x000f,
            "allocatedVideoStreams",
            ClusterFieldType::array(video_stream_struct),
        ),
        CustomAttributeDef::read_only(
            0x0010,
            "allocatedAudioStreams",
            ClusterFieldType::array(audio_stream_struct),
        ),
        CustomAttributeDef::read_only(
            0x0011,
            "allocatedSnapshotStreams",
            ClusterFieldType::array(snapshot_stream_struct),
        ),
        CustomAttributeDef::read_only(
            0x0012,
            "streamUsagePriorities",
            ClusterFieldType::array(ClusterFieldType::UInt8),
        ),
        CustomAttributeDef::read_write(
            0x0013,
            "softRecordingPrivacyModeEnabled",
            ClusterFieldType::Bool,
        ),
        CustomAttributeDef::read_write(
            0x0014,
            "softLivestreamPrivacyModeEnabled",
            ClusterFieldType::Bool,
        ),
        CustomAttributeDef::read_only(0x0015, "hardPrivacyModeOn", ClusterFieldType::Bool),
    ])
    .with_commands(vec![
        CustomCommandDef::new(
            0x00,
            "audioStreamAllocate",
            vec![
                ClusterFieldSchema::new(0, "streamUsage", ClusterFieldType::UInt8),
                ClusterFieldSchema::new(1, "audioCodec", ClusterFieldType::UInt8),
                ClusterFieldSchema::new(2, "channelCount", ClusterFieldType::UInt8),
                ClusterFieldSchema::new(3, "sampleRate", ClusterFieldType::UInt32),
                ClusterFieldSchema::new(4, "bitRate", ClusterFieldType::UInt32),
                ClusterFieldSchema::new(5, "bitDepth", ClusterFieldType::UInt8),
            ],
        )
        .with_response(
            0x01,
            vec![ClusterFieldSchema::new(
                0,
                "audioStreamId",
                ClusterFieldType::UInt16,
            )],
        ),
        CustomCommandDef::new(
            0x02,
            "audioStreamDeallocate",
            vec![ClusterFieldSchema::new(
                0,
                "audioStreamId",
                ClusterFieldType::UInt16,
            )],
        ),
        CustomCommandDef::new(
            0x03,
            "videoStreamAllocate",
            vec![
                ClusterFieldSchema::new(0, "streamUsage", ClusterFieldType::UInt8),
                ClusterFieldSchema::new(1, "videoCodec", ClusterFieldType::UInt8),
                ClusterFieldSchema::new(2, "minFrameRate", ClusterFieldType::UInt16),
                ClusterFieldSchema::new(3, "maxFrameRate", ClusterFieldType::UInt16),
                ClusterFieldSchema::new(4, "minResolution", res_struct.clone()),
                ClusterFieldSchema::new(5, "maxResolution", res_struct.clone()),
                ClusterFieldSchema::new(6, "minBitRate", ClusterFieldType::UInt32),
                ClusterFieldSchema::new(7, "maxBitRate", ClusterFieldType::UInt32),
                ClusterFieldSchema::new(8, "keyFrameInterval", ClusterFieldType::UInt32),
                ClusterFieldSchema::optional(9, "watermarkEnabled", ClusterFieldType::Bool),
                ClusterFieldSchema::optional(10, "osdEnabled", ClusterFieldType::Bool),
            ],
        )
        .with_response(
            0x04,
            vec![ClusterFieldSchema::new(
                0,
                "videoStreamId",
                ClusterFieldType::UInt16,
            )],
        ),
        CustomCommandDef::new(
            0x05,
            "videoStreamModify",
            vec![
                ClusterFieldSchema::new(0, "videoStreamId", ClusterFieldType::UInt16),
                ClusterFieldSchema::optional(1, "watermarkEnabled", ClusterFieldType::Bool),
                ClusterFieldSchema::optional(2, "osdEnabled", ClusterFieldType::Bool),
            ],
        ),
        CustomCommandDef::new(
            0x06,
            "videoStreamDeallocate",
            vec![ClusterFieldSchema::new(
                0,
                "videoStreamId",
                ClusterFieldType::UInt16,
            )],
        ),
        CustomCommandDef::new(
            0x07,
            "snapshotStreamAllocate",
            vec![
                ClusterFieldSchema::new(0, "imageCodec", ClusterFieldType::UInt8),
                ClusterFieldSchema::new(1, "maxFrameRate", ClusterFieldType::UInt16),
                ClusterFieldSchema::new(2, "minResolution", res_struct.clone()),
                ClusterFieldSchema::new(3, "maxResolution", res_struct.clone()),
                ClusterFieldSchema::new(4, "quality", ClusterFieldType::UInt8),
                ClusterFieldSchema::optional(5, "watermarkEnabled", ClusterFieldType::Bool),
                ClusterFieldSchema::optional(6, "osdEnabled", ClusterFieldType::Bool),
            ],
        )
        .with_response(
            0x08,
            vec![ClusterFieldSchema::new(
                0,
                "snapshotStreamId",
                ClusterFieldType::UInt16,
            )],
        ),
        CustomCommandDef::new(
            0x09,
            "snapshotStreamModify",
            vec![
                ClusterFieldSchema::new(0, "snapshotStreamId", ClusterFieldType::UInt16),
                ClusterFieldSchema::optional(1, "watermarkEnabled", ClusterFieldType::Bool),
                ClusterFieldSchema::optional(2, "osdEnabled", ClusterFieldType::Bool),
            ],
        ),
        CustomCommandDef::new(
            0x0a,
            "snapshotStreamDeallocate",
            vec![ClusterFieldSchema::new(
                0,
                "snapshotStreamId",
                ClusterFieldType::UInt16,
            )],
        ),
        CustomCommandDef::new(
            0x0b,
            "captureSnapshot",
            vec![
                ClusterFieldSchema::new(
                    0,
                    "snapshotStreamId",
                    ClusterFieldType::nullable(ClusterFieldType::UInt16),
                ),
                ClusterFieldSchema::new(1, "requestedResolution", res_struct.clone()),
            ],
        )
        .with_response(
            0x0c,
            vec![
                ClusterFieldSchema::new(0, "data", ClusterFieldType::OctetString),
                ClusterFieldSchema::new(1, "imageCodec", ClusterFieldType::UInt8),
                ClusterFieldSchema::new(2, "resolution", res_struct),
            ],
        ),
    ])
}

/// Matter 1.6 `WebRTCTransportProvider` (`0x0553` / `1363`) cluster schema.
#[must_use]
pub fn webrtc_transport_provider_cluster() -> CustomClusterSchema {
    let ice_server_struct = ClusterFieldType::structure(vec![
        ClusterFieldSchema::new(
            0,
            "urls",
            ClusterFieldType::array(ClusterFieldType::Utf8String),
        ),
        ClusterFieldSchema::optional(1, "username", ClusterFieldType::Utf8String),
        ClusterFieldSchema::optional(2, "credential", ClusterFieldType::Utf8String),
        ClusterFieldSchema::optional(3, "caid", ClusterFieldType::UInt16),
    ]);
    let ice_candidate_struct = ClusterFieldType::structure(vec![
        ClusterFieldSchema::new(0, "candidate", ClusterFieldType::Utf8String),
        ClusterFieldSchema::optional(
            1,
            "sdpMid",
            ClusterFieldType::nullable(ClusterFieldType::Utf8String),
        ),
        ClusterFieldSchema::optional(
            2,
            "sdpMLineIndex",
            ClusterFieldType::nullable(ClusterFieldType::UInt16),
        ),
    ]);
    let session_struct = ClusterFieldType::structure(vec![
        ClusterFieldSchema::new(0, "id", ClusterFieldType::UInt16),
        ClusterFieldSchema::new(1, "peerNodeId", ClusterFieldType::UInt64),
        ClusterFieldSchema::new(2, "peerEndpointId", ClusterFieldType::UInt16),
        ClusterFieldSchema::new(3, "streamUsage", ClusterFieldType::UInt8),
        ClusterFieldSchema::optional(
            4,
            "videoStreamId",
            ClusterFieldType::nullable(ClusterFieldType::UInt16),
        ),
        ClusterFieldSchema::optional(
            5,
            "audioStreamId",
            ClusterFieldType::nullable(ClusterFieldType::UInt16),
        ),
        ClusterFieldSchema::optional(6, "metadataEnabled", ClusterFieldType::Bool),
        ClusterFieldSchema::optional(
            7,
            "videoStreams",
            ClusterFieldType::array(ClusterFieldType::UInt16),
        ),
        ClusterFieldSchema::optional(
            8,
            "audioStreams",
            ClusterFieldType::array(ClusterFieldType::UInt16),
        ),
        ClusterFieldSchema::optional(254, "fabricIndex", ClusterFieldType::UInt8),
    ]);

    CustomClusterSchema::new_standard(
        WEBRTC_TRANSPORT_PROVIDER_CLUSTER_ID,
        "WebRTCTransportProvider",
    )
    .with_aliases(["WebRtcTransportProvider", "WebRTCTransportProviderCluster"])
    .with_attributes(vec![CustomAttributeDef::read_only(
        0x0000,
        "currentSessions",
        ClusterFieldType::array(session_struct),
    )])
    .with_commands(vec![
        CustomCommandDef::new(
            0x01,
            "solicitOffer",
            vec![
                ClusterFieldSchema::new(0, "streamUsage", ClusterFieldType::UInt8),
                ClusterFieldSchema::new(1, "originatingEndpointId", ClusterFieldType::UInt16),
                ClusterFieldSchema::optional(
                    2,
                    "videoStreamId",
                    ClusterFieldType::nullable(ClusterFieldType::UInt16),
                ),
                ClusterFieldSchema::optional(
                    3,
                    "audioStreamId",
                    ClusterFieldType::nullable(ClusterFieldType::UInt16),
                ),
                ClusterFieldSchema::optional(
                    4,
                    "iceServers",
                    ClusterFieldType::array(ice_server_struct.clone()),
                ),
                ClusterFieldSchema::optional(5, "iceTransportPolicy", ClusterFieldType::Utf8String),
                ClusterFieldSchema::optional(6, "metadataEnabled", ClusterFieldType::Bool),
                ClusterFieldSchema::optional(
                    7,
                    "videoStreams",
                    ClusterFieldType::array(ClusterFieldType::UInt16),
                ),
                ClusterFieldSchema::optional(
                    8,
                    "audioStreams",
                    ClusterFieldType::array(ClusterFieldType::UInt16),
                ),
            ],
        )
        .with_response(
            0x02,
            vec![
                ClusterFieldSchema::new(0, "webRtcSessionId", ClusterFieldType::UInt16),
                ClusterFieldSchema::optional(1, "deferredOffer", ClusterFieldType::Bool),
                ClusterFieldSchema::optional(
                    2,
                    "videoStreamId",
                    ClusterFieldType::nullable(ClusterFieldType::UInt16),
                ),
                ClusterFieldSchema::optional(
                    3,
                    "audioStreamId",
                    ClusterFieldType::nullable(ClusterFieldType::UInt16),
                ),
            ],
        ),
        CustomCommandDef::new(
            0x03,
            "provideOffer",
            vec![
                ClusterFieldSchema::new(
                    0,
                    "webRtcSessionId",
                    ClusterFieldType::nullable(ClusterFieldType::UInt16),
                ),
                ClusterFieldSchema::new(1, "sdp", ClusterFieldType::Utf8String),
                ClusterFieldSchema::optional(2, "streamUsage", ClusterFieldType::UInt8),
                ClusterFieldSchema::optional(3, "originatingEndpointId", ClusterFieldType::UInt16),
                ClusterFieldSchema::optional(
                    4,
                    "videoStreamId",
                    ClusterFieldType::nullable(ClusterFieldType::UInt16),
                ),
                ClusterFieldSchema::optional(
                    5,
                    "audioStreamId",
                    ClusterFieldType::nullable(ClusterFieldType::UInt16),
                ),
                ClusterFieldSchema::optional(
                    6,
                    "iceServers",
                    ClusterFieldType::array(ice_server_struct),
                ),
                ClusterFieldSchema::optional(7, "iceTransportPolicy", ClusterFieldType::Utf8String),
                ClusterFieldSchema::optional(8, "metadataEnabled", ClusterFieldType::Bool),
                ClusterFieldSchema::optional(
                    9,
                    "videoStreams",
                    ClusterFieldType::array(ClusterFieldType::UInt16),
                ),
                ClusterFieldSchema::optional(
                    10,
                    "audioStreams",
                    ClusterFieldType::array(ClusterFieldType::UInt16),
                ),
            ],
        )
        .with_response(
            0x04,
            vec![
                ClusterFieldSchema::new(0, "webRtcSessionId", ClusterFieldType::UInt16),
                ClusterFieldSchema::optional(
                    1,
                    "videoStreamId",
                    ClusterFieldType::nullable(ClusterFieldType::UInt16),
                ),
                ClusterFieldSchema::optional(
                    2,
                    "audioStreamId",
                    ClusterFieldType::nullable(ClusterFieldType::UInt16),
                ),
            ],
        ),
        CustomCommandDef::new(
            0x05,
            "provideAnswer",
            vec![
                ClusterFieldSchema::new(0, "webRtcSessionId", ClusterFieldType::UInt16),
                ClusterFieldSchema::new(1, "sdp", ClusterFieldType::Utf8String),
            ],
        ),
        CustomCommandDef::new(
            0x06,
            "provideIceCandidates",
            vec![
                ClusterFieldSchema::new(0, "webRtcSessionId", ClusterFieldType::UInt16),
                ClusterFieldSchema::new(
                    1,
                    "iceCandidates",
                    ClusterFieldType::array(ice_candidate_struct),
                ),
            ],
        ),
        CustomCommandDef::new(
            0x07,
            "endSession",
            vec![
                ClusterFieldSchema::new(0, "webRtcSessionId", ClusterFieldType::UInt16),
                ClusterFieldSchema::optional(1, "reason", ClusterFieldType::UInt8),
            ],
        ),
    ])
}

/// Matter 1.6 `WebRTCTransportRequestor` (`0x0554` / `1364`) cluster schema.
#[must_use]
pub fn webrtc_transport_requestor_cluster() -> CustomClusterSchema {
    CustomClusterSchema::new_standard(
        WEBRTC_TRANSPORT_REQUESTOR_CLUSTER_ID,
        "WebRTCTransportRequestor",
    )
    .with_aliases(["WebRtcTransportRequestor"])
    .with_attributes(vec![CustomAttributeDef::read_only(
        0x0000,
        "currentSessions",
        ClusterFieldType::array(ClusterFieldType::UInt16),
    )])
}

/// Matter 1.6 `Chime` (`0x0556` / `1366`) cluster schema.
#[must_use]
pub fn chime_cluster() -> CustomClusterSchema {
    let chime_sound_struct = ClusterFieldType::structure(vec![
        ClusterFieldSchema::new(0, "chimeId", ClusterFieldType::UInt8),
        ClusterFieldSchema::new(1, "name", ClusterFieldType::Utf8String),
    ]);
    CustomClusterSchema::new_standard(CHIME_CLUSTER_ID, "Chime")
        .with_aliases(["ChimeCluster"])
        .with_attributes(vec![
            CustomAttributeDef::read_only(
                0x0000,
                "installedChimeSounds",
                ClusterFieldType::array(chime_sound_struct),
            ),
            CustomAttributeDef::read_write(0x0001, "selectedChime", ClusterFieldType::UInt8),
            CustomAttributeDef::read_write(0x0002, "enabled", ClusterFieldType::Bool),
        ])
        .with_commands(vec![CustomCommandDef::new(
            0x00,
            "playChimeSound",
            Vec::new(),
        )])
}

/// Return the 18 canonical `@matter-server/custom-clusters` custom vendor/draft cluster schemas.
#[must_use]
pub fn custom_cluster_schemas() -> Vec<CustomClusterSchema> {
    vec![
        aqara_ambient_sensing_configuration_cluster(),
        aqara_radar_sensing_union_cluster(),
        aqara_occupant_location_cluster(),
        aqara_led_strip_cluster(),
        draft_electrical_measurement_cluster(),
        eve_cluster(),
        heiman_cluster(),
        ikea_valve_calibration_cluster(),
        inovelli_cluster(),
        neo_cluster(),
        tcl_dehumidifier_cluster(),
        third_reality_metering_cluster(),
        unit_testing_cluster(),
        wago_cluster(),
        yeelight_basic_cluster(),
        yeelight_basic_config_cluster(),
        yeelight_cube_control_cluster(),
        yeelight_enhanced_color_effect_config_v2_cluster(),
    ]
}

/// Return all custom vendor/draft cluster schemas (including `YeelightOverTheAirCluster`,
/// CHIP `SampleMeiCluster` / `FaultInjectionCluster`, Eve Weather, ThirdReality Radar,
/// and alternative vendor cluster IDs).
#[must_use]
pub fn all_custom_cluster_schemas() -> Vec<CustomClusterSchema> {
    let mut list = custom_cluster_schemas();
    list.extend([
        yeelight_over_the_air_cluster(),
        aqara_custom_cluster(),
        eve_weather_cluster(),
        ikea_custom_cluster(),
        inovelli_alt_cluster(),
        neo_alt_cluster(),
        tcl_alt_cluster(),
        third_reality_alt_cluster(),
        third_reality_radar_cluster(),
        wago_alt_cluster(),
        sample_mei_cluster(),
        fault_injection_cluster(),
    ]);
    list
}

/// Return all standard cluster vendor extensions (WAGO `WindowCovering` `0x0102` and Aqara `DoorLock` `0x0101`).
#[must_use]
pub fn custom_cluster_extensions() -> Vec<CustomClusterSchema> {
    vec![
        wago_window_covering_extension(),
        aqara_door_lock_extension(),
    ]
}
