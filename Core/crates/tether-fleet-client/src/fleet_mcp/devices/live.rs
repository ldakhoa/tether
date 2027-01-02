use serde_json::{Value, json};
use tether_hub_link::agent::{ACTIVITY, Reply, Request, SHARE};
use tether_hub_link::dial::Dialer;
use tether_hub_link::watch::Activity;
use tether_hub_link::watch::capture::{ENABLED, Marker};

use super::{Connection, LOST};

#[derive(Default)]
pub(super) struct Timeline {
    flows: usize,
    actions: u32,
    step: Value,
    pub(super) exports: Option<bool>,
    test: u32,
    capturing: bool,
    verifying: bool,
}

impl Timeline {
    pub(super) fn capture(&mut self, enabled: bool) {
        if self.exports.is_none() {
            return;
        }
        if self.actions > 0 {
            self.next_flow();
        }
        if enabled {
            self.test += 1;
        }
        self.capturing = enabled;
    }

    fn annotate(&self, event: &mut Value) {
        if self.capturing && !self.verifying {
            event["test"] = json!(self.test);
        }
    }

    pub(super) fn next_flow(&mut self) -> usize {
        self.actions = 0;
        self.flows += 1;
        self.flows
    }

    fn begin(&mut self, request: &Request) -> Option<Value> {
        let action = match request.tool.as_str() {
            "boot_device" => "boot",
            "shutdown_device" => "shutdown",
            "install_app" => "install",
            "launch_app" => "launch",
            "query_ui_tree" => "query",
            "screenshot" => "screenshot",
            "tap" if request.arguments.contains_key("holdMs") => "long_press",
            "tap" => "tap",
            "swipe" => "swipe",
            "type_text" => "type",
            "press_key" => "key",
            "press_button" => "button",
            _ => return None,
        };
        self.actions = self.actions.checked_add(1)?;
        let mut event = json!({
            "direct":true, "flow":self.flows + 1, "step":self.actions, "action":action, "status":"running"
        });
        if action == "type" {
            event["characters"] = json!(request.arguments.get("text")?.as_str()?.chars().count());
        }
        Some(event)
    }
}

fn mark_gesture(reply: Reply, event: &mut Value) -> Reply {
    if let Reply::Gesture {
        point,
        end,
        verified,
        ..
    } = reply
    {
        event["point"] = json!(point);
        if let Some(end) = end {
            event["end"] = json!(end);
        }
        Reply::delivered(verified)
    } else {
        reply
    }
}

