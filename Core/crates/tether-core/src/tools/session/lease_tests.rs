//! Internal runner paths. Keep the public allowlist for pinned connections narrow.
use super::*;
use crate::device::{DeviceBackend, DeviceRegistry, DeviceSession};
use crate::goal::{Conversation, ModelError, ModelSetup, ModelStarter, Piece};
use crate::host::{FixedApprovals, NoObserver};
use crate::model::{DeviceResult, Rect, UiElement};
use crate::testing::{FakeBackend, FakeSession};
use async_trait::async_trait;
use serde_json::json;
use std::sync::atomic::AtomicUsize;

const ID: &str = "FAKE-IPHONE";

struct Lease {
    phone: Arc<FakeSession>,
    setup: bool,
    permanent: bool,
    ready: AtomicBool,
    lost: AtomicBool,
    requests: AtomicUsize,
}

#[async_trait]
impl DeviceHolds for Lease {
    async fn agent_call(&self, id: &str) -> Result<(), String> {
        assert_eq!(id, ID);
        if self.lost.load(Ordering::SeqCst) {
            self.lost.store(self.permanent, Ordering::SeqCst);
            Err("Original lease ended.".into())
        } else {
            Ok(())
        }
    }
    async fn release(&self, _: &str) -> bool {
        false
    }
}

#[async_trait]
impl DeviceBackend for Lease {
    async fn devices(&self, _: bool) -> DeviceResult<Vec<DeviceDescriptor>> {
        Ok(vec![self.phone.device()])
    }
    async fn open_session(&self, id: &str) -> DeviceResult<Arc<dyn DeviceSession>> {
        assert_eq!(id, ID);
        if self.setup && self.ready.swap(false, Ordering::SeqCst) {
            tokio::time::sleep(Duration::from_millis(50)).await;
            self.lost.store(true, Ordering::SeqCst);
        }
        Ok(self.phone.clone())
    }
}

struct Starter(Arc<Lease>);

#[async_trait]
impl ModelStarter for Starter {
    async fn start(&self, _: &ModelSetup) -> Result<Box<dyn Conversation>, ModelError> {
        Ok(Box::new(Turn(self.0.clone(), false)))
    }
}

struct Turn(Arc<Lease>, bool);
#[async_trait]
impl Conversation for Turn {
    async fn send(&mut self, _: &str) -> Result<(), ModelError> {
        self.0.requests.fetch_add(1, Ordering::SeqCst);
        self.0.ready.store(true, Ordering::SeqCst);
        self.1 = true;
        Ok(())
    }
    async fn next(&mut self) -> Result<Piece, ModelError> {
        if !std::mem::take(&mut self.1) {
            return Ok(Piece::End);
        }
        Ok(Piece::Text(
            if self.0.requests.load(Ordering::SeqCst) == 1 {
                "tap \"Next\""
            } else {
                "done \"Finished\""
            }
            .into(),
        ))
    }
}

fn screen(ready: bool) -> UiElement {
    let labels = if ready {
        vec!["Next", "Private"]
    } else {
        vec!["Wait"]
    };
    UiElement::new("Application", Rect::new(0., 0., 402., 874.)).children(
        labels
            .into_iter()
            .enumerate()
            .map(|(i, label)| {
                UiElement::new("Button", Rect::new(30., 200. + 60. * i as f64, 150., 40.))
                    .label(label)
            })
            .collect(),
    )
}

