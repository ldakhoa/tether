//! The protocol's words for what `tether-core` calls something else.
use tether_core::model as core;
use tether_core::orientation::DeviceOrientation;
use tether_remote::messages as wire;

pub fn device(device: &core::DeviceDescriptor) -> wire::RemoteDevice {
    use core::{DeviceKind as K, DevicePlatform as P, DeviceState as S};
    wire::RemoteDevice {
        id: device.id.clone(),
        name: device.name.clone(),
        kind: match device.kind {
            K::Simulator => wire::DeviceKind::Simulator,
            K::Emulator => wire::DeviceKind::Emulator,
            K::Physical => wire::DeviceKind::Physical,
        },
        platform: match device.platform {
            P::Ios => wire::DevicePlatform::Ios,
            P::IpadOs => wire::DevicePlatform::IpadOs,
            P::WatchOs => wire::DevicePlatform::WatchOs,
            P::TvOs => wire::DevicePlatform::TvOs,
            P::VisionOs => wire::DevicePlatform::VisionOs,
            P::Android => wire::DevicePlatform::Android,
        },
        os_version: device.os_version.clone(),
        model_name: device.model_name.clone(),
        state: match device.state {
            S::Shutdown => wire::DeviceState::Shutdown,
            S::Booting => wire::DeviceState::Booting,
            S::Booted => wire::DeviceState::Booted,
            S::ShuttingDown => wire::DeviceState::ShuttingDown,
            S::Unavailable => wire::DeviceState::Unavailable,
        },
        unavailability_reason: device.unavailability_reason.clone(),
        can_boot: device.kind != K::Physical,
    }
}

pub fn orientation(orientation: DeviceOrientation) -> wire::Orientation {
    match orientation {
        DeviceOrientation::Portrait => wire::Orientation::Portrait,
        DeviceOrientation::LandscapeLeft => wire::Orientation::LandscapeLeft,
        DeviceOrientation::PortraitUpsideDown => wire::Orientation::PortraitUpsideDown,
        DeviceOrientation::LandscapeRight => wire::Orientation::LandscapeRight,
    }
}

pub fn held(orientation: wire::Orientation) -> DeviceOrientation {
    match orientation {
        wire::Orientation::Portrait => DeviceOrientation::Portrait,
        wire::Orientation::LandscapeLeft => DeviceOrientation::LandscapeLeft,
        wire::Orientation::PortraitUpsideDown => DeviceOrientation::PortraitUpsideDown,
        wire::Orientation::LandscapeRight => DeviceOrientation::LandscapeRight,
    }
}

pub fn capabilities(has: core::Capabilities) -> wire::DeviceCapabilities {
    wire::DeviceCapabilities {
        touch: has.contains(core::Capabilities::TOUCH),
        multi_touch: has.contains(core::Capabilities::MULTI_TOUCH),
        keyboard: has.contains(core::Capabilities::KEYBOARD),
        buttons: has.contains(core::Capabilities::HARDWARE_BUTTONS),
        rotation: has.contains(core::Capabilities::ROTATION),
    }
}

pub fn button(button: wire::HardwareButton) -> core::HardwareButton {
    match button {
        wire::HardwareButton::Home => core::HardwareButton::Home,
        wire::HardwareButton::Lock => core::HardwareButton::Lock,
        wire::HardwareButton::VolumeUp => core::HardwareButton::VolumeUp,
        wire::HardwareButton::VolumeDown => core::HardwareButton::VolumeDown,
        wire::HardwareButton::Siri => core::HardwareButton::Siri,
        wire::HardwareButton::AppSwitcher => core::HardwareButton::AppSwitcher,
    }
}

/// The fingers on a display of `size` points. Without multi-touch only the first one counts.
pub fn touches(
    touches: &[wire::TouchPoint],
    size: core::Size,
    multi_touch: bool,
) -> Vec<core::TouchPoint> {
    touches
        .iter()
        .filter(|touch| {
            (multi_touch || touch.finger == 0) && touch.x.is_finite() && touch.y.is_finite()
        })
        .map(|touch| {
            let phase = match touch.phase {
                wire::TouchPhase::Began => core::TouchPhase::Began,
                wire::TouchPhase::Moved => core::TouchPhase::Moved,
                wire::TouchPhase::Ended => core::TouchPhase::Ended,
                wire::TouchPhase::Cancelled => core::TouchPhase::Cancelled,
            };
            let at = core::Point::new(
                f64::from(touch.x.clamp(0.0, 1.0)) * size.width,
                f64::from(touch.y.clamp(0.0, 1.0)) * size.height,
            );
            core::TouchPoint::new(touch.finger, phase, at)
        })
        .collect()
}

pub fn error(error: &core::DeviceError) -> wire::RemoteError {
    use core::DeviceError as E;
    let code = match error {
        E::DeviceNotFound(_) | E::AmbiguousDevice { .. } | E::NoDeviceSelected { .. } => {
            wire::ErrorCode::DeviceNotFound
        }
        E::NotBooted(_) => wire::ErrorCode::NotBooted,
        E::Unsupported(_) => wire::ErrorCode::Unsupported,
        _ => wire::ErrorCode::Failed,
    };
    wire::RemoteError {
        code,
        message: error.to_string(),
    }
}

pub fn failed(code: wire::ErrorCode, message: impl Into<String>) -> wire::ReplyResult {
    wire::ReplyResult::Failed(wire::RemoteError {
        code,
        message: message.into(),
    })
}

/// `Done`, or why not.
pub fn done(result: core::DeviceResult<()>) -> wire::ReplyResult {
    match result {
        Ok(()) => wire::ReplyResult::Done,
        Err(problem) => wire::ReplyResult::Failed(error(&problem)),
    }
}
