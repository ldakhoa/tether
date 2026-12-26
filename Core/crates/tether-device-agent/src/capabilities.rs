//! What a device can do, in the words a hub filters by.

use tether_core::model::Capabilities;
use tether_hub_link::device_filter::DeviceCapabilities;

/// The hub's words for `supported`. They do not depend on the order of the bits, and a bit this
/// table does not name is never reported.
pub fn device_capabilities(supported: Capabilities) -> DeviceCapabilities {
    use Capabilities as C;
    [
        (C::DISPLAY, "display"),
        (C::TOUCH, "touch"),
        (C::KEYBOARD, "keyboard"),
        (C::HARDWARE_BUTTONS, "hardware_buttons"),
        (C::UI_TREE, "ui_tree"),
        (C::APPS, "apps"),
        (C::OPEN_URL, "open_url"),
        (C::MULTI_TOUCH, "multi_touch"),
        (C::SYSTEM_ACTIONS, "system_actions"),
        (C::APP_DATA, "app_data"),
        (C::DIAGNOSTIC_REPORTS, "diagnostic_reports"),
        (C::LOGS, "logs"),
        (C::ROTATION, "rotation"),
        (C::SETTINGS, "settings"),
        (C::LOCATION, "location"),
        (C::FOLDABLE, "foldable"),
        (C::DIGITAL_CROWN, "digital_crown"),
        (C::ACTION_BUTTON, "action_button"),
        (C::EMULATOR_EVENTS, "emulator_events"),
        (C::SANDBOXED, "sandboxed"),
    ]
    .into_iter()
    .filter(|(bit, _)| supported.contains(*bit))
    .map(|(_, name)| name.to_string())
    .collect::<Vec<_>>()
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tether_hub_link::device_filter::{ARM64_ONLY, DEVICE_CAPABILITIES, SCREEN_H264, X86_ONLY};

    #[test]
    fn every_word_a_hub_knows_has_its_bit() {
        assert!(device_capabilities(Capabilities(0)).is_empty());
        assert!(device_capabilities(Capabilities(1 << 31)).is_empty());
        // What only the machine knows of a device is no bit.
        let words = DEVICE_CAPABILITIES
            .iter()
            .filter(|name| ![ARM64_ONLY, X86_ONLY, SCREEN_H264].contains(name));
        for (bit, &name) in words.enumerate() {
            assert_eq!(
                device_capabilities(Capabilities(1 << bit)),
                DeviceCapabilities::from(vec![name.to_owned()])
            );
        }
    }
}
