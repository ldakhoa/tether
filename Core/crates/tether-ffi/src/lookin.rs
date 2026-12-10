//! View inspection through LookinServer: the foreign trait Swift's `TetherLookin` adapter
//! implements, its records, and the adapter that makes it a `tether-core` `LookinHost`.
//!
//! The protocol (framing, keyed archives, discovery) lives in Swift, where the 3D inspector
//! uses the same client; Rust gets plain records and decides what the tools do with them.

use std::sync::Arc;

use async_trait::async_trait;
use tether_core::lookin::*;
use tether_core::model::Rect;

use crate::types::FfiRect;

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct FfiLookinApp {
    pub device_id: String,
    pub physical: bool,
    pub port: u16,
    pub process_id: Option<i32>,
    pub bundle_id: Option<String>,
    pub name: Option<String>,
    pub server_version: Option<String>,
    pub protocol_version: i64,
    pub supported: bool,
    pub in_background: bool,
    pub screen_width: Option<f64>,
    pub screen_height: Option<f64>,
}

/// One node of the hierarchy, flattened depth-first with parents first.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct FfiLookinNode {
    pub parent: Option<u32>,
    pub view_oid: Option<u64>,
    pub layer_oid: u64,
    pub class_name: String,
    pub class_chain: Vec<String>,
    pub frame: FfiRect,
    pub bounds: FfiRect,
    pub hidden: bool,
    pub alpha: f64,
    pub is_key_window: bool,
    pub view_controller: Option<String>,
    pub ivar_names: Vec<String>,
    pub special_trace: Option<String>,
    pub custom_title: Option<String>,
    /// The alpha of its background colour; `None` when it has none.
    pub background_alpha: Option<f64>,
    pub can_capture_image: bool,
}