impl Connection {
    pub(super) async fn share_capture(&mut self, exports: bool) -> Result<bool, &'static str> {
        let reply = self.request(&Marker::Enable { exports }.request()).await?;
        if matches!(reply, Reply::Done { text } if text == ENABLED) {
            self.timeline.as_mut().ok_or(LOST)?.exports = Some(exports);
            return Ok(exports);
        }
        Ok(false)
    }

    pub(crate) async fn share(
        &mut self,
        dialer: &Dialer,
        dashboard: bool,
        private: bool,
    ) -> Result<(String, String), &'static str> {
        let mut start = Request {
            tool: SHARE.into(),
            arguments: Default::default(),
        };
        if private {
            start
                .arguments
                .insert("ownerOnly".into(), Value::Bool(true));
        } else if dashboard {
            start
                .arguments
                .insert("dashboard".into(), Value::Bool(true));
        }
        let (id, origin) = match self.request(&start).await? {
            Reply::Watching { id, origin } if !private => (id, origin),
            Reply::WatchingPrivate { id, origin } if private => (id, origin),
            Reply::Failed { message } if message == tether_hub_link::agent::NOTHING_KEPT => {
                return Err(tether_hub_link::agent::NOTHING_KEPT);
            }
            _ if private => {
                return Err(
                    "Private Watch requires a hub with owner-only viewing and a Mac that permits watching. The device was disconnected.",
                );
            }
            _ => {
                return Err(
                    "Live sharing is unavailable. Check hub and Mac support and available watch slots. The device was disconnected.",
                );
            }
        };
        let url = crate::flow::watch_url(dialer, origin.as_deref(), &id).ok_or(LOST)?;
        self.timeline = Some(Timeline::default());
        Ok((id, url))
    }

    async fn report(&mut self, mut event: Value) -> Result<(), &'static str> {
        Activity::parse(&event.to_string()).ok_or(LOST)?;
        self.timeline.as_ref().ok_or(LOST)?.annotate(&mut event);
        let Value::Object(arguments) = event else {
            return Err(LOST);
        };
        let update = Request {
            tool: ACTIVITY.into(),
            arguments,
        };
        match self.request(&update).await? {
            Reply::Done { .. } => Ok(()),
            _ => Err(LOST),
        }
    }

    pub(super) async fn direct(&mut self, request: &Request) -> Result<Reply, &'static str> {
        let Some(mut event) = self
            .timeline
            .as_mut()
            .and_then(|timeline| timeline.begin(request))
        else {
            return self.request(request).await.map(|reply| match reply {
                Reply::Gesture { verified, .. } => Reply::delivered(verified),
                other => other,
            });
        };
        self.report(event.clone()).await?;
        let reply = mark_gesture(self.request(request).await?, &mut event);
        event["status"] = json!(if matches!(reply, Reply::Failed { .. }) {
            "failed"
        } else {
            "passed"
        });
        self.report(event).await?;
        Ok(reply)
    }

    pub(crate) async fn replay(&mut self, request: &Request) -> Result<Reply, &'static str> {
        self.replay_observing(request, |_| {}).await
    }

    pub(crate) async fn replay_observing(
        &mut self,
        request: &Request,
        observe: impl FnOnce(&Reply),
    ) -> Result<Reply, &'static str> {
        if request.tool == ACTIVITY {
            if let Some(marker) = request.arguments.get("capture") {
                let reply = self.request(request).await?;
                if !matches!(reply, Reply::Done { .. }) {
                    return Err(LOST);
                }
                let timeline = self.timeline.as_mut().ok_or(LOST)?;
                timeline.verifying = marker == "verify";
                if !timeline.verifying && timeline.capturing {
                    timeline.capture(true);
                }
                return Ok(reply);
            }
            let event = Value::Object(request.arguments.clone());
            self.timeline.as_mut().ok_or(LOST)?.step = event.clone();
            self.report(event).await?;
            return Ok(Reply::Done {
                text: String::new(),
            });
        }
        let reply = self.request(request).await?;
        let Reply::Gesture { verified, .. } = reply else {
            return Ok(reply);
        };
        observe(&reply);
        let Some(timeline) = self.timeline.as_ref() else {
            return Ok(Reply::delivered(verified));
        };
        let mut event = timeline.step.clone();
        let reply = mark_gesture(reply, &mut event);
        self.report(event).await?;
        Ok(reply)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marking_a_live_gesture_keeps_reach_evidence_out_of_the_activity() {
        for verified in [Some(true), Some(false), None] {
            let mut event = json!({});
            let reply = mark_gesture(
                Reply::Gesture {
                    point: [0.25, 0.75],
                    end: None,
                    pinch_radii: None,
                    verified,
                },
                &mut event,
            );
            assert_eq!(event, json!({"point":[0.25,0.75]}));
            let Reply::Done { text } = reply else {
                panic!("expected a receipt")
            };
            assert_eq!(
                tether_core::tools::reach::receipt(&text).is_some(),
                verified == Some(true)
            );
            assert!(!text.contains("0.25"));
        }
    }
    use tether_hub_link::HubAddress;

    #[test]
    fn capture_groups_only_cover_attached_actions_and_flows_on_capable_hubs() {
        let mut timeline = Timeline::default();
        let request = Request {
            tool: "query_ui_tree".into(),
            arguments: Default::default(),
        };
        timeline.capture(true);
        let mut event = timeline.begin(&request).unwrap();
        timeline.annotate(&mut event);
        assert!(event.get("test").is_none());
        timeline.exports = Some(false);
        timeline.capture(true);
        let mut direct = timeline.begin(&request).unwrap();
        timeline.annotate(&mut direct);
        assert_eq!(direct["test"], 1);
        let mut run = json!({"flow":timeline.next_flow()});
        timeline.annotate(&mut run);
        assert_eq!(run["test"], 1);
        timeline.verifying = true;
        let mut replay = json!({});
        timeline.annotate(&mut replay);
        assert!(replay.get("test").is_none());
        timeline.verifying = false;
        timeline.capture(true);
        let mut next = timeline.begin(&request).unwrap();
        timeline.annotate(&mut next);
        assert_eq!(next["test"], 2);
        timeline.capture(false);
        let mut plain = timeline.begin(&request).unwrap();
        timeline.annotate(&mut plain);
        assert!(plain.get("test").is_none());
        assert_ne!(plain["flow"], next["flow"]);
    }

    #[test]
    fn direct_activity_only_names_actions_and_counts_characters() {
        let mut timeline = Timeline::default();
        for (tool, arguments, action) in [
            ("type_text", json!({"text":"private😊"}), "type"),
            ("press_key", json!({"key":"private"}), "key"),
            (
                "launch_app",
                json!({"bundle_id":"com.example.private"}),
                "launch",
            ),
            ("tap", json!({"label":"private","holdMs":900}), "long_press"),
            ("install_app", json!({"buildId":1234}), "install"),
        ] {
            let request = Request {
                tool: tool.into(),
                arguments: arguments.as_object().unwrap().clone(),
            };
            let event = timeline.begin(&request).unwrap();
            assert!(Activity::parse(&event.to_string()).is_some());
            assert_eq!(event["action"], action);
            assert_eq!(event["direct"], true);
            assert_eq!(event["flow"], 1);
            assert!(!event.to_string().contains("private"));
            assert!(!event.to_string().contains("1234"));
            if tool == "type_text" {
                assert_eq!(event["characters"], 8);
            }
        }
        assert_eq!(timeline.next_flow(), 1);
        let event = timeline
            .begin(&Request {
                tool: "screenshot".into(),
                arguments: Default::default(),
            })
            .unwrap();
        assert_eq!(event["flow"], 2);
        assert_eq!(event["step"], 1);
    }

    #[test]
    fn links_only_accept_a_uuid_and_an_https_public_origin() {
        let dialer = Dialer::new(HubAddress::parse("http://127.0.0.1:4000").unwrap()).unwrap();
        let id = "00000000-0000-4000-8000-00000000a001";
        assert_eq!(
            crate::flow::watch_url(&dialer, Some("https://hub.example.com"), id).unwrap(),
            format!("https://hub.example.com/watch#{id}")
        );
        for origin in [
            None,
            Some("http://localhost:9000"),
            Some("https://example.com/private"),
        ] {
            assert_eq!(
                crate::flow::watch_url(&dialer, origin, id).unwrap(),
                format!("http://127.0.0.1:4000/watch#{id}")
            );
        }
        assert!(crate::flow::watch_url(&dialer, None, "../private").is_none());
    }
}
