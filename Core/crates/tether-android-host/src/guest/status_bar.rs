//! The status bar of System UI's demo mode: a fixed clock, signal and battery for screenshots.

use tether_core::app_actions::{
    BatteryState, CellularMode, DataNetwork, StatusBarOverride, WifiMode,
};

const DEMO: &str = "am broadcast -a com.android.systemui.demo -e command";

/// The four digits demo mode takes for "9:41", "09:41 AM", an ISO time or "0941".
pub fn clock(time: &str) -> Option<String> {
    let time = time.trim();
    let bytes = time.as_bytes();
    let digit = |at: usize| bytes.get(at).filter(|c| c.is_ascii_digit()).copied();
    let two =
        |at: usize| Some(u32::from(digit(at)? - b'0') * 10 + u32::from(digit(at + 1)? - b'0'));
    for (at, _) in time.match_indices('T') {
        if let (Some(hour), Some(b':'), Some(minute)) =
            (two(at + 1), bytes.get(at + 3), two(at + 4))
        {
            return Some(format!("{hour:02}{minute:02}"));
        }
    }
    // The first "H:MM" or "HH:MM"; one that is no time of day ends the search.
    for (at, _) in time.match_indices(':') {
        let Some(minute) = two(at + 1) else { continue };
        let Some(ones) = at.checked_sub(1).and_then(digit) else {
            continue;
        };
        let tens = at.checked_sub(2).and_then(digit).unwrap_or(b'0');
        let hour = u32::from(tens - b'0') * 10 + u32::from(ones - b'0');
        if hour < 24 && minute < 60 {
            return Some(format!("{hour:02}{minute:02}"));
        }
        break;
    }
    (bytes.len() == 4 && bytes.iter().all(u8::is_ascii_digit)).then(|| time.to_owned())
}

fn data_type(network: DataNetwork) -> &'static str {
    match network {
        DataNetwork::Hide | DataNetwork::Wifi => "hide",
        DataNetwork::ThreeG => "3g",
        DataNetwork::FourG => "4g",
        DataNetwork::Lte => "lte",
        DataNetwork::LteAdvanced | DataNetwork::LtePlus => "lte+",
        DataNetwork::FiveG => "5g",
        DataNetwork::FiveGPlus | DataNetwork::FiveGUwb | DataNetwork::FiveGUc => "5g+",
    }
}

/// The commands that enter demo mode with `status`, or leave it when there is nothing to show.
/// Demo mode has no carrier name, so that is left out, as on the Mac.
pub fn commands(status: Option<&StatusBarOverride>) -> Vec<String> {
    let status = status.map(|status| StatusBarOverride {
        time: status.time.clone().filter(|time| !time.trim().is_empty()),
        wifi_bars: status.wifi_bars.map(|bars| bars.min(3)),
        cellular_bars: status.cellular_bars.map(|bars| bars.min(4)),
        battery_level: status.battery_level.map(|level| level.min(100)),
        ..status.clone()
    });
    let Some(status) = status.filter(|status| !status.is_empty()) else {
        return vec![format!("{DEMO} exit")];
    };
    let mut commands = vec![
        "settings put global sysui_demo_allowed 1".into(),
        format!("{DEMO} enter"),
        format!("{DEMO} notifications -e visible false"),
    ];
    if let Some(time) = status.time.as_deref().and_then(clock) {
        commands.push(format!("{DEMO} clock -e hhmm {time}"));
    }
    let shown = |hidden: bool| if hidden { "hide" } else { "show" };
    if status.wifi_mode.is_some() || status.wifi_bars.is_some() {
        let show = shown(status.wifi_mode == Some(WifiMode::Failed));
        // Tether counts 0 to 3 bars, demo mode 0 to 4.
        let level = match status.wifi_bars {
            None => 4,
            Some(0) => 0,
            Some(bars) => bars + 1,
        };
        commands.push(format!("{DEMO} network -e wifi {show} -e level {level}"));
    }
    if status.cellular_mode.is_some()
        || status.cellular_bars.is_some()
        || status.data_network.is_some()
    {
        let show = shown(matches!(
            status.cellular_mode,
            Some(CellularMode::NotSupported | CellularMode::Failed)
        ));
        let level = status.cellular_bars.unwrap_or(4);
        let mut command = format!("{DEMO} network -e mobile {show} -e level {level}");
        if let Some(network) = status.data_network {
            command += &format!(" -e datatype {}", data_type(network));
        }
        commands.push(command);
    }
    if status.battery_level.is_some() || status.battery_state.is_some() {
        let level = status.battery_level.unwrap_or(100);
        let plugged = status.battery_state == Some(BatteryState::Charging);
        commands.push(format!(
            "{DEMO} battery -e level {level} -e plugged {plugged}"
        ));
    }
    commands
}

#[cfg(test)]
mod tests {
    use tether_core::device::DeviceSession;

    use super::*;
    use crate::fake_adb::Reply;
    use crate::session::tests::session_with;

    #[test]
    fn reads_the_clock_a_screenshot_shows() {
        for (time, digits) in [
            ("9:41", Some("0941")),
            (" 09:41 AM", Some("0941")),
            ("2027-01-09T14:05:00Z", Some("1405")),
            ("1830", Some("1830")),
            ("24:00", None),
            ("9:7", None),
            ("soon", None),
            ("9:41; reboot", Some("0941")),
        ] {
            assert_eq!(clock(time).as_deref(), digits, "{time}");
        }
    }

    #[tokio::test]
    async fn shows_a_status_bar_and_takes_it_back() {
        let (session, adb) = session_with(|_| Reply::ok(""), None, None).await;
        let status = StatusBarOverride {
            time: Some("9:41".into()),
            data_network: Some(DataNetwork::FiveGUwb),
            wifi_bars: Some(3),
            cellular_mode: Some(CellularMode::Active),
            cellular_bars: Some(9),
            battery_level: Some(100),
            battery_state: Some(BatteryState::Charged),
            ..StatusBarOverride::default()
        };
        session
            .set_status_bar_override(Some(&status))
            .await
            .unwrap();
        assert_eq!(
            adb.commands()[1].split(" && ").collect::<Vec<_>>(),
            [
                "settings put global sysui_demo_allowed 1",
                "am broadcast -a com.android.systemui.demo -e command enter",
                "am broadcast -a com.android.systemui.demo -e command notifications -e visible false",
                "am broadcast -a com.android.systemui.demo -e command clock -e hhmm 0941",
                "am broadcast -a com.android.systemui.demo -e command network -e wifi show -e level 4",
                "am broadcast -a com.android.systemui.demo -e command network -e mobile show -e level 4 -e datatype 5g+",
                "am broadcast -a com.android.systemui.demo -e command battery -e level 100 -e plugged false",
            ]
        );
        let nothing = StatusBarOverride::default();
        for status in [None, Some(&nothing)] {
            session.set_status_bar_override(status).await.unwrap();
            assert_eq!(
                adb.commands().last().unwrap(),
                "am broadcast -a com.android.systemui.demo -e command exit"
            );
        }
    }
}