#[derive(Debug, Clone, PartialEq, uniffi::Enum)]
pub enum FfiLookinValue {
    None,
    Bool {
        value: bool,
    },
    Integer {
        value: i64,
    },
    Number {
        value: f64,
    },
    Text {
        value: String,
    },
    Color {
        red: f64,
        green: f64,
        blue: f64,
        alpha: f64,
    },
    Rect {
        value: FfiRect,
    },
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
    Description {
        value: String,
    },
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct FfiLookinAttribute {
    pub group: String,
    pub section: String,
    pub identifier: String,
    pub title: Option<String>,
    pub attr_type: i64,
    pub value: FfiLookinValue,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiLookinProperty {
    Text,
    CurrentTitle,
    Placeholder,
    AccessibilityIdentifier,
    AccessibilityLabel,
    IsSecureTextEntry,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiLookinPropertyRequest {
    pub oid: u64,
    pub property: FfiLookinProperty,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct FfiLookinChange {
    pub target_oid: u64,
    pub setter: String,
    pub attr_type: i64,
    pub value: FfiLookinValue,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiLookinImage {
    pub png: Vec<u8>,
    pub pixel_width: u32,
    pub pixel_height: u32,
}

/// Mirrors `TetherLookin.LookinError`; each message is written for the agent.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum FfiLookinError {
    #[error("{message}")]
    NoServer { message: String },
    #[error("{message}")]
    AppNotFound { message: String },
    #[error("{message}")]
    Background { message: String },
    #[error("{message}")]
    VersionMismatch { message: String },
    #[error("{message}")]
    Timeout { message: String },
    #[error("{message}")]
    ObjectNotFound { message: String },
    #[error("{message}")]
    Disconnected { message: String },
    #[error("{message}")]
    Unsupported { message: String },
    #[error("{message}")]
    Failed { message: String },
    #[error("Cancelled.")]
    Cancelled,
}

impl From<uniffi::UnexpectedUniFFICallbackError> for FfiLookinError {
    fn from(error: uniffi::UnexpectedUniFFICallbackError) -> Self {
        Self::Failed {
            message: format!("The Lookin host failed unexpectedly: {}", error.reason),
        }
    }
}

/// LookinServer access, implemented in Swift over `TetherLookin.LookinService`.
#[uniffi::export(with_foreign)]
#[async_trait]
pub trait FfiLookinHost: Send + Sync {
    async fn apps(
        &self,
        device_id: String,
        physical: bool,
    ) -> Result<Vec<FfiLookinApp>, FfiLookinError>;
    async fn hierarchy(&self, app: FfiLookinApp) -> Result<Vec<FfiLookinNode>, FfiLookinError>;
    async fn attributes(
        &self,
        app: FfiLookinApp,
        layer_oid: u64,
    ) -> Result<Vec<FfiLookinAttribute>, FfiLookinError>;
    /// `layer_oid` `None`: the whole screen.
    async fn image(
        &self,
        app: FfiLookinApp,
        layer_oid: Option<u64>,
        with_sublayers: bool,
    ) -> Result<FfiLookinImage, FfiLookinError>;
    async fn read(
        &self,
        app: FfiLookinApp,
        requests: Vec<FfiLookinPropertyRequest>,
    ) -> Result<Vec<Option<String>>, FfiLookinError>;
    async fn modify(
        &self,
        app: FfiLookinApp,
        change: FfiLookinChange,
    ) -> Result<Vec<FfiLookinAttribute>, FfiLookinError>;
}

// MARK: Conversions

fn rect(r: FfiRect) -> Rect {
    Rect::new(r.x, r.y, r.width, r.height)
}

fn ffi_rect(r: Rect) -> FfiRect {
    FfiRect {
        x: r.x,
        y: r.y,
        width: r.width,
        height: r.height,
    }
}

impl From<FfiLookinApp> for LookinApp {
    fn from(a: FfiLookinApp) -> Self {
        Self {
            device_id: a.device_id,
            physical: a.physical,
            port: a.port,
            process_id: a.process_id,
            bundle_id: a.bundle_id,
            name: a.name,
            server_version: a.server_version,
            protocol_version: a.protocol_version,
            supported: a.supported,
            in_background: a.in_background,
            screen_width: a.screen_width,
            screen_height: a.screen_height,
        }
    }
}

impl From<&LookinApp> for FfiLookinApp {
    fn from(a: &LookinApp) -> Self {
        Self {
            device_id: a.device_id.clone(),
            physical: a.physical,
            port: a.port,
            process_id: a.process_id,
            bundle_id: a.bundle_id.clone(),
            name: a.name.clone(),
            server_version: a.server_version.clone(),
            protocol_version: a.protocol_version,
            supported: a.supported,
            in_background: a.in_background,
            screen_width: a.screen_width,
            screen_height: a.screen_height,
        }
    }
}

impl From<FfiLookinNode> for LookinNode {
    fn from(n: FfiLookinNode) -> Self {
        Self {
            parent: n.parent,
            view_oid: n.view_oid,
            layer_oid: n.layer_oid,
            class_name: n.class_name,
            class_chain: n.class_chain,
            frame: rect(n.frame),
            bounds: rect(n.bounds),
            hidden: n.hidden,
            alpha: n.alpha,
            is_key_window: n.is_key_window,
            view_controller: n.view_controller,
            ivar_names: n.ivar_names,
            special_trace: n.special_trace,
            custom_title: n.custom_title,
            background_alpha: n.background_alpha,
            can_capture_image: n.can_capture_image,
        }
    }
}

impl From<FfiLookinValue> for LookinValue {
    fn from(v: FfiLookinValue) -> Self {
        match v {
            FfiLookinValue::None => Self::None,
            FfiLookinValue::Bool { value } => Self::Bool(value),
            FfiLookinValue::Integer { value } => Self::Integer(value),
            FfiLookinValue::Number { value } => Self::Number(value),
            FfiLookinValue::Text { value } => Self::Text(value),
            FfiLookinValue::Color {
                red,
                green,
                blue,
                alpha,
            } => Self::Color {
                red,
                green,
                blue,
                alpha,
            },
            FfiLookinValue::Rect { value } => Self::Rect(rect(value)),
            FfiLookinValue::Point { x, y } => Self::Point { x, y },
            FfiLookinValue::Size { width, height } => Self::Size { width, height },
            FfiLookinValue::Insets {
                top,
                left,
                bottom,
                right,
            } => Self::Insets {
                top,
                left,
                bottom,
                right,
            },
            FfiLookinValue::Description { value } => Self::Description(value),
        }
    }
}

impl From<LookinValue> for FfiLookinValue {
    fn from(v: LookinValue) -> Self {
        match v {
            LookinValue::None => Self::None,
            LookinValue::Bool(value) => Self::Bool { value },
            LookinValue::Integer(value) => Self::Integer { value },
            LookinValue::Number(value) => Self::Number { value },
            LookinValue::Text(value) => Self::Text { value },
            LookinValue::Color {
                red,
                green,
                blue,
                alpha,
            } => Self::Color {
                red,
                green,
                blue,
                alpha,
            },
            LookinValue::Rect(value) => Self::Rect {
                value: ffi_rect(value),
            },
            LookinValue::Point { x, y } => Self::Point { x, y },
            LookinValue::Size { width, height } => Self::Size { width, height },
            LookinValue::Insets {
                top,
                left,
                bottom,
                right,
            } => Self::Insets {
                top,
                left,
                bottom,
                right,
            },
            LookinValue::Description(value) => Self::Description { value },
        }
    }
}

impl From<FfiLookinAttribute> for LookinAttribute {
    fn from(a: FfiLookinAttribute) -> Self {
        Self {
            group: a.group,
            section: a.section,
            identifier: a.identifier,
            title: a.title,
            attr_type: a.attr_type,
            value: a.value.into(),
        }
    }
}

impl From<LookinProperty> for FfiLookinProperty {
    fn from(p: LookinProperty) -> Self {
        match p {
            LookinProperty::Text => Self::Text,
            LookinProperty::CurrentTitle => Self::CurrentTitle,
            LookinProperty::Placeholder => Self::Placeholder,
            LookinProperty::AccessibilityIdentifier => Self::AccessibilityIdentifier,
            LookinProperty::AccessibilityLabel => Self::AccessibilityLabel,
            LookinProperty::IsSecureTextEntry => Self::IsSecureTextEntry,
        }
    }
}

impl From<FfiLookinError> for LookinError {
    fn from(e: FfiLookinError) -> Self {
        match e {
            FfiLookinError::NoServer { message } => Self::NoServer(message),
            FfiLookinError::AppNotFound { message } => Self::AppNotFound(message),
            FfiLookinError::Background { message } => Self::Background(message),
            FfiLookinError::VersionMismatch { message } => Self::VersionMismatch(message),
            FfiLookinError::Timeout { message } => Self::Timeout(message),
            FfiLookinError::ObjectNotFound { message } => Self::ObjectNotFound(message),
            FfiLookinError::Disconnected { message } => Self::Disconnected(message),
            FfiLookinError::Unsupported { message } => Self::Unsupported(message),
            FfiLookinError::Failed { message } => Self::Failed(message),
            FfiLookinError::Cancelled => Self::Cancelled,
        }
    }
}

fn attributes(list: Vec<FfiLookinAttribute>) -> Vec<LookinAttribute> {
    list.into_iter().map(Into::into).collect()
}

/// The Swift host as a `tether-core` `LookinHost`.
pub struct LookinHostAdapter(pub Arc<dyn FfiLookinHost>);

#[async_trait]
impl LookinHost for LookinHostAdapter {
    async fn apps(&self, device_id: &str, physical: bool) -> LookinResult<Vec<LookinApp>> {
        let apps = self.0.apps(device_id.into(), physical).await?;
        Ok(apps.into_iter().map(Into::into).collect())
    }

    async fn hierarchy(&self, app: &LookinApp) -> LookinResult<Vec<LookinNode>> {
        let nodes = self.0.hierarchy(app.into()).await?;
        Ok(nodes.into_iter().map(Into::into).collect())
    }

    async fn attributes(
        &self,
        app: &LookinApp,
        layer_oid: u64,
    ) -> LookinResult<Vec<LookinAttribute>> {
        Ok(attributes(self.0.attributes(app.into(), layer_oid).await?))
    }

    async fn image(
        &self,
        app: &LookinApp,
        layer_oid: Option<u64>,
        with_sublayers: bool,
    ) -> LookinResult<LookinImage> {
        let image = self.0.image(app.into(), layer_oid, with_sublayers).await?;
        Ok(LookinImage {
            png: image.png,
            pixel_width: image.pixel_width,
            pixel_height: image.pixel_height,
        })
    }

    async fn read(
        &self,
        app: &LookinApp,
        requests: Vec<LookinPropertyRequest>,
    ) -> LookinResult<Vec<Option<String>>> {
        let requests = requests
            .into_iter()
            .map(|r| FfiLookinPropertyRequest {
                oid: r.oid,
                property: r.property.into(),
            })
            .collect();
        Ok(self.0.read(app.into(), requests).await?)
    }

    async fn modify(
        &self,
        app: &LookinApp,
        change: LookinChange,
    ) -> LookinResult<Vec<LookinAttribute>> {
        let change = FfiLookinChange {
            target_oid: change.target_oid,
            setter: change.setter,
            attr_type: change.attr_type,
            value: change.value.into(),
        };
        Ok(attributes(self.0.modify(app.into(), change).await?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_round_trip() {
        let values = [
            LookinValue::None,
            LookinValue::Bool(true),
            LookinValue::Integer(-3),
            LookinValue::Number(0.5),
            LookinValue::Text("Hi".into()),
            LookinValue::Color {
                red: 1.0,
                green: 0.5,
                blue: 0.0,
                alpha: 1.0,
            },
            LookinValue::Rect(Rect::new(1.0, 2.0, 3.0, 4.0)),
            LookinValue::Point { x: 1.0, y: 2.0 },
            LookinValue::Size {
                width: 1.0,
                height: 2.0,
            },
            LookinValue::Insets {
                top: 1.0,
                left: 2.0,
                bottom: 3.0,
                right: 4.0,
            },
            LookinValue::Description("x".into()),
        ];
        for value in values {
            let ffi: FfiLookinValue = value.clone().into();
            assert_eq!(LookinValue::from(ffi), value);
        }
    }

    #[test]
    fn errors_keep_their_message() {
        let error: LookinError = FfiLookinError::Background {
            message: "Fixture is in the background.".into(),
        }
        .into();
        assert_eq!(error.to_string(), "Fixture is in the background.");
    }
}
