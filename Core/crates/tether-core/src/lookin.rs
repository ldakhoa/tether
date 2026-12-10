//! View inspection through LookinServer, the framework apps embed in Debug builds so the
//! Lookin app can read their view hierarchy.
//!
//! The host (Swift's `TetherLookin`) speaks LookinServer's protocol; this module holds what the
//! tools need from it, in plain data. The tools in `tools::lookin` decide which app to talk to,
//! place views on screen, filter and format them, and turn attribute names into setters.

use std::fmt;

use async_trait::async_trait;

use crate::model::Rect;

/// An app on a device that exposes LookinServer and answered.
#[derive(Debug, Clone, PartialEq)]
pub struct LookinApp {
    pub device_id: String,
    pub physical: bool,
    /// The local port the host reaches the server on. Identifies the app to the host.
    pub port: u16,
    pub process_id: Option<i32>,
    pub bundle_id: Option<String>,
    pub name: Option<String>,
    /// LookinServer's release, e.g. "1.2.8".
    pub server_version: Option<String>,
    /// The protocol version the server speaks.
    pub protocol_version: i64,
    /// Whether the host can talk to this version.
    pub supported: bool,
    pub in_background: bool,
    /// Screen size in points.
    pub screen_width: Option<f64>,
    pub screen_height: Option<f64>,
}

impl LookinApp {
    /// "Fixture (dev.tether.fixture)", or whichever of the two is known.
    pub fn display_name(&self) -> String {
        match (&self.name, &self.bundle_id) {
            (Some(name), Some(id)) if name != id => format!("{name} ({id})"),
            (_, Some(id)) => id.clone(),
            (Some(name), None) => name.clone(),
            (None, None) => format!("the app on port {}", self.port),
        }
    }
}

/// One view or layer, in a tree flattened depth-first (parents before children).
#[derive(Debug, Clone, PartialEq)]
pub struct LookinNode {
    /// Index of the parent in the same list; `None` for windows.
    pub parent: Option<u32>,
    pub view_oid: Option<u64>,
    pub layer_oid: u64,
    /// The view's class, or the layer's for a layer without a view.
    pub class_name: String,
    /// `class_name` and its superclasses, nearest first.
    pub class_chain: Vec<String>,
    /// In the parent's coordinate space, in points.
    pub frame: Rect,
    pub bounds: Rect,
    pub hidden: bool,
    pub alpha: f64,
    pub is_key_window: bool,
    /// The class of the view controller whose `view` this is.
    pub view_controller: Option<String>,
    /// How other objects hold it, e.g. `ProfileViewController._avatarView`.
    pub ivar_names: Vec<String>,
    /// LookinServer's note on its role, e.g. `cell.backgroundView`.
    pub special_trace: Option<String>,
    pub custom_title: Option<String>,
    /// The alpha of the view's or layer's background colour, `None` when it has none: a view
    /// with a visible background draws something itself.
    pub background_alpha: Option<f64>,
    /// Whether LookinServer will render an image of it.
    pub can_capture_image: bool,
}

impl LookinNode {
    /// The id the tools show: the view's oid, or the layer's.
    pub fn id(&self) -> u64 {
        self.view_oid.unwrap_or(self.layer_oid)
    }

    pub fn is_kind_of(&self, class: &str) -> bool {
        self.class_name == class || self.class_chain.iter().any(|c| c == class)
    }
}

/// An attribute value. Flat, so it crosses the FFI as a plain enum.
#[derive(Debug, Clone, PartialEq)]
pub enum LookinValue {
    None,
    Bool(bool),
    Integer(i64),
    Number(f64),
    Text(String),
    /// sRGB components from 0 to 1.
    Color {
        red: f64,
        green: f64,
        blue: f64,
        alpha: f64,
    },
    Rect(Rect),
    Point {
        x: f64,
        y: f64,
    },
    Size {
        width: f64,
        height: f64,
    },
    Insets {
        top: f64,
        left: f64,
        bottom: f64,
        right: f64,
    },
    /// Anything else, as the host describes it.
    Description(String),
}

/// One attribute of a layer or view, with the group and section LookinServer files it under.
#[derive(Debug, Clone, PartialEq)]
pub struct LookinAttribute {
    pub group: String,
    pub section: String,
    /// LookinServer's identifier, e.g. `vl_v_h` for hidden.
    pub identifier: String,
    /// Set for attributes the app defined.
    pub title: Option<String>,
    /// LookinServer's `LookinAttrType`.
    pub attr_type: i64,
    pub value: LookinValue,
}