#[tokio::test(start_paused = true)]
async fn a_lease_refusal_before_dispatch_is_never_a_declined_approval() {
    for tool in [Tool::RunGoal, Tool::RunSteps, Tool::Batch] {
        for setup in [false, true] {
            for permanent in [false, true] {
                let phone = FakeBackend::new().fake_session(ID).unwrap();
                phone.set_ui_tree(screen(setup));
                let lease = Arc::new(Lease {
                    phone: phone.clone(),
                    setup,
                    permanent,
                    ready: AtomicBool::new(tool != Tool::RunGoal),
                    lost: AtomicBool::new(false),
                    requests: AtomicUsize::new(0),
                });
                let host = ToolHost::new(
                    DeviceRegistry::new(vec![lease.clone()]),
                    Arc::new(FixedApprovals(ApprovalDecision::Deny)),
                    Arc::new(NoObserver),
                );
                host.goals.set_enabled(true);
                host.goals
                    .set_starter(Some(Arc::new(Starter(lease.clone()))));
                let session = ToolSession::new(Arc::new(host), AgentClient::new("Fleet"))
                    .pin_virtual_device(ID.into(), lease.clone());
                session.identify_software("claude-code");
                let mut args = match tool {
                    Tool::RunGoal => json!({"goal":"tap Next"}),
                    Tool::RunSteps => json!({"commands":"tap \"Next\""}),
                    _ => json!({"steps":[{"tool":"tap","label":"Next"}],"return_ui":true}),
                };
                args["device"] = json!(ID);
                let args = args.as_object().unwrap();
                assert!(matches!(
                    session.call(tool.name(), args).await,
                    Err(ToolFailure::Denied(_))
                ));
                let parsed = ParsedCall::parse(tool, args, &session.host.paths.home).unwrap();
                let recorder = ActivityRecorder::new(
                    session.host.observer.clone(),
                    session.client(),
                    tool.name(),
                );
                let change = async {
                    if !setup {
                        tokio::time::sleep(Duration::from_millis(350)).await;
                        assert!(lease.ready.load(Ordering::SeqCst));
                        lease.lost.store(true, Ordering::SeqCst);
                        phone.set_ui_tree(screen(true));
                    }
                };
                let device = phone.device();
                let (out, ()) = tokio::join!(
                    Box::pin(session.call_on(&parsed, Some(&device), recorder, None)),
                    change
                );
                let out = out.unwrap();
                let text = out.joined_text();
                assert!(
                    out.is_error
                        && text.contains("Original lease ended.")
                        && text.contains("no longer")
                        && !text.contains("declined")
                        && !text.contains("Tapped")
                        && !text.contains("Private"),
                    "{tool:?} {setup} {permanent} {text}"
                );
                if tool == Tool::RunGoal {
                    assert!(text.starts_with("Status: taken"), "{text}");
                    assert_eq!(lease.requests.load(Ordering::SeqCst), 1);
                }
                assert!(phone.touches().is_empty());
                assert_eq!(lease.agent_call(ID).await.is_err(), permanent);
            }
        }
    }
}

// The step language currently offers no prompt-requiring command. Exercise the
// same timed dispatch with an approval-bearing tool without expanding that language.
#[tokio::test(start_paused = true)]
async fn an_approval_and_renewal_cannot_restart_the_commands_clock() {
    struct Prompt(u64, bool);
    #[async_trait]
    impl crate::host::ApprovalProvider for Prompt {
        async fn decide(&self, _: ApprovalRequest) -> ApprovalDecision {
            tokio::time::sleep(Duration::from_millis(self.0)).await;
            if self.1 {
                ApprovalDecision::AllowOnce
            } else {
                ApprovalDecision::Deny
            }
        }
    }
    for (delay, allow) in [(999, true), (1000, true), (1100, false)] {
        let backend = Arc::new(FakeBackend::new());
        let phone = backend.fake_session(ID).unwrap();
        let holds = Arc::new(crate::device_holds::fake::FakeDeviceHolds::default());
        let mut host = ToolHost::new(
            DeviceRegistry::new(vec![backend]),
            Arc::new(Prompt(delay, allow)),
            Arc::new(NoObserver),
        );
        host.holds = Some(holds.clone());
        let session = ToolSession::new(Arc::new(host), AgentClient::new("Test"));
        session.keep_to_device_holds();
        let device = phone.device();
        let args = json!({"device":ID,"url":"https://example.com/"});
        let parsed = ParsedCall::parse(
            Tool::OpenUrl,
            args.as_object().unwrap(),
            &session.host.paths.home,
        )
        .unwrap();
        let permit = holds.claim_work(ID).await.unwrap();
        let context = CallContext::new(&session, Some(&permit));
        let (out, late) = step_runner::timed_command(session.run_unless_taken(
            &parsed,
            Some(&device),
            true,
            &|_| {},
            &|_| {},
            &context,
        ))
        .await;
        assert_eq!(late, delay >= 1000);
        if allow {
            assert!(matches!(out, Ok(Ok(_))), "{out:?}");
            assert!(context.report.action().is_some());
        } else {
            assert!(matches!(out, Err(ToolFailure::Denied(_))), "{out:?}");
            assert!(phone.events().is_empty());
            assert!(context.report.action().is_none());
        }
    }
}

