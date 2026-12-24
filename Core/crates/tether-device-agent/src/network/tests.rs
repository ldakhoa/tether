//! A flow's network steps through the agent of a hold, with a fake emulator's airplane mode and
//! a fake filter for the simulator.

use serde_json::{Value, json};
use tether_core::host::{AgentClient, ApprovalDecision};
use tether_core::settings::{DeviceSetting, DeviceSettingsState, SettingKey};
use tether_core::testing::FakeEvent;
use tether_hub_link::agent::{
    DeviceAgent, FLOW_NETWORK, Request, SAVE_BASELINE, SAVE_BEGAN, SAVE_NETWORK, UNSUPPORTED,
};
use tokio_util::sync::CancellationToken;

use super::*;
use crate::guest::tests::{EMULATOR, Mac, SIMULATOR};

/// No question is asked for a network step, so whoever answers says no.
fn mac(device: &'static str, single_use: bool) -> Mac {
    let mac = Mac::with(device, Some(ApprovalDecision::Deny), single_use);
    if device == EMULATOR {
        mac.session().set_unsupported_settings(Default::default());
        airplane(&mac, false);
    }
    mac
}

fn airplane(mac: &Mac, on: bool) {
    mac.session().set_settings(DeviceSettingsState {
        airplane_mode: Some(on),
        ..Default::default()
    });
}

fn is_offline(mac: &Mac) -> bool {
    mac.session().settings_now().airplane_mode == Some(true)
}

async fn held(mac: &Mac) -> Arc<dyn DeviceAgent> {
    let agent = mac.open(None);
    agent.claim().await.unwrap();
    agent
}

async fn ask(agent: &Arc<dyn DeviceAgent>, arguments: Value) -> Result<String, String> {
    let request = Request {
        tool: FLOW_NETWORK.into(),
        arguments: arguments.as_object().unwrap().clone(),
    };
    match agent.call(request, CancellationToken::new()).await {
        Reply::Done { text } => Ok(text),
        Reply::Failed { message } => Err(message),
        _ => panic!("a network step answers done or failed"),
    }
}

fn ok(text: &str) -> Result<String, String> {
    Ok(text.into())
}

fn refused(text: &str) -> Result<String, String> {
    Err(text.into())
}

#[tokio::test]
async fn an_emulator_goes_offline_and_comes_back_with_proof() {
    for single_use in [true, false] {
        let mac = mac(EMULATOR, single_use);
        let agent = held(&mac).await;
        assert_eq!(ask(&agent, json!({})).await, ok(NETWORK_CONTROL_READY));
        assert!(mac.session().events().is_empty(), "a check changes nothing");
        assert_eq!(
            ask(&agent, json!({"offline": true})).await,
            ok(NETWORK_OFFLINE)
        );
        assert!(is_offline(&mac));
        assert_eq!(
            ask(&agent, json!({"offline": false})).await,
            ok(NETWORK_ONLINE)
        );
        assert_eq!(
            mac.session().events(),
            [
                FakeEvent::Setting(DeviceSetting::AirplaneMode(true)),
                FakeEvent::Setting(DeviceSetting::AirplaneMode(false)),
            ]
        );
        assert!(mac.asked.1.lock().unwrap().is_empty());
    }
}

/// The machine undoes what a hold leaves on an emulator that stays; the flow's client may be gone.
#[tokio::test]
async fn an_emulator_that_stays_comes_back_online_after_its_hold() {
    let mac = mac(EMULATOR, false);
    let agent = held(&mac).await;
    ask(&agent, json!({"offline": true})).await.unwrap();
    drop(agent);
    assert!(is_offline(&mac));
    let restores = std::mem::take(&mut *mac.sessions.restores.lock().unwrap());
    assert!(!restores.is_empty());
    for restore in restores {
        assert!(restore.run().await);
    }
    assert!(!is_offline(&mac));
}