/// A getter LookinServer may call on a view. The tools only ever ask for these.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LookinProperty {
    Text,
    CurrentTitle,
    Placeholder,
    AccessibilityIdentifier,
    AccessibilityLabel,
    IsSecureTextEntry,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct LookinPropertyRequest {
    pub oid: u64,
    pub property: LookinProperty,
}

/// Calls `setter` with `value` on `target_oid`.
#[derive(Debug, Clone, PartialEq)]
pub struct LookinChange {
    pub target_oid: u64,
    pub setter: String,
    pub attr_type: i64,
    pub value: LookinValue,
}

/// A PNG image.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LookinImage {
    pub png: Vec<u8>,
    pub pixel_width: u32,
    pub pixel_height: u32,
}

/// Why a LookinServer call failed. The message is written for the agent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LookinError {
    /// Nothing answered: no app with LookinServer is running in the foreground.
    NoServer(String),
    AppNotFound(String),
    /// LookinServer answers only while the app is active.
    Background(String),
    VersionMismatch(String),
    Timeout(String),
    /// The id is gone; the hierarchy changed.
    ObjectNotFound(String),
    Disconnected(String),
    /// Physical devices and value types the host cannot handle yet.
    Unsupported(String),
    Failed(String),
    Cancelled,
}

impl fmt::Display for LookinError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoServer(message)
            | Self::AppNotFound(message)
            | Self::Background(message)
            | Self::VersionMismatch(message)
            | Self::Timeout(message)
            | Self::ObjectNotFound(message)
            | Self::Disconnected(message)
            | Self::Unsupported(message)
            | Self::Failed(message) => f.write_str(message),
            Self::Cancelled => f.write_str("Cancelled."),
        }
    }
}

impl std::error::Error for LookinError {}

pub type LookinResult<T> = Result<T, LookinError>;

/// Talks to LookinServer in apps on a device.
#[async_trait]
pub trait LookinHost: Send + Sync {
    /// Apps on the device that expose LookinServer, including background ones and ones whose
    /// protocol version is unsupported (marked so).
    async fn apps(&self, device_id: &str, physical: bool) -> LookinResult<Vec<LookinApp>>;
    async fn hierarchy(&self, app: &LookinApp) -> LookinResult<Vec<LookinNode>>;
    /// The attributes of a layer (pass the layer's oid).
    async fn attributes(
        &self,
        app: &LookinApp,
        layer_oid: u64,
    ) -> LookinResult<Vec<LookinAttribute>>;
    /// One layer's image, with or without its sublayers, or the whole screen when `layer_oid` is
    /// `None`.
    async fn image(
        &self,
        app: &LookinApp,
        layer_oid: Option<u64>,
        with_sublayers: bool,
    ) -> LookinResult<LookinImage>;
    /// Calls each getter; `None` where the object does not respond or returned nil.
    async fn read(
        &self,
        app: &LookinApp,
        requests: Vec<LookinPropertyRequest>,
    ) -> LookinResult<Vec<Option<String>>>;
    /// Changes an attribute and returns the target's attributes afterwards.
    async fn modify(
        &self,
        app: &LookinApp,
        change: LookinChange,
    ) -> LookinResult<Vec<LookinAttribute>>;
}

#[cfg(any(test, feature = "testing"))]
pub mod fake {
    //! A scripted [`LookinHost`].

    use std::collections::HashMap;
    use std::sync::Mutex;

    use super::*;

    #[derive(Default)]
    struct State {
        apps: HashMap<String, Vec<LookinApp>>,
        nodes: HashMap<u16, Vec<LookinNode>>,
        attributes: HashMap<u64, Vec<LookinAttribute>>,
        properties: HashMap<LookinPropertyRequest, String>,
        failure: Option<LookinError>,
        changes: Vec<LookinChange>,
        reads: Vec<LookinPropertyRequest>,
        images: Vec<(Option<u64>, bool)>,
        image_size: Option<usize>,
    }

    const SETTERS: [(&str, &str); 5] = [
        ("vl_v_h", "setHidden:"),
        ("vl_v_o", "setOpacity:"),
        ("lb_t_t", "setText:"),
        ("vl_b_b", "setLks_backgroundColor:"),
        ("l_f_f", "setFrame:"),
    ];

    #[derive(Default)]
    pub struct FakeLookinHost {
        state: Mutex<State>,
    }

    impl FakeLookinHost {
        fn state(&self) -> std::sync::MutexGuard<'_, State> {
            self.state.lock().unwrap_or_else(|p| p.into_inner())
        }