#[tokio::test]
async fn fleet_launch_variables_need_fresh_approval_and_the_original_ios_hold() {
    use crate::device_holds::fake::FakeDeviceHolds;
    struct Prompt {
        calls: AtomicUsize,
        holds: Arc<FakeDeviceHolds>,
    }
    #[async_trait]
    impl crate::host::ApprovalProvider for Prompt {
        async fn decide(&self, request: ApprovalRequest) -> ApprovalDecision {
            assert_eq!(request.device_id.as_deref(), Some(ID));
            assert_eq!(request.tool, "launch_app");
            assert!(request.asked_every_time && !request.can_stop_asking);
            assert!(!format!("{request:?}").contains("fixture-value"));
            assert!(request.title.contains("com.example.Notes"));
            match self.calls.fetch_add(1, Ordering::SeqCst) {
                0 => ApprovalDecision::Deny,
                1 => ApprovalDecision::AllowOnce,
                2 => {
                    self.holds.hold_for_person(ID);
                    ApprovalDecision::AllowOnce
                }
                _ => panic!("unexpected prompt"),
            }
        }
    }
    for android in [false, true] {
        let mut descriptor = FakeBackend::new().fake_session(ID).unwrap().device();
        if android {
            descriptor.kind = DeviceKind::Emulator;
            descriptor.platform = DevicePlatform::Android;
        }
        let backend = Arc::new(FakeBackend::with_devices("fake", vec![descriptor]));
        let phone = backend.fake_session(ID).unwrap();
        let holds = Arc::new(FakeDeviceHolds::default());
        let prompt = Arc::new(Prompt {
            calls: AtomicUsize::new(0),
            holds: holds.clone(),
        });
        let host = ToolHost::new(
            DeviceRegistry::new(vec![backend]),
            prompt.clone(),
            Arc::new(NoObserver),
        );
        let session = ToolSession::new(Arc::new(host), AgentClient::new("QA"))
            .pin_virtual_device(ID.into(), holds);
        let mut args = json!({"device":ID,"bundle_id":"com.example.Notes","terminate_running":true,
            "environment":{"APP_MODE":"fixture-value","QA_PROMPT":false}});
        let launch =
            async |value: &Value| session.call("launch_app", value.as_object().unwrap()).await;
        if android {
            assert!(launch(&args).await.is_err());
            assert!(phone.launches().is_empty());
            assert_eq!(prompt.calls.load(Ordering::SeqCst), 0);
            continue;
        }
        assert!(matches!(launch(&args).await, Err(ToolFailure::Denied(_))));
        assert!(phone.launches().is_empty());
        let allowed = launch(&args).await.unwrap();
        assert!(!allowed.is_error && !format!("{allowed:?}").contains("fixture-value"));
        assert_eq!(phone.launches().len(), 1);
        assert_eq!(phone.launches()[0].1.environment.len(), 2);
        assert!(
            phone.launches()[0]
                .1
                .environment
                .contains(&("APP_MODE".into(), "fixture-value".into()))
        );
        // The next ordinary launch does not inherit variables or ask for them.
        let saved = args.as_object_mut().unwrap().remove("environment").unwrap();
        assert!(!launch(&args).await.unwrap().is_error);
        assert!(phone.launches()[1].1.environment.is_empty());
        args["environment"] = saved;
        assert!(launch(&args).await.is_err());
        assert_eq!(phone.launches().len(), 2);
        assert_eq!(prompt.calls.load(Ordering::SeqCst), 3);
    }
}