#[tokio::test]
async fn a_simulator_goes_offline_only_where_the_machine_can_cut_it() {
    let mac = mac(SIMULATOR, false);
    let agent = held(&mac).await;
    assert_eq!(ask(&agent, json!({})).await, refused(NETWORK_UNAVAILABLE));
    assert_eq!(
        ask(&agent, json!({"offline": true})).await,
        refused(NETWORK_NOT_OFFLINE)
    );

    let filter = |offline| *mac.sessions.offline.lock().unwrap() = Some(offline);
    filter(true);
    assert_eq!(ask(&agent, json!({})).await, refused(NETWORK_UNAVAILABLE));
    filter(false);
    assert_eq!(ask(&agent, json!({})).await, ok(NETWORK_CONTROL_READY));
    assert_eq!(
        ask(&agent, json!({"offline": true})).await,
        ok(NETWORK_OFFLINE)
    );
    assert_eq!(*mac.sessions.offline.lock().unwrap(), Some(true));
    assert_eq!(
        ask(&agent, json!({"offline": false})).await,
        ok(NETWORK_ONLINE)
    );
}

/// What a flow saw counts as offline only when nobody brought the device back meanwhile.
#[tokio::test]
async fn a_network_that_came_back_during_the_flow_is_said() {
    let mac = mac(EMULATOR, true);
    let agent = held(&mac).await;
    for next in [false, true] {
        ask(&agent, json!({"offline": true})).await.unwrap();
        airplane(&mac, false);
        assert_eq!(
            ask(&agent, json!({"offline": next})).await,
            refused(NETWORK_INTERRUPTED)
        );
        assert!(!is_offline(&mac));
        // Said once. The device is online, and a flow that asks for it hears so.
        assert_eq!(
            ask(&agent, json!({"offline": false})).await,
            ok(NETWORK_ONLINE)
        );
    }
}

#[tokio::test]
async fn a_device_whose_network_cannot_be_cut_or_that_is_not_held_is_refused() {
    let mac = mac(EMULATOR, true);
    let agent = mac.open(None);
    assert!(ask(&agent, json!({})).await.is_err(), "not held");
    agent.claim().await.unwrap();
    for arguments in [
        json!({"offline": "yes"}),
        json!({"offline": true, "device": SIMULATOR}),
    ] {
        assert_eq!(ask(&agent, arguments).await, refused(UNSUPPORTED));
    }
    let reasons = [(SettingKey::AirplaneMode, "No airplane mode.".to_owned())];
    mac.session().set_unsupported_settings(reasons.into());
    assert_eq!(ask(&agent, json!({})).await, refused(NETWORK_UNAVAILABLE));
    assert!(mac.session().events().is_empty());
}

/// Its copies would start without a network.
#[tokio::test]
async fn an_emulator_that_a_flow_left_offline_cannot_be_saved() {
    let mac = mac(EMULATOR, true);
    let agent = held(&mac).await;
    let save = || {
        let arguments = json!({"name": "shop@1", "save": "5f2a"});
        let request = Request {
            tool: SAVE_BASELINE.into(),
            arguments: arguments.as_object().unwrap().clone(),
        };
        agent.call(request, CancellationToken::new())
    };
    ask(&agent, json!({"offline": true})).await.unwrap();
    assert!(matches!(save().await, Reply::Failed { message } if message == SAVE_NETWORK));
    assert!(mac.sessions.saves.lock().unwrap().is_empty());
    ask(&agent, json!({"offline": false})).await.unwrap();
    assert!(matches!(save().await, Reply::Done { text } if text == SAVE_BEGAN));
}

/// Airplane mode does not cut web traffic that is led through the holder's machine over adb.
#[tokio::test]
async fn an_emulator_whose_traffic_is_led_away_counts_as_online() {
    let mac = mac(EMULATOR, true);
    let guest = Guest::new(
        mac.sessions.clone(),
        mac.tools.clone(),
        AgentClient::new("Fleet agent"),
        EMULATOR.into(),
        mac.tools.holds.clone().unwrap(),
        mac.lease(),
    );
    guest.led_away.store(true, Ordering::SeqCst);
    for (wanted, said) in [(None, NETWORK_LED_HERE), (Some(true), NETWORK_NOT_OFFLINE)] {
        assert!(
            matches!(guest.network(wanted).await, Reply::Failed { message } if message == said)
        );
    }
    assert!(mac.session().events().is_empty());
}