        pub fn add_app(&self, app: LookinApp, nodes: Vec<LookinNode>) {
            let mut state = self.state();
            state.nodes.insert(app.port, nodes);
            state
                .apps
                .entry(app.device_id.clone())
                .or_default()
                .push(app);
        }

        pub fn set_attributes(&self, layer_oid: u64, attributes: Vec<LookinAttribute>) {
            self.state().attributes.insert(layer_oid, attributes);
        }

        pub fn set_property(&self, oid: u64, property: LookinProperty, value: &str) {
            self.state()
                .properties
                .insert(LookinPropertyRequest { oid, property }, value.into());
        }

        /// Makes each image this many bytes long (padded after the PNG header), to fill a
        /// reply's budget.
        pub fn set_image_size(&self, bytes: usize) {
            self.state().image_size = Some(bytes);
        }

        /// Every call fails with `error` until cleared with `None`.
        pub fn fail(&self, error: Option<LookinError>) {
            self.state().failure = error;
        }

        pub fn changes(&self) -> Vec<LookinChange> {
            self.state().changes.clone()
        }

        pub fn reads(&self) -> Vec<LookinPropertyRequest> {
            self.state().reads.clone()
        }

        /// The images asked for: layer oid (`None` for the screen) and whether with sublayers.
        pub fn images(&self) -> Vec<(Option<u64>, bool)> {
            self.state().images.clone()
        }

        fn check(&self) -> LookinResult<()> {
            match self.state().failure.clone() {
                Some(error) => Err(error),
                None => Ok(()),
            }
        }

        /// A 1×1 PNG.
        pub const PNG: &'static [u8] = &[
            0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 13, 0x49, 0x48, 0x44, 0x52, 0,
            0, 0, 1, 0, 0, 0, 1, 8, 6, 0, 0, 0,
        ];
    }

    #[async_trait]
    impl LookinHost for FakeLookinHost {
        async fn apps(&self, device_id: &str, physical: bool) -> LookinResult<Vec<LookinApp>> {
            self.check()?;
            if physical {
                return Err(LookinError::Unsupported(
                    "Physical devices are not supported yet.".into(),
                ));
            }
            Ok(self
                .state()
                .apps
                .get(device_id)
                .cloned()
                .unwrap_or_default())
        }

        async fn hierarchy(&self, app: &LookinApp) -> LookinResult<Vec<LookinNode>> {
            self.check()?;
            Ok(self
                .state()
                .nodes
                .get(&app.port)
                .cloned()
                .unwrap_or_default())
        }

        async fn attributes(
            &self,
            _app: &LookinApp,
            layer_oid: u64,
        ) -> LookinResult<Vec<LookinAttribute>> {
            self.check()?;
            self.state()
                .attributes
                .get(&layer_oid)
                .cloned()
                .ok_or_else(|| LookinError::ObjectNotFound(format!("No layer {layer_oid}.")))
        }

        async fn image(
            &self,
            _app: &LookinApp,
            layer_oid: Option<u64>,
            with_sublayers: bool,
        ) -> LookinResult<LookinImage> {
            self.check()?;
            let mut state = self.state();
            state.images.push((layer_oid, with_sublayers));
            let mut png = Self::PNG.to_vec();
            if let Some(size) = state.image_size {
                png.resize(size.max(png.len()), 0);
            }
            Ok(LookinImage {
                png,
                pixel_width: 1,
                pixel_height: 1,
            })
        }

        async fn read(
            &self,
            _app: &LookinApp,
            requests: Vec<LookinPropertyRequest>,
        ) -> LookinResult<Vec<Option<String>>> {
            self.check()?;
            let mut state = self.state();
            state.reads.extend(requests.iter().copied());
            Ok(requests
                .iter()
                .map(|r| state.properties.get(r).cloned())
                .collect())
        }

        async fn modify(
            &self,
            _app: &LookinApp,
            change: LookinChange,
        ) -> LookinResult<Vec<LookinAttribute>> {
            self.check()?;
            let mut state = self.state();
            state.changes.push(change.clone());
            // Applied to the target's stored attributes set by a setter the fake knows.
            let attributes = state.attributes.entry(change.target_oid).or_default();
            for attribute in attributes.iter_mut() {
                let setter = SETTERS
                    .iter()
                    .find(|(id, _)| *id == attribute.identifier)
                    .map(|(_, s)| *s);
                if setter == Some(change.setter.as_str()) {
                    attribute.value = change.value.clone();
                }
            }
            Ok(attributes.clone())
        }
    }
}
