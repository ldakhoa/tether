use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;

pub mod capture;

pub const FRAME_LIMIT: usize = 1024 * 1024;
pub const EDGE: u32 = 1280;
const LEGACY_EDGE: u32 = 640;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameSize(u32);

impl FrameSize {
    pub fn negotiated(edge: Option<u32>) -> Self {
        Self(
            edge.filter(|size| (160..=EDGE).contains(size))
                .unwrap_or(LEGACY_EDGE),
        )
    }

    pub fn for_platform(self, platform: &str) -> Self {
        self.configured(platform, |name| std::env::var(name).ok())
    }

    fn configured(self, platform: &str, read: impl Fn(&str) -> Option<String>) -> Self {
        let size = |name| {
            let value = read(name)?.trim().parse::<u32>().ok()?;
            (value == 0 || (160..=16384).contains(&value)).then_some(value & !1)
        };
        let specific = match platform {
            "iOS" | "iPadOS" => size("TETHER_IOS_MAX_SIZE"),
            "android" => size("TETHER_ANDROID_MAX_SIZE"),
            _ => None,
        };
        match specific
            .or_else(|| size("TETHER_MAX_SIZE"))
            .or_else(|| size("TETHER_MAX_SIZE_LAN"))
        {
            None | Some(0) => self,
            Some(limit) => Self(self.0.min(limit)),
        }
    }

    pub fn request(self, have: Option<&str>) -> Map<String, Value> {
        let mut args = Map::from_iter([("max_long_edge".into(), json!(self.0))]);
        if self.0 > LEGACY_EDGE {
            args.insert("resolution".into(), json!("native"));
        }
        if let Some(token) = have {
            args.insert("have".into(), json!(token));
        }
        args
    }

    pub fn smaller(self) -> Option<Self> {
        match self.0 {
            641.. => Some(Self(LEGACY_EDGE)),
            481.. => Some(Self(480)),
            _ => None,
        }
    }

    pub fn accepts(self, data: &[u8]) -> bool {
        data.len() <= FRAME_LIMIT
            && crate::agent::screenshot_mime(data) == Some("image/png")
            && data[16..24]
                .as_chunks::<4>()
                .0
                .iter()
                .all(|number| (1..=self.0).contains(&u32::from_be_bytes(*number)))
    }
}

pub fn socket_config() -> WebSocketConfig {
    crate::protocol::socket_limits(FRAME_LIMIT, FRAME_LIMIT + 1024)
}

#[derive(PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Action {
    Boot,
    Shutdown,
    Install,
    Screenshot,
    Query,
    Tap,
    TurnOn,
    TurnOff,
    DoubleTap,
    LongPress,
    Pinch,
    Swipe,
    Scroll,
    Type,
    Key,
    #[serde(rename = "ime_action")]
    KeyboardSubmit,
    Button,
    Launch,
    ClearState,
    Terminate,
    OpenUrl,
    Rotate,
    Fold,
    Network,
    Back,
    Visible,
    Absent,
    FieldValue,
    Settle,
    WaitFor,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Status {
    Running,
    Passed,
    Failed,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Activity {
    flow: u32,
    step: u32,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    direct: bool,
    action: Action,
    status: Status,
    #[serde(skip_serializing_if = "Option::is_none")]
    characters: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    point: Option<[f64; 2]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    end: Option<[f64; 2]>,
}

impl Activity {
    pub fn parse(text: &str) -> Option<Self> {
        if text.len() > 512 {
            return None;
        }
        let activity: Self = serde_json::from_str(text).ok()?;
        let valid = activity.flow > 0
            && activity.step > 0
            && (activity.characters.is_none() || matches!(activity.action, Action::Type))
            && (activity.point.is_none()
                || matches!(
                    activity.action,
                    Action::Tap
                        | Action::TurnOn
                        | Action::TurnOff
                        | Action::DoubleTap
                        | Action::LongPress
                        | Action::Pinch
                        | Action::Swipe
                        | Action::Scroll
                ))
            && (activity.end.is_none()
                || (activity.point.is_some()
                    && matches!(activity.action, Action::Swipe | Action::Scroll)))
            && (!matches!(activity.action, Action::Scroll)
                || activity.point.is_some() == activity.end.is_some())
            && activity
                .point
                .iter()
                .chain(&activity.end)
                .flatten()
                .all(|value| (0.0..=1.0).contains(value));
        valid.then_some(activity)
    }
}

pub fn valid_frame(data: &[u8]) -> bool {
    FrameSize(EDGE).accepts(data)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn old_hubs_and_out_of_range_announcements_use_the_old_capture_size() {
        for edge in [None, Some(0), Some(159), Some(1281), Some(u32::MAX)] {
            assert_eq!(
                Value::Object(FrameSize::negotiated(edge).request(None)),
                json!({"max_long_edge":640})
            );
        }
        let large = FrameSize::negotiated(Some(1280));
        assert_eq!(
            Value::Object(large.request(Some("token"))),
            json!({"max_long_edge":1280, "resolution":"native", "have":"token"})
        );
        let medium = large.smaller().unwrap();
        assert_eq!(medium, FrameSize(640));
        assert_eq!(medium.smaller(), Some(FrameSize(480)));
        assert_eq!(FrameSize(500).smaller(), Some(FrameSize(480)));
        assert_eq!(FrameSize(480).smaller(), None);
        assert_eq!(FrameSize(160).smaller(), None);
    }

    #[test]
    fn platform_limits_can_override_global_and_lan_but_not_the_watch_transport() {
        let settings = |name: &str| match name {
            "TETHER_IOS_MAX_SIZE" => Some("0".into()),
            "TETHER_ANDROID_MAX_SIZE" => Some(" 561 ".into()),
            "TETHER_MAX_SIZE" => Some("800".into()),
            "TETHER_MAX_SIZE_LAN" => Some("720".into()),
            _ => None,
        };
        let size = FrameSize(EDGE);
        assert_eq!(size.configured("iOS", settings), FrameSize(1280));
        assert_eq!(size.configured("iPadOS", settings), FrameSize(1280));
        assert_eq!(size.configured("android", settings), FrameSize(560));
        assert_eq!(size.configured("watchOS", settings), FrameSize(800));
        assert_eq!(FrameSize(640).configured("iOS", settings), FrameSize(640));
        let invalid = |name: &str| match name {
            "TETHER_IOS_MAX_SIZE" => Some("-1".into()),
            "TETHER_MAX_SIZE" => Some("16385".into()),
            _ => settings(name),
        };
        assert_eq!(size.configured("iOS", invalid), FrameSize(720));
    }

    #[test]
    fn actions_do_not_accept_free_text_extra_fields_or_offscreen_points() {
        let valid = json!({"flow":1,"step":3,"action":"tap","status":"passed","point":[0.1,0.8]});
        assert!(Activity::parse(&valid.to_string()).is_some());
        for (field, value) in [
            ("action", json!("unrecognized")),
            ("status", json!("error message")),
            ("characters", json!(1)),
            ("text", json!("hidden")),
            ("url", json!("hidden")),
            ("point", json!([0.5, -0.1])),
            ("point", json!([1.1, 0.5])),
            ("point", json!([0.2])),
            ("end", json!([0.5, 0.5])),
            ("action", json!("type")),
            ("direct", json!("private")),
            ("flow", json!(0)),
            ("step", json!(0)),
        ] {
            let mut invalid = valid.clone();
            invalid[field] = value;
            assert!(Activity::parse(&invalid.to_string()).is_none());
        }
    }

    #[test]
    fn switch_activity_allows_only_canonical_names_and_an_optional_touch_point() {
        for action in ["turn_on", "turn_off"] {
            let mut event = json!({"flow":1,"step":2,"action":action,"status":"running"});
            assert!(Activity::parse(&event.to_string()).is_some());
            event["point"] = json!([0, 1]);
            event["status"] = json!("passed");
            let parsed = Activity::parse(&event.to_string()).unwrap();
            assert_eq!(json!(parsed)["action"], action);
            for (key, value) in [
                ("action", json!("turnOn")),
                ("action", json!("turnOff")),
                ("point", json!([0.5, 1.01])),
                ("end", json!([0.5, 0.5])),
                ("characters", json!(1)),
                ("id", json!("private")),
                ("checked", json!(false)),
            ] {
                let mut invalid = event.clone();
                invalid[key] = value;
                assert!(Activity::parse(&invalid.to_string()).is_none());
            }
        }
    }

    #[test]
    fn keyboard_actions_are_visible_without_text_length_or_touch_location() {
        let event = json!({"flow":1,"step":4,"action":"ime_action","status":"running"});
        assert!(Activity::parse(&event.to_string()).is_some());
        for (key, value) in [
            ("characters", json!(1)),
            ("point", json!([0.2, 0.8])),
            ("text", json!("test")),
        ] {
            let mut invalid = event.clone();
            invalid[key] = value;
            assert!(Activity::parse(&invalid.to_string()).is_none());
        }
    }

    #[test]
    fn a_scroll_can_report_a_complete_stroke_or_no_geometry() {
        let mut event = json!({"flow":1,"step":1,"action":"scroll","status":"running"});
        assert!(Activity::parse(&event.to_string()).is_some());
        event["point"] = json!([0.5, 0.7]);
        assert!(Activity::parse(&event.to_string()).is_none());
        event["end"] = json!([0.5, 0.3]);
        assert!(Activity::parse(&event.to_string()).is_some());
        event["end"] = json!([0.5, -0.1]);
        assert!(Activity::parse(&event.to_string()).is_none());
    }

    #[test]
    fn accepts_touch_edges_but_not_partial_swipes_or_large_events() {
        let mut event =
            json!({"direct":true,"flow":1,"step":1,"action":"swipe","status":"passed","end":[1,0]});
        assert!(Activity::parse(&event.to_string()).is_none());
        event["point"] = json!([0, 1]);
        let text = event.to_string();
        assert!(Activity::parse(&text).is_some());
        assert!(Activity::parse(&format!("{text:512}")).is_some());
        assert!(Activity::parse(&format!("{text:513}")).is_none());
        event["end"] = json!([0, -1]);
        assert!(Activity::parse(&event.to_string()).is_none());
    }

    #[test]
    fn frame_envelope_rejects_truncation_trailing_bytes_and_oversize_images() {
        let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x01\0\0\0\x01".to_vec();
        assert!(!valid_frame(&png));
        png.resize(45, 0);
        assert!(!valid_frame(&png));
        let end = b"\0\0\0\0IEND\xaeB`\x82";
        png.extend(end);
        assert!(valid_frame(&png));
        for offset in [16, 20] {
            for edge in [0, EDGE + 1, u32::MAX, EDGE] {
                png[offset..offset + 4].copy_from_slice(&edge.to_be_bytes());
                assert_eq!(valid_frame(&png), edge == EDGE);
            }
        }
        assert!(!FrameSize::negotiated(None).accepts(&png));
        png.push(0);
        assert!(!valid_frame(&png));
        png.resize(FRAME_LIMIT - end.len(), 0);
        png.extend(end);
        assert!(valid_frame(&png));
        png.insert(40, 0);
        assert!(!valid_frame(&png));
    }
}
