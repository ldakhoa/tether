use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::time::Duration;

use serde::Deserialize;
use serde_json::{Value, json};
use tether_core::tools::{Tool, call::exact_app_id};
use tether_hub_link::agent::services::ServiceTier;
use tether_hub_link::baseline::report;
use tether_hub_link::device_filter::DeviceFilter;
use tether_hub_link::dial::{Dialer, LONGEST_WAIT_SECONDS};
use tether_hub_link::{HubAddress, agent::build, refusal::Code};
use tokio::signal::unix::{SignalKind, signal};
use tokio_util::sync::CancellationToken;

use super::{Bindings, Flow, format::Action, replay};
use crate::{
    devices::Row, fleet_mcp::devices::valid_session, fresh, http_client::HttpClient,
    problem::Problem, spec::Parsed,
};

pub(super) struct Build {
    pub id: i64,
    pub bundle: String,
    pub install: bool,
    pub upload: String,
    platform: String,
}

impl Build {
    fn fetch(
        client: &HttpClient,
        hub: &HubAddress,
        id: i64,
        install: bool,
    ) -> Result<Self, Problem> {
        let bytes = client
            .get_hub(
                &format!("/api/v1/builds/{id}"),
                "application/json",
                1024 * 1024,
            )
            .map_err(|error| {
                let message = format!("cannot verify build {id}: {error}");
                error.with_message(message)
            })?;
        let entry: Value = serde_json::from_slice(&bytes).map_err(|_| "invalid build metadata")?;
        let bundle = entry["bundle_id"]
            .as_str()
            .filter(|value| exact_app_id(value))
            .ok_or("cannot verify the build's app ID")?;
        let platform = entry["platform"]
            .as_str()
            .filter(|value| matches!(*value, "ios" | "android"))
            .ok_or("unknown build platform")?;
        if entry["id"] != id
            || !entry["bytes"]
                .as_u64()
                .is_some_and(|size| (1..=build::LIMIT).contains(&size))
        {
            return Err("expected the selected build, no larger than 500 MiB".into());
        }
        match entry.get("status_label") {
            Some(Value::Null) => {}
            Some(Value::String(label))
                if matches!(label.as_str(), "Backlog" | "In Progress" | "Rejected") => {}
            _ => return Err("choose an available build whose review is not Done".into()),
        }
        // Build IDs are local to one hub. Keep the origin out of import reports
        // and use the binary's own version fields, since review labels can change.
        let upload = json!([
            hub.origin(),
            id,
            entry["bytes"],
            entry["uploaded_at"],
            entry["binary"]["version_name"],
            entry["binary"]["build_number"],
        ]);
        Ok(Self {
            id,
            bundle: bundle.into(),
            platform: platform.into(),
            install,
            upload: crate::skill::digest(upload.to_string().as_bytes()),
        })
    }
}

pub(super) struct Selection {
    pub host: String,
    pub alternatives: Vec<Selection>,
    pub row: Row,
    pub revision: Option<String>,
    /// Exact name@version when this run asked for a baseline. Its report can change
    /// independently of the device revision.
    pub baseline: Option<String>,
    /// The longest one start may take on the device's Mac, in seconds.
    pub start_seconds: u64,
    /// Whether a boot of this device can ask for the run's service tier.
    pub chooses_tier: bool,
}

impl Selection {
    /// Stands in while the devices of a selection are being booked.
    fn none() -> Self {
        Self {
            host: String::new(),
            alternatives: Vec::new(),
            row: Row {
                id: String::new(),
                name: String::new(),
                kind: String::new(),
                platform: String::new(),
                os: String::new(),
                state: String::new(),
                reason: None,
            },
            revision: None,
            baseline: None,
            start_seconds: 0,
            chooses_tier: false,
        }
    }
}

/// A booking whose device is reserved for the next 15 seconds.
pub(super) struct Booked {
    pub id: String,
    pub revision: String,
}

pub(super) struct Fleet {
    pub stop: CancellationToken,
    pub dialer: Dialer,
    /// The person was told once that the hub has no use for `--meta`.
    told_ignored: AtomicBool,
    pub token: String,
    pub build: Option<Build>,
    pub parallel: Option<usize>,
    pub admission_timeout: Duration,
    pub queue_seconds: Option<u64>,
    pub service_tier: Option<ServiceTier>,
    /// Use only disposable devices that start from this baseline.
    baseline: Option<String>,
    /// The bookings of a run with `--retention none`; without it devices are claimed directly.
    pub unkept: Option<Unkept>,
    /// Leave out devices that have one service tier only, when another is asked for.
    strict_tier: bool,
    pub live: bool,
    pub requires_ios: bool,
    /// The steps of the flows that need a Mac with `app_control_v1`, named for the person.
    pub app_control: Vec<&'static str>,
    /// Whether a flow takes its device off the network.
    pub network: bool,
    /// `--reset device`: what is asked of the new device each flow after the first runs on.
    pub reset_device: Option<fresh::Asked>,
    client: HttpClient,
    platform: Option<String>,
    constraints: DeviceFilter,
    name: Option<String>,
    local: bool,
    mac: Option<String>,
    session: Option<String>,
    allow_clear: bool,
}

/// How a run with `--retention none` books its devices.
pub(super) struct Unkept {
    /// The longest booking the hub allows, which is what the run asks for.
    pub lease_seconds: u64,
    metadata: serde_json::Map<String, Value>,
}

/// What a run would send to the hub, and `--retention none` rules out.
const SHARES: [&str; 6] = [
    "share-live",
    "share-video",
    "share-screenshots",
    "share-selectors",
    "share-messages",
    "record-hub",
];

impl Unkept {
    fn read(parsed: &Parsed, client: &HttpClient) -> Result<Option<Self>, Problem> {
        if !crate::choosing::keeps_nothing(parsed)? {
            return Ok(None);
        }
        let status = match crate::library::token_status(client) {
            Ok(status) if crate::choosing::names(&status, crate::choosing::KEEPS_NOTHING) => status,
            Err(problem) if !problem.is(Code::HubTooOld) => return Err(problem),
            _ => return Err(crate::choosing::too_old("--retention")),
        };
        Ok(Some(Self {
            lease_seconds: crate::choosing::ceiling(&status).unwrap_or(3600),
            metadata: super::meta(parsed)?,
        }))
    }

    /// A disposable device cannot return with a different revision. Check both
    /// halves of the same candidate, including when recovering a lost reply.
    fn confirmed_choice(
        choices: &[Selection],
        receipt: &Value,
    ) -> Result<(usize, String), Problem> {
        let got = choices
            .iter()
            .position(|one| receipt["sessionId"] == one.row.id.as_str());
        let revision = receipt["revision"].as_str().filter(|it| valid_session(it));
        let (Some(index), Some(revision)) = (got, revision) else {
            return Err(Problem::new(
                Code::HubTooOld,
                "The hub does not say which device the booking got.",
            ));
        };
        let selected = &choices[index];
        // Older receipts omit the starting version. If reported, it must
        // confirm the exact version sent with the grant filters.
        let changed = selected.baseline.as_deref().is_some_and(|wanted| {
            receipt["device"]
                .get("baselineId")
                .is_some_and(|id| id != wanted)
        });
        if selected.revision.as_deref() != Some(revision)
            || receipt["retention"] != tether_hub_link::choice::KEEP_NOTHING
            || changed
        {
            return Err(Problem::new(
                Code::Changed,
                "The reservation does not match the requested device, retention or baseline. No device was attached.",
            ));
        }
        Ok((index, revision.to_owned()))
    }

    /// The options that ask for something the hub would keep or show.
    fn conflict(parsed: &Parsed) -> Option<&'static str> {
        SHARES
            .into_iter()
            .find(|option| parsed.has(option) || parsed.value(option).is_some())
    }
}

/// The apps of `GET /api/v1/launch-defaults` that get variables. `None` for an answer in a
/// form this version does not know.
fn apps_with_variables(bytes: &[u8]) -> Option<Vec<String>> {
    let listed: Value = serde_json::from_slice(bytes).ok()?;
    let mut apps = Vec::new();
    for item in listed["items"].as_array()? {
        if !item["environment"].as_array()?.is_empty() {
            apps.push(item["app"].as_str()?.to_owned());
        }
    }
    Some(apps)
}

pub(super) struct Signals {
    pub(super) stop: CancellationToken,
    _listener: tokio::runtime::Runtime,
    exit: Arc<AtomicI32>,
}

impl Signals {
    pub fn listen(fleet: &Fleet) -> std::io::Result<Self> {
        Self::for_command(fleet.stop.clone())
    }

    pub fn for_command(stop: CancellationToken) -> std::io::Result<Self> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()?;
        let (mut interrupt, mut terminate) = {
            let _guard = runtime.enter();
            (
                signal(SignalKind::interrupt())?,
                signal(SignalKind::terminate())?,
            )
        };
        let exit = Arc::new(AtomicI32::new(0));
        let code = exit.clone();
        let interrupted = stop.clone();
        runtime.spawn(async move {
            loop {
                let received = tokio::select! {
                    Some(()) = interrupt.recv() => 130,
                    Some(()) = terminate.recv() => 143,
                    else => return,
                };
                if code.swap(received, Ordering::SeqCst) != 0 {
                    std::process::exit(received);
                }
                interrupted.cancel();
                diagnostic!("cancelling the run; signal again to exit immediately");
            }
        });
        Ok(Self {
            stop,
            _listener: runtime,
            exit,
        })
    }

    pub fn code(&self) -> Option<i32> {
        let code = self.exit.load(Ordering::SeqCst);
        (code != 0).then_some(code)
    }
}

/// Said when no device matches, and when one does but somebody holds it.
pub(super) const NO_MATCH: &str =
    "no matching fleet device available; check the platform, state and selection";
pub(super) const ALL_BUSY: &str = "no matching fleet device available: every match is busy";
/// Said when devices matched and none of them can start with the tier the run asks for.
pub(super) const NO_TIER: &str = "service_tier_unavailable: no matching fleet device starts with the requested --service-tier; leave the option out or choose another tier (devices explain --service-tier says which devices take it)";

/// Said when every device that matches stays after its hold.
pub(super) const NOT_DISPOSABLE: &str = "no matching fleet device can be reset: --reset device needs disposable simulators or emulators (capability single_use), and every match is one that stays";

fn safe_name(name: &str) -> bool {
    !name.trim().is_empty() && name.len() <= 256 && !name.chars().any(char::is_control)
}

impl Fleet {
    pub fn prepare(
        parsed: &Parsed,
        token: Option<&str>,
        run_token: Option<&str>,
    ) -> Result<Option<Self>, Problem> {
        let mut fields = serde_json::Map::new();
        for (option, field) in [
            (super::KIND, "kind"),
            (super::MODEL, "model"),
            (super::MIN_OS, "minOs"),
            (super::MAX_OS, "maxOs"),
            (super::CAPABILITIES, "capabilities"),
            (super::TAG, "tag"),
            (super::POOL, "pool"),
            (crate::choosing::FORM, "form"),
            (crate::choosing::IMAGE_TAG, "imageTag"),
        ] {
            if let Some(text) = parsed.value(option.long) {
                if parsed.values(option.long).len() != 1 || parsed.value("hub").is_none() {
                    return Err(format!("pass --{} once with --hub", option.long).into());
                }
                fields.insert(field.to_owned(), Value::String(text.into()));
            }
        }
        let constraints = DeviceFilter::for_booking(&fields)?;
        let Some(raw) = parsed.value("hub") else {
            for option in [
                "session",
                "build",
                "no-install",
                "parallel",
                "queue-seconds",
                "admission-timeout",
                "service-tier",
                "keep",
                "except",
                "baseline",
                "retention",
                "strict-tier",
                "reset",
                "platform",
                "no-record",
                "share-video",
                "allow-clear-state",
                super::META.long,
            ] {
                if parsed.has(option) || parsed.value(option).is_some() {
                    return Err(format!("--{option} requires --hub").into());
                }
            }
            return Ok(None);
        };
        if parsed.positionals[0] != "run" {
            return Err("--hub requires flow run".into());
        }
        for option in [
            "hub",
            "device",
            "session",
            "build",
            "parallel",
            "platform",
            "within",
            "timeout",
            "queue-seconds",
            "admission-timeout",
            "service-tier",
            "keep",
            "except",
            "baseline",
            "retention",
            "reset",
        ] {
            if parsed.values(option).len() > 1 {
                return Err(format!("pass --{option} only once with --hub").into());
            }
        }
        if parsed.connection_url.is_some()
            || parsed.has("no-launch")
            || ["auth-token", "socket", "record-hub", "build-id"]
                .iter()
                .any(|name| parsed.value(name).is_some())
        {
            return Err(
                "do not combine --hub with MCP connection options, --record-hub or --build-id"
                    .into(),
            );
        }
        if parsed.value("retention").is_some()
            && let Some(option) = Unkept::conflict(parsed)
        {
            return Err(format!("--{option} keeps or shows something of the device, which --retention none rules out").into());
        }
        let name = parsed.value("device");
        let session = parsed.value("session");
        let parallel = parsed
            .value("parallel")
            .map(|value| {
                value
                    .parse::<usize>()
                    .ok()
                    .filter(|count| (1..=16).contains(count))
                    .ok_or("--parallel needs an integer from 1 to 16")
            })
            .transpose()?;
        if name.is_some() as usize + session.is_some() as usize + parallel.is_some() as usize > 1 {
            return Err("choose only one of --session, --device and --parallel".into());
        }
        if name.is_some_and(|value| !safe_name(value))
            || session.is_some_and(|value| !valid_session(value))
        {
            return Err("use an exact device name or a valid fleet session ID".into());
        }
        let build_id = parsed
            .value("build")
            .map(|value| {
                value
                    .parse::<i64>()
                    .ok()
                    .filter(|id| *id > 0)
                    .ok_or("--build needs a positive integer")
            })
            .transpose()?;
        if parsed.has("no-install") && build_id.is_none() {
            return Err("--no-install requires --build".into());
        }
        let local = !parsed.rest.is_empty();
        let platform = parsed.value("platform");
        if platform.is_some()
            && ((!local && (parallel.is_none() || build_id.is_some()))
                || !matches!(platform, Some("ios" | "android")))
        {
            return Err(if local {
                "use --platform ios or android"
            } else {
                "use --platform ios or android with --parallel and no --build"
            }
            .into());
        }
        if local && parallel.is_some() {
            return Err("--parallel is only available for flow files".into());
        }
        if parallel.is_some() && platform.is_none() && build_id.is_none() {
            return Err("--parallel requires --build or --platform".into());
        }
        if parsed.has("share-video") && (parsed.has("no-record") || run_token.is_none()) {
            return Err("--share-video requires fleet reporting with TETHER_HUB_RUN_TOKEN".into());
        }
        if !parsed.has("no-record") && run_token.is_some() && token == run_token {
            return Err("use separate device control and run reporting tokens".into());
        }
        let admission_timeout = parsed
            .value("admission-timeout")
            .map_or_else(
                || crate::defaults::ADMISSION_SECONDS.to_string(),
                str::to_owned,
            )
            .parse::<f64>()
            .ok()
            .filter(|seconds| *seconds == 0.0 || (0.001..=86_400.0).contains(seconds))
            .map(Duration::from_secs_f64)
            .ok_or("--admission-timeout needs 0 or 0.001 to 86400 seconds")?;
        let metadata = super::meta(parsed)?;
        let reset_device = match parsed.value("reset") {
            None | Some("app") => None,
            Some("device") if local => {
                return Err("--reset device is only available for flow files".into());
            }
            Some("device") if parsed.value("retries").is_some_and(|count| count != "0") => {
                return Err("--reset device cannot be combined with --retries: a retry runs on the device the flow failed on".into());
            }
            Some("device") => {
                // A list of tags can fit discovery but exceed a booking's combined requirements.
                crate::choosing::criteria(parsed, false).map_err(|reason| {
                    format!("--reset device needs filters that fit a booking. {reason}")
                })?;
                Some(fresh::Asked {
                    filters: fields,
                    metadata: metadata.clone(),
                    wait: admission_timeout.min(Duration::from_secs(LONGEST_WAIT_SECONDS)),
                    ..fresh::Asked::default()
                })
            }
            Some(_) => return Err("--reset needs app or device".into()),
        };
        let service_tier = crate::choosing::tier(parsed, "keep", "except")?;
        let mut baseline = parsed.value("baseline").map(str::to_owned);
        if name.is_none() && session.is_none() {
            baseline = crate::choosing::baseline_or_default(baseline)?;
        }
        tether_hub_link::choice::Match {
            baseline: baseline.clone(),
            ..Default::default()
        }
        .read()?;
        let strict_tier = parsed.has("strict-tier");
        if strict_tier
            && !service_tier
                .as_ref()
                .is_some_and(|tier| tier.name() != "stock")
        {
            return Err("--strict-tier requires --service-tier lean or slim".into());
        }
        let queue_seconds = parsed.value("queue-seconds").map(|text| {
            text.parse::<u64>().ok().filter(|n| parallel.is_some() && (1..=LONGEST_WAIT_SECONDS).contains(n) && *n <= admission_timeout.as_secs())
                .ok_or("--queue-seconds requires --parallel and 1 to 3600 seconds within --admission-timeout")
        }).transpose()?;
        let agent = crate::caller::agent(parsed)?;
        let client = HttpClient::hub(raw, "--hub", token)?.with_agent_label(agent.clone());
        // Such a hub names no Mac that takes the list, and does not record a run with one.
        if service_tier.as_ref().is_some_and(ServiceTier::has_except)
            && !crate::choosing::offers(&client, crate::choosing::BY_MATCH)?
        {
            return Err(crate::choosing::too_old("--except"));
        }
        let unkept = Unkept::read(parsed, &client)?;
        let dialer = Dialer::for_fleet(HubAddress::parse(raw).map_err(|error| error.to_string())?)
            .map_err(|error| error.to_string())?
            .with_metadata(&metadata)
            .with_agent_label(agent)
            .for_flow();
        let build = build_id
            .map(|id| Build::fetch(&client, dialer.address(), id, !parsed.has("no-install")))
            .transpose()?;
        if local
            && platform
                .is_some_and(|requested| build.as_ref().is_some_and(|b| b.platform != requested))
        {
            return Err("--platform does not match the build".into());
        }
        Ok(Some(Self {
            constraints,
            local,
            mac: parsed.value("mac").map(str::to_owned),
            stop: CancellationToken::new(),
            dialer,
            told_ignored: AtomicBool::new(false),
            token: token.ok_or("missing device token")?.into(),
            client,
            build,
            parallel,
            admission_timeout,
            queue_seconds,
            service_tier,
            baseline,
            unkept,
            strict_tier,
            platform: platform.map(str::to_owned),
            name: name.map(str::to_owned),
            session: session.map(str::to_owned),
            allow_clear: session.is_some() || parsed.has("allow-clear-state"),
            live: parsed.has("share-live"),
            requires_ios: false,
            app_control: Vec::new(),
            network: false,
            reset_device,
        }))
    }

    /// The same predicates apply to a direct claim, its queued alternatives and a booking.
    pub fn grant_fields(
        &self,
        selected: &Selection,
    ) -> Result<serde_json::Map<String, Value>, &'static str> {
        let mut fields = self.constraints.pinned_fields();
        if let Some(wanted) = self.baseline.as_deref() {
            // One request covers every candidate. Never ask the hub to reinterpret a name
            // after discovery, or send a set of choices without a common exact version.
            let Some(pin) = selected.baseline.as_deref() else {
                return Err(NO_MATCH);
            };
            if !tether_hub_link::baseline::version(pin)
                .is_ok_and(|(name, _)| wanted == name || wanted == pin)
                || selected
                    .alternatives
                    .iter()
                    .any(|other| other.baseline.as_deref() != Some(pin))
            {
                return Err(NO_MATCH);
            }
            fields.insert("baseline".into(), pin.into());
        }
        Ok(fields)
    }

    /// Books one of the devices of `selection`, which becomes the one it got, so that nothing of
    /// it is kept. The hub waits for a busy one as long as `--queue-seconds` says.
    pub fn book_unkept(
        &self,
        unkept: &Unkept,
        selection: &mut Selection,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Booked, Problem> {
        let filters = self.grant_fields(selection)?;
        let mut first = std::mem::replace(selection, Selection::none());
        let others = std::mem::take(&mut first.alternatives);
        let mut choices = vec![first];
        choices.extend(others);
        let asked = self.unkept_booking(unkept, &choices, filters);
        let id = crate::library::booking_id();
        let reserved = asked.and_then(|asked| {
            let receipt = crate::library::reserve(
                &self.client,
                &id,
                Some(asked),
                self.queue_seconds,
                cancelled,
            )?;
            Unkept::confirmed_choice(&choices, &receipt).inspect_err(|_| self.cancel_booking(&id))
        });
        let (index, revision) = match reserved {
            Ok(choice) => choice,
            Err(problem) => {
                *selection = choices.remove(0);
                selection.alternatives = choices;
                return Err(problem);
            }
        };
        *selection = choices.swap_remove(index);
        Ok(Booked { id, revision })
    }

    fn unkept_booking(
        &self,
        unkept: &Unkept,
        choices: &[Selection],
        filters: serde_json::Map<String, Value>,
    ) -> Result<Value, Problem> {
        let devices = choices
            .iter()
            .map(|one| Some(json!({"sessionId": one.row.id, "revision": one.revision.as_deref()?})))
            .collect::<Option<Vec<_>>>()
            .ok_or_else(|| crate::choosing::too_old("--retention"))?;
        let mut asked = json!({
            "candidates": devices,
            "retention": tether_hub_link::choice::KEEP_NOTHING,
            "leaseSeconds": unkept.lease_seconds,
            "waitSeconds": self.queue_seconds.unwrap_or(0),
        });
        if !filters.is_empty() {
            asked["filters"] = Value::Object(filters);
        }
        if !unkept.metadata.is_empty() {
            asked["metadata"] = json!(unkept.metadata);
        }
        Ok(asked)
    }

    /// Lets go of a booking that was not attached. One that was ends with its connection.
    pub fn cancel_booking(&self, id: &str) {
        let _ = crate::library::booking(&self.client, "cancel", id, Value::Null);
    }

    /// After a claim: says once in a run that the hub has no use for the metadata.
    pub fn note_metadata(&self) {
        if self.dialer.metadata_ignored() && !self.told_ignored.swap(true, Ordering::Relaxed) {
            diagnostic!("{}", tether_hub_link::metadata::IGNORED_NOTE);
        }
    }

    pub fn bundle(&self) -> Option<&str> {
        self.build.as_ref().map(|build| build.bundle.as_str())
    }

    pub fn build_platform(&self) -> Option<&str> {
        self.build.as_ref().map(|build| build.platform.as_str())
    }

    pub fn skip(&self, index: usize, flow: &Flow) -> bool {
        let Some(build) = &self.build else {
            return false;
        };
        let other_launch = flow.steps.iter().any(|step| {
            matches!(&step.action,
            Action::Call { tool:Tool::LaunchApp, args, .. } if args["bundle_id"] != build.bundle)
        });
        if !flow.matches_app(&build.bundle) || other_launch {
            diagnostic!(
                "skipped flow {}: app does not match build {}",
                index + 1,
                build.id
            );
            return true;
        }
        false
    }

    pub fn validate(&mut self, flow: &Flow, secrets: &Bindings) -> Result<(), String> {
        if flow.has_launch_variables() {
            if self.platform.as_deref() == Some("android")
                || self
                    .build
                    .as_ref()
                    .is_some_and(|build| build.platform != "ios")
            {
                return Err("Launch variables require an iOS simulator. No steps ran.".into());
            }
            self.platform = Some("ios".into());
            self.requires_ios = true;
        }
        for step in flow.app_control_steps() {
            if !self.app_control.contains(&step) {
                self.app_control.push(step);
            }
        }
        self.network |= flow.has_network_steps();
        if flow.clear_targets().next().is_some() {
            if !self.allow_clear {
                return Err("fleet clear_state requires --session or --allow-clear-state".into());
            }
            if self.build.as_ref().is_some_and(|b| !b.install) {
                return Err("A clean run of a library build needs a verified installation. Remove --no-install or choose an app without --build.".into());
            }
        }
        replay::validate_fleet(flow, secrets)
    }

    /// Whether a launch of these flows gets variables from the hub's launch defaults, whose
    /// values may show on the screen. An older hub has none; one that cannot be asked may.
    pub fn gets_hub_variables(&self, flows: &[Flow]) -> bool {
        let launched: HashSet<&str> = flows
            .iter()
            .filter(|flow| !flow.skip)
            .flat_map(Flow::launched_apps)
            .collect();
        if launched.is_empty() || self.platform.as_deref() == Some("android") {
            return false;
        }
        match self
            .client
            .get_hub("/api/v1/launch-defaults", "application/json", 256 * 1024)
        {
            Ok(bytes) => apps_with_variables(&bytes)
                .is_none_or(|apps| apps.iter().any(|app| launched.contains(app.as_str()))),
            Err(problem) => problem.status != Some(404),
        }
    }

    pub fn devices(&self, count: usize) -> Result<Vec<Selection>, Problem> {
        if self.stop.is_cancelled() {
            return Err("Fleet run cancelled.".into());
        }
        let bytes = self
            .client
            .get_hub("/api/v1/devices", "application/json", 4 * 1024 * 1024)
            .map_err(|error| {
                let message = format!("cannot list fleet devices: {error}");
                error.with_message(message)
            })?;
        self.select_devices(&bytes, count, &HashSet::new(), false, None)
    }

    pub async fn refresh(
        &self,
        count: usize,
        excluded: &HashSet<String>,
    ) -> Result<Vec<Selection>, Problem> {
        self.refresh_candidates(count, excluded, false, None).await
    }

    pub async fn refresh_candidates(
        &self,
        count: usize,
        excluded: &HashSet<String>,
        idle_only: bool,
        pinned_baseline: Option<&str>,
    ) -> Result<Vec<Selection>, Problem> {
        let bytes = self
            .client
            .get_hub_async("/api/v1/devices", "application/json", 4 * 1024 * 1024)
            .await?;
        self.select_devices(&bytes, count, excluded, idle_only, pinned_baseline)
    }

    /// Whether `entry` can start with the run's `--service-tier` at all. An Android emulator can
    /// when its Mac says which tiers it takes; every other one runs as it is.
    fn chooses_tier(&self, entry: &Device) -> bool {
        self.service_tier.as_ref().is_some_and(|tier| {
            (entry.kind == "simulator" || entry.service_tiers.is_some())
                && tier.fits(
                    &entry.kind,
                    &entry.platform,
                    entry.os_version.as_deref().unwrap_or_default(),
                )
        })
    }

    /// Whether `entry` can be used for a run with `--service-tier`: its Mac starts that tier, or
    /// it has one tier only and the run accepts that (no `--strict-tier`).
    fn takes_tier(&self, entry: &Device) -> bool {
        let Some(tier) = &self.service_tier else {
            return true;
        };
        if !self.chooses_tier(entry) {
            return !self.strict_tier;
        }
        entry
            .service_tiers
            .as_ref()
            .is_none_or(|accepted| accepted.iter().any(|name| name == tier.name()))
            && (!tier.has_except() || entry.service_except)
    }

    /// Whether the device is of the kind the run asks for, whoever has it now.
    fn suits(&self, entry: &Device, platform: Option<&str>) -> bool {
        let family = match (entry.kind.as_str(), entry.platform.as_str()) {
            ("simulator", "iOS" | "iPadOS") => "ios",
            ("emulator", "android" | "Android") => "android",
            _ => return false,
        };
        platform.is_none_or(|expected| expected == family)
            && matches!(entry.state.as_str(), "booted" | "shutdown")
            && self.constraints.matches_statement(&json!({
                "tags": entry.tags, "pools": entry.pools,
                "traits": entry.traits, "declared": entry.declared,
                "workerImage": entry.worker_image,
            }))
            && self
                .baseline
                .as_deref()
                .is_none_or(|wanted| report::answers(&entry.baseline, wanted))
            && (self.unkept.is_none() || entry.leaves_nothing())
            && self.constraints.matches_metadata(
                Some(&entry.platform),
                Some(&entry.kind),
                entry.model.as_deref(),
                entry.traits["modelKey"].as_str(),
                entry.os_version.as_deref(),
                &entry.capabilities,
            )
    }

    fn select_devices(
        &self,
        bytes: &[u8],
        count: usize,
        excluded: &HashSet<String>,
        idle_only: bool,
        pinned_baseline: Option<&str>,
    ) -> Result<Vec<Selection>, Problem> {
        let listing: Listing =
            serde_json::from_slice(bytes).map_err(|_| "invalid fleet device list")?;
        let platform = self
            .build
            .as_ref()
            .map(|build| build.platform.as_str())
            .or(self.platform.as_deref());
        let mut ids = HashSet::new();
        let mut candidates = Vec::new();
        let mut named = false;
        // Devices left out only because their Mac or system does not take the service tier.
        let mut other_tier = false;
        // Devices left out only because they stay after a hold, when each flow needs a new one.
        let mut kept = false;
        for entry in listing.items {
            if !valid_session(&entry.session_id)
                || entry
                    .revision
                    .as_deref()
                    .is_some_and(|value| !valid_session(value))
                || !ids.insert(entry.session_id.clone())
                || !safe_name(&entry.name)
                || !safe_name(&entry.display_name)
            {
                return Err("invalid or duplicate fleet device identity".into());
            }
            if excluded.contains(&entry.session_id) {
                continue;
            }
            if self.local && self.mac.as_ref().is_some_and(|mac| entry.host != *mac) {
                continue;
            }
            if let Some(name) = &self.name {
                if name != &entry.name && name != &entry.display_name {
                    continue;
                }
                if named {
                    return Err("ambiguous fleet device name; use --session".into());
                }
                named = true;
            } else if let Some(session) = &self.session {
                if session != &entry.session_id {
                    continue;
                }
            } else if entry.hidden
                || (self.parallel.is_none()
                    && !(self.local && platform.is_some())
                    && entry.state != "booted")
            {
                continue;
            }
            // Resolve pins and duplicate names against the full inventory first.
            // A filter may reject a pin but must never redirect it to another target.
            if (self.queue_seconds.is_some()
                || self.unkept.is_some()
                || self.baseline.is_some()
                || self.reset_device.is_some()
                || self.constraints.requires_revision())
                && entry.revision.is_none()
            {
                continue;
            }
            if !self.suits(&entry, platform)
                || pinned_baseline.is_some_and(|id| !report::answers(&entry.baseline, id))
            {
                continue;
            }
            if self.reset_device.is_some()
                && !entry
                    .capabilities
                    .iter()
                    .any(|name| name == fresh::DISPOSABLE)
            {
                kept = true;
                continue;
            }
            if !self.takes_tier(&entry) {
                other_tier = true;
                continue;
            }
            candidates.push(entry);
        }
        // Resolve a name only after all the run's requirements, including the
        // local Mac and service tier. A busy offer still counts. Never fall
        // back to an older version or change an existing pin on a refresh.
        if self.name.is_none()
            && self.session.is_none()
            && pinned_baseline.is_none()
            && let Some(wanted) = &self.baseline
        {
            report::keep_newest(&mut candidates, wanted, |entry| &entry.baseline);
        }
        let mut taken = false;
        candidates.retain(|entry| {
            let busy = (idle_only && (entry.busy || entry.host_over_limit))
                || (self.queue_seconds.is_none()
                    && (self.parallel.is_some() || self.local)
                    && entry.busy);
            taken |= busy;
            !busy
        });
        if candidates.is_empty() {
            if self.queue_seconds.is_some() {
                return Ok(Vec::new());
            }
            return Err(if taken {
                Problem::new(Code::DeviceBusy, ALL_BUSY)
            } else if other_tier {
                Problem::new(Code::ServiceTierUnavailable, NO_TIER)
            } else if kept {
                Problem::new(Code::Requirements, NOT_DISPOSABLE)
            } else {
                Problem::new(Code::NoSuchDevice, NO_MATCH)
            });
        }
        if self.local && self.session.is_none() && self.name.is_none() && platform.is_some() {
            if candidates
                .iter()
                .any(|entry| entry.host != candidates[0].host)
            {
                return Err("choose the local Mac with --mac or use --session".into());
            }
            candidates.sort_by_key(|entry| entry.state != "booted");
            candidates.truncate(1);
        }
        if let Some(limit) = self.parallel {
            // Queued workers receive disjoint candidate sets. Immediate
            // workers share the remaining candidates after contention.
            let width = if self.queue_seconds.is_some() { 4 } else { 2 };
            rank_parallel(&mut candidates, width * limit.min(count));
        } else if candidates.len() != 1 {
            return Err("multiple matching fleet devices; use --session or --device".into());
        } else if candidates[0].busy {
            return Err(Problem::new(
                Code::DeviceBusy,
                "the fleet device is busy; wait for it to be released",
            ));
        }
        Ok(candidates
            .into_iter()
            .map(|entry| self.selection(entry))
            .collect())
    }

    fn selection(&self, entry: Device) -> Selection {
        Selection {
            chooses_tier: self.chooses_tier(&entry),
            baseline: self.baseline.as_ref().and_then(|_| {
                serde_json::from_value::<report::Summary>(entry.baseline)
                    .ok()
                    .map(|summary| summary.id())
            }),
            host: entry.host,
            alternatives: Vec::new(),
            revision: entry.revision,
            start_seconds: entry
                .start_seconds
                .unwrap_or(tether_hub_link::capacity::START_SECONDS),
            row: Row {
                id: entry.session_id,
                name: entry.display_name,
                kind: entry.kind,
                platform: if entry.platform == "Android" {
                    "android".into()
                } else {
                    entry.platform
                },
                os: entry.os_version.unwrap_or_default(),
                state: entry.state,
                reason: None,
            },
        }
    }

    fn replacement_request(&self, held: &Selection) -> Result<fresh::Asked, Problem> {
        let mut asked = fresh::Asked {
            held_revision: held.revision.clone(),
            tier: (self.service_tier.clone()).filter(|_| held.chooses_tier),
            keep_nothing: self.unkept.is_some(),
            ..self.reset_device.clone().unwrap_or_default()
        };
        // Discovery already selected one version, even for an unversioned name.
        // Do not resolve it again while waiting for the next device.
        asked.filters.extend(self.grant_fields(held)?);
        Ok(asked)
    }

    /// Books another disposable device like `held` for the next flow: the booking to attach, and
    /// the device. `held` stays as it is.
    pub fn fresh(&self, held: &Selection) -> Result<(String, Selection), Problem> {
        let asked = self.replacement_request(held)?;
        let fresh = fresh::reserve(&self.client, &held.row.id, &asked, &self.stop)?;
        match serde_json::from_value::<Device>(fresh.row) {
            Ok(entry) if safe_name(&entry.name) && safe_name(&entry.display_name) => {
                let mut selection = self.selection(entry);
                selection.revision = Some(fresh.revision);
                Ok((fresh.booking, selection))
            }
            _ => {
                self.drop_fresh(&fresh.booking);
                Err("invalid fleet device identity".into())
            }
        }
    }

    /// Lets go of a booking of [`Self::fresh`] that was not attached.
    pub fn drop_fresh(&self, booking: &str) {
        fresh::cancel_booking(&self.client, booking);
    }
}

#[derive(Deserialize)]
struct Listing {
    items: Vec<Device>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Device {
    #[serde(default)]
    host: String,
    #[serde(default)]
    host_load: Option<String>,
    #[serde(default)]
    host_starting: bool,
    #[serde(default)]
    host_over_limit: bool,
    session_id: String,
    revision: Option<String>,
    name: String,
    display_name: String,
    kind: String,
    platform: String,
    os_version: Option<String>,
    model: Option<String>,
    /// What the Mac measured of the device; none from a Mac or a hub from before.
    #[serde(default)]
    traits: Value,
    /// The operator's declarations can supplement or contradict a reported form.
    #[serde(default)]
    declared: Value,
    #[serde(default)]
    worker_image: Value,
    #[serde(default)]
    capabilities: Vec<Value>,
    /// The tags the device has from its Mac and from the hub; none from a hub from before.
    #[serde(default)]
    tags: Vec<Value>,
    /// The groups the operator put the Mac in; none from a hub from before.
    #[serde(default)]
    pools: Vec<Value>,
    /// What a disposable device starts from.
    #[serde(default)]
    baseline: Value,
    /// Whether its Mac keeps nothing of a hold when asked.
    #[serde(default)]
    keeps_nothing: bool,
    /// Whether the Mac turns off single services beside a tier's own.
    #[serde(default)]
    service_except: bool,
    /// The service tiers the Mac takes; absent when it takes all, or does not say.
    service_tiers: Option<Vec<Value>>,
    /// Absent at the usual time.
    start_seconds: Option<u64>,
    state: String,
    busy: bool,
    hidden: bool,
}

impl Device {
    /// Whether a booking with retention `none` can have it.
    fn leaves_nothing(&self) -> bool {
        self.keeps_nothing && self.traits["retention"] == "discarded"
    }
}

// Only for unpinned parallel flows. Keep discovery order on ties. A Mac
// still has final authority when a snapshot goes stale during connection.
fn rank_parallel(devices: &mut Vec<Device>, limit: usize) {
    let mut assigned = std::collections::HashMap::<String, usize>::new();
    let count = limit.min(devices.len());
    for i in 0..count {
        let Some((offset, chosen)) = devices[i..].iter().enumerate().min_by_key(|(_, row)| {
            let cold = row.state != "booted";
            let pressure = match row.host_load.as_deref() {
                Some("calm") => 0,
                Some("busy") => 2,
                Some("overloaded") => 3,
                _ => 1,
            };
            (
                row.busy,
                row.host_over_limit,
                cold && row.host_starting,
                pressure == 3,
                cold,
                assigned.get(&row.host).copied().unwrap_or_default(),
                pressure,
            )
        }) else {
            break;
        };
        *assigned.entry(chosen.host.clone()).or_default() += 1;
        devices[i..=i + offset].rotate_right(1);
    }
    devices.truncate(count);
}

pub(super) fn group_queued(devices: &mut Vec<Selection>, workers: usize) {
    // Fix the ranked primaries. Plan only the alternatives (at most three
    // per worker) so each list can still be emitted in discovery rank order.
    let remaining = devices.split_off(workers);
    let mut slots = Vec::with_capacity(remaining.len());
    for (index, candidate) in remaining.iter().enumerate() {
        let start = index % workers;
        let order = || (start..workers).chain(0..start);
        let count = |slot: usize, host: &str| {
            usize::from(devices[slot].host == host)
                + (0..index)
                    .filter(|&k| slots[k] == slot && remaining[k].host == host)
                    .count()
        };
        let shortest = order()
            .min_by_key(|&i| {
                let size = slots.iter().filter(|&&slot| slot == i).count();
                (size, count(i, &candidate.host))
            })
            .expect("an alternative requires a primary");

        // A B C B would put both B tickets on the second worker. If a longer
        // list has fewer B tickets, move its lowest-ranked surplus alternative
        // to the shorter list and give it B instead. Never move a primary.
        let copies = count(shortest, &candidate.host);
        let slot = if copies > 0
            && let Some(other) = order().find(|&i| count(i, &candidate.host) < copies)
            && let Some(k) = (0..index).rev().find(|&k| {
                let host = &remaining[k].host;
                slots[k] == other && count(other, host) > count(shortest, host)
            }) {
            slots[k] = shortest;
            other
        } else {
            shortest
        };
        slots.push(slot);
    }
    for (slot, candidate) in slots.into_iter().zip(remaining) {
        devices[slot].alternatives.push(candidate);
    }
}

#[cfg(test)]
mod scheduling_tests {
    use super::*;
    use serde_json::json;

    fn candidate(host: &str, state: &str) -> Device {
        serde_json::from_value(json!({
            "host": host, "name":"phone", "displayName":"phone", "sessionId":"opaque",
            "kind":"simulator", "platform":"iOS", "state":state, "busy":false, "hidden":false
        }))
        .unwrap()
    }

    #[test]
    fn respects_load_and_spreads_warm_jobs_without_reordering_ties() {
        let mut a = candidate("a", "booted");
        a.host_load = Some("calm".into());
        let mut b = candidate("b", "booted");
        b.host_load = Some("busy".into());
        let mut blocked = candidate("c", "booted");
        blocked.host_over_limit = true;
        let mut rows = vec![
            blocked,
            b,
            a,
            candidate("a", "booted"),
            candidate("d", "shutdown"),
        ];
        rank_parallel(&mut rows, 3);
        assert_eq!(
            rows.iter().map(|r| r.host.as_str()).collect::<Vec<_>>(),
            ["a", "b", "a"]
        );
    }

    #[test]
    fn prefers_available_cold_host_to_overload_and_another_start() {
        let mut busy = candidate("a", "booted");
        busy.host_load = Some("overloaded".into());
        let mut starting = candidate("b", "shutdown");
        starting.host_starting = true;
        let mut rows = vec![
            busy,
            starting,
            candidate("c", "shutdown"),
            candidate("d", "shutdown"),
        ];
        rank_parallel(&mut rows, 1);
        assert_eq!(rows[0].host, "c");
        rank_parallel(&mut rows, 0);
        assert!(rows.is_empty());
    }

    fn prepared(extra: &[&str]) -> Result<Fleet, String> {
        use crate::{flow, spec};
        let args: Vec<String> = ["run", "--hub", "http://127.0.0.1:9000", "--parallel", "4"]
            .iter()
            .chain(extra)
            .map(|word| (*word).to_owned())
            .collect();
        let options = flow::OPTIONS.iter().collect::<Vec<_>>();
        let parsed = spec::parse(&args, &options).unwrap();
        let fleet = Fleet::prepare(&parsed, Some("test-device"), None)?;
        Ok(fleet.unwrap())
    }

    /// The names chosen from a Mac that takes every tier, one that takes some, an emulator and a
    /// simulator too old for tiers.
    fn chosen(extra: &[&str]) -> Result<Vec<String>, String> {
        chosen_by(prepared(extra)?)
    }

    fn chosen_by(fleet: Fleet) -> Result<Vec<String>, String> {
        let rows: Vec<_> = [
            (
                "open",
                "iOS",
                "simulator",
                "26.0",
                json!({"tags":["ci"],"pools":["mobile"],"baseline":{"name":"signed-in",
                    "version":3,"kind":"image","platform":"ios","digest":"0".repeat(64)}}),
            ),
            (
                "some",
                "iOS",
                "simulator",
                "26.0",
                json!({"tags":["ci","gpu"],"serviceTiers":["stock","lean"],"serviceExcept":true,
                    "model":"iPhone 17 Pro","traits":{"modelKey":"apple/iphone-17-pro"}}),
            ),
            ("old", "iOS", "simulator", "18.4", json!({})),
            ("pixel", "Android", "emulator", "35.0", json!({})),
            (
                "worker",
                "Android",
                "emulator",
                "15",
                json!({"tags":["droid"],"serviceTiers":["stock","slim"]}),
            ),
        ]
        .into_iter()
        .enumerate()
        .map(|(i, (name, platform, kind, version, said))| {
            let mut row = json!({
                "sessionId":format!("{i:043}"), "revision":format!("{i:043}"),
                "host":name, "busy":false, "hidden":false, "name":name, "displayName":name,
                "platform":platform, "kind":kind, "osVersion":version, "state":"booted"
            });
            row.as_object_mut()
                .unwrap()
                .extend(said.as_object().unwrap().clone());
            row
        })
        .collect();
        let bytes = serde_json::to_vec(&json!({"items":rows})).unwrap();
        let mut names: Vec<_> = fleet
            .select_devices(&bytes, 4, &HashSet::new(), false, None)?
            .into_iter()
            .map(|selection| selection.row.name)
            .collect();
        names.sort();
        Ok(names)
    }

    #[test]
    fn runner_filters_reject_an_oversized_replacement_request_before_the_first_file() {
        // A list can fit discovery but be too long when the booking expands every tag.
        let tags = (0..15)
            .map(|i| format!("tag{i:028}"))
            .collect::<Vec<_>>()
            .join(",");
        assert!(prepared(&["--platform", "ios", "--tag", &tags]).is_ok());
        let error = prepared(&["--platform", "ios", "--tag", &tags, "--reset", "device"])
            .err()
            .expect("the reset would lose a requirement");
        assert!(error.contains("--reset device"), "{error}");
        assert!(prepared(&["--platform", "ios", "--tag", "fast,ci", "--reset", "device"]).is_ok());
    }

    #[test]
    fn runner_filters_check_both_the_form_and_the_android_image_tag() {
        let mut fleet = prepared(&["--platform", "android"]).unwrap();
        let query = json!({"form": "tablet", "imageTag": "google_apis"});
        fleet.constraints = DeviceFilter::parse(query.as_object().unwrap()).unwrap();
        let mut row = json!({
            "sessionId":"A".repeat(43), "revision":"a".repeat(43), "name":"tablet",
            "displayName":"Test Tablet", "platform":"Android", "kind":"emulator",
            "state":"booted", "busy":false, "hidden":false, "traits":{"form":"tablet"},
            "workerImage":"android-36.google_apis.arm64-v8a",
        });
        let choose = |row: &Value| {
            let list = serde_json::to_vec(&json!({"items":[row]})).unwrap();
            fleet.select_devices(&list, 1, &HashSet::new(), false, None)
        };
        assert_eq!(choose(&row).unwrap()[0].row.name, "Test Tablet");
        row["declared"] = json!({"form":"phone"});
        assert!(choose(&row).is_err());
        row["traits"] = Value::Null;
        row["declared"] = json!({"form":"tablet"});
        assert!(choose(&row).is_ok());
        row["workerImage"] = json!("android-36.google_apis_playstore.arm64-v8a");
        assert!(choose(&row).is_err());
        row["workerImage"] = Value::Null;
        assert!(choose(&row).is_err());
    }

    #[test]
    fn a_run_leaves_out_macs_that_do_not_take_its_tier() {
        let ios = ["--platform", "ios"];
        let with = |more: &[&str]| chosen(&[&ios[..], more].concat());
        assert_eq!(with(&[]).unwrap(), ["old", "open", "some"]);
        assert_eq!(
            with(&["--service-tier", "lean"]).unwrap(),
            ["old", "open", "some"]
        );
        // The simulator too old for tiers runs with its only one, unless that is not wanted.
        assert_eq!(with(&["--service-tier", "slim"]).unwrap(), ["old", "open"]);
        assert_eq!(
            with(&["--service-tier", "slim", "--strict-tier"]).unwrap(),
            ["open"]
        );
        let android = ["--platform", "android", "--service-tier", "slim"];
        assert_eq!(chosen(&android).unwrap(), ["pixel", "worker"]);
        // An emulator has a tier only where its Mac says so.
        let strict = |tier| {
            chosen(&[
                "--platform",
                "android",
                "--strict-tier",
                "--service-tier",
                tier,
            ])
        };
        assert_eq!(strict("slim").unwrap(), ["worker"]);
        let refused = strict("lean").unwrap_err();
        assert!(
            refused.starts_with("service_tier_unavailable:"),
            "{refused}"
        );
        for wrong in [
            vec!["--strict-tier"],
            vec!["--strict-tier", "--service-tier", "stock"],
        ] {
            assert!(with(&wrong).unwrap_err().contains("--strict-tier"));
        }
    }

    #[test]
    fn a_run_uses_only_devices_of_its_pool_and_its_baseline() {
        let with = |option: &str, value: &str| chosen(&["--platform", "ios", option, value]);
        assert_eq!(with("--pool", "mobile").unwrap(), ["open"]);
        assert!(with("--pool", "nightly").is_err());
        assert_eq!(with("--baseline", "signed-in").unwrap(), ["open"]);
        assert_eq!(with("--baseline", "signed-in@3").unwrap(), ["open"]);
        assert!(with("--baseline", "signed-in@2").is_err());
        assert!(with("--baseline", "../x").is_err());
    }

    #[test]
    fn runner_filters_keep_the_resolved_baseline_when_resetting_the_device() {
        let fleet = prepared(&[
            "--platform",
            "ios",
            "--reset",
            "device",
            "--baseline",
            "shop",
            "--pool",
            "mobile",
        ])
        .unwrap();
        let mut held = Selection::none();
        assert!(fleet.replacement_request(&held).is_err());
        held.baseline = Some("shop@3".into());
        let asked = fleet.replacement_request(&held).unwrap();
        assert_eq!(asked.filters["baseline"], "shop@3");
        assert_eq!(asked.filters["pool"], "mobile");
        held.baseline = Some("other@3".into());
        assert!(fleet.replacement_request(&held).is_err());
    }

    #[test]
    fn grant_baseline_skips_another_mac_an_unsupported_tier_and_an_unversioned_offer() {
        let mut fleet = prepared(&[
            "--platform",
            "ios",
            "--baseline",
            "shop",
            "--service-tier",
            "lean",
            "--strict-tier",
        ])
        .unwrap();
        // A local command can select its own Mac without naming a simulator.
        fleet.parallel = None;
        fleet.local = true;
        fleet.mac = Some("local".into());
        let row = |version| {
            json!({
                "sessionId":format!("{version:043}"), "revision":format!("{version:043}"),
                "host":"local", "busy":false, "hidden":false, "name":"phone", "displayName":"phone",
                "platform":"iOS", "kind":"simulator", "osVersion":"26.0", "state":"booted",
                "baseline":{"name":"shop","version":version,"kind":"image",
                    "platform":"ios","digest":"0".repeat(64)}
            })
        };
        for (change, expected) in [
            (json!({}), Some("shop@4")),
            (json!({"host":"another"}), Some("shop@3")),
            (json!({"serviceTiers":["stock"]}), Some("shop@3")),
            (json!({"revision":null}), Some("shop@3")),
            (json!({"busy":true}), None),
        ] {
            let mut newer = row(4);
            newer
                .as_object_mut()
                .unwrap()
                .extend(change.as_object().unwrap().clone());
            let bytes = serde_json::to_vec(&json!({"items":[row(3),newer]})).unwrap();
            let result = fleet.select_devices(&bytes, 1, &HashSet::new(), false, None);
            if let Some(id) = expected {
                let selected = result.unwrap();
                assert_eq!(selected[0].baseline.as_deref(), Some(id), "{change}");
            } else {
                assert!(matches!(result, Err(problem) if problem.is(Code::DeviceBusy)));
            }
        }
    }

    #[test]
    fn a_baselines_name_means_its_newest_version_also_when_that_one_is_taken() {
        let list = |newest_busy: bool| {
            let rows: Vec<_> = [
                ("old", 2, false),
                ("new", 10, newest_busy),
                ("newer", 11, false),
            ]
            .into_iter()
            .enumerate()
            .map(|(i, (name, version, busy))| {
                // The third runs another system, so the run cannot mean its version.
                let platform = if name == "newer" { "Android" } else { "iOS" };
                let kind = if name == "newer" {
                    "emulator"
                } else {
                    "simulator"
                };
                json!({
                    "sessionId":format!("{i:043}"), "revision":format!("{i:043}"),
                    "host":name, "busy":busy, "hidden":false, "name":name,
                    "displayName":name, "platform":platform, "kind":kind, "state":"booted",
                    "baseline":{"name":"shop","version":version,"kind":"image",
                        "platform":"ios","digest":"0".repeat(64)}
                })
            })
            .collect();
            serde_json::to_vec(&json!({"items":rows})).unwrap()
        };
        let choose = |wanted: &str, busy: bool| {
            let fleet = prepared(&["--platform", "ios", "--baseline", wanted]).unwrap();
            fleet
                .select_devices(&list(busy), 4, &HashSet::new(), false, None)
                .map(|chosen| {
                    let names = chosen.into_iter().map(|one| one.row.name);
                    names.collect::<Vec<_>>()
                })
        };
        assert_eq!(choose("shop", false).unwrap(), ["new"]);
        assert_eq!(choose("shop@2", false).unwrap(), ["old"]);
        // The older one is free, but it is not what the name means.
        let refused = choose("shop", true).unwrap_err();
        assert!(refused.is(Code::DeviceBusy), "{refused}");
    }

    #[test]
    fn a_run_that_turns_off_single_services_leaves_out_macs_that_cannot() {
        let mut fleet = prepared(&[
            "--platform",
            "ios",
            "--strict-tier",
            "--service-tier",
            "lean",
        ])
        .unwrap();
        fleet.service_tier = Some(ServiceTier::without("lean", vec!["push".into()]).unwrap());
        assert_eq!(chosen_by(fleet).unwrap(), ["some"]);
    }

    #[test]
    fn a_run_uses_only_devices_with_all_its_tags() {
        let with = |tags: &str| chosen(&["--platform", "ios", "--tag", tags]);
        assert_eq!(with("ci").unwrap(), ["open", "some"]);
        assert_eq!(with("gpu,ci").unwrap(), ["some"]);
        // Another reason than the tier: nothing carries the tag.
        assert!(with("nightly").unwrap_err().starts_with("no matching"));
        assert!(with("Not a tag").is_err());
    }

    #[test]
    fn a_run_carries_only_the_measured_model_key_to_grant() {
        let pin = |model: &str| {
            prepared(&["--platform", "ios", "--model", model])
                .unwrap()
                .grant_fields(&Selection::none())
                .unwrap()
        };
        assert!(pin("iPhone 17 Pro").is_empty());
        assert_eq!(
            json!(pin("apple/iphone-17-pro")),
            json!({"model":"apple/iphone-17-pro"})
        );
    }

    #[test]
    fn a_run_names_a_model_by_its_label_or_its_key() {
        let with = |model: &str| chosen(&["--platform", "ios", "--model", model]);
        assert_eq!(with("iPhone 17 Pro").unwrap(), ["some"]);
        assert_eq!(with("apple/iphone-17-pro").unwrap(), ["some"]);
        for other in ["iphone 17 pro", "iphone-17-pro", "apple/iphone-17"] {
            assert!(with(other).unwrap_err().starts_with("no matching"));
        }
    }

    // Use the actual two-second queue configuration: no refresh round is
    // available to recover a stranded candidate before this wait expires.
    fn queued(workers: usize, hosts: &[&str], over_limit: &str) -> Vec<Vec<String>> {
        use crate::{flow, spec};
        let args = [
            "run".into(),
            "--hub".into(),
            "http://127.0.0.1:9000".into(),
            "--parallel".into(),
            workers.to_string(),
            "--platform".into(),
            "ios".into(),
            "--queue-seconds".into(),
            "2".into(),
        ];
        let options = flow::OPTIONS.iter().collect::<Vec<_>>();
        let parsed = spec::parse(&args, &options).unwrap();
        let fleet = Fleet::prepare(&parsed, Some("test-device"), None)
            .unwrap()
            .unwrap();
        let rows: Vec<_> = hosts
            .iter()
            .enumerate()
            .map(|(i, &host)| {
                json!({
                    "sessionId":format!("{i:043}"), "revision":format!("{i:043}"),
                    "host":host, "hostOverLimit":host == over_limit, "busy":true, "hidden":false,
                    "name":"phone", "displayName":format!("{host}{i}"),
                    "platform":"iOS", "kind":"simulator", "state":"booted"
                })
            })
            .collect();
        let bytes = serde_json::to_vec(&json!({"items":rows})).unwrap();
        let mut ranked = fleet
            .select_devices(&bytes, workers, &HashSet::new(), false, None)
            .unwrap();
        let active = workers.min(ranked.len());
        group_queued(&mut ranked, active);
        ranked
            .iter()
            .map(|primary| {
                std::iter::once(primary)
                    .chain(&primary.alternatives)
                    .map(|selection| selection.row.name.clone())
                    .collect()
            })
            .collect()
    }

    #[test]
    fn queued_workers_can_both_use_supply_released_on_either_mac() {
        // When only B releases two slots, each worker needs a different
        // B ticket. Likewise if only A releases. Keep the ranked primaries.
        let groups = queued(2, &["a", "a", "b", "b"], "");
        assert_eq!(groups, [["a0", "b3"], ["b2", "a1"]]);
        let three = queued(3, &["a", "b", "c", "a", "b", "c", "a", "b", "c"], "");
        assert_eq!(
            three,
            [["a0", "c5", "b7"], ["b1", "a3", "c8"], ["c2", "b4", "a6"]]
        );
    }

    #[test]
    fn queued_workers_share_the_only_mac_with_two_devices() {
        // Ranking yields A B C B. Giving C to the first worker by default
        // strands both B tickets on the second worker if only B releases.
        assert_eq!(
            queued(2, &["a", "b", "b", "c"], ""),
            [["a0", "b2"], ["b1", "c3"]]
        );
    }

    #[test]
    fn queued_workers_spread_supply_even_across_a_partial_last_round() {
        // Moving the last B would duplicate B on the second worker.
        // Move the earlier D instead, keeping each worker's alternatives ranked.
        let groups = queued(3, &["a", "b", "b", "b", "c", "c", "c", "d"], "");
        assert_eq!(
            groups,
            [
                vec!["a0", "b3", "c6"],
                vec!["b1", "d7", "c5"],
                vec!["c4", "b2"]
            ]
        );
    }

    #[test]
    fn queued_workers_spread_a_partial_round_without_duplicating_tickets() {
        let groups = queued(2, &["a", "b", "a"], "");
        assert_eq!(groups, [vec!["a0"], vec!["b1", "a2"]]);
        let full = queued(2, &["a", "b", "a", "b", "a", "b", "a", "b", "a"], "");
        assert_eq!(full, [["a0", "b3", "a4", "b7"], ["b1", "a2", "b5", "a6"]]);
    }

    #[test]
    fn full_width_plan_keeps_four_distinct_targets_per_worker() {
        let mut hosts = vec!["a"];
        hosts.extend(["b"; 16]);
        hosts.extend(["c"; 16]);
        hosts.extend(["d"; 32]);
        let groups = queued(16, &hosts, "d");
        assert_eq!(groups.len(), 16);
        assert_eq!(groups.iter().flatten().collect::<HashSet<_>>().len(), 64);
        for group in groups {
            assert_eq!(group.len(), 4);
            for host in ['b', 'c'] {
                assert_eq!(group.iter().filter(|row| row.starts_with(host)).count(), 1);
            }
        }
    }

    #[test]
    fn queued_workers_retain_distinct_host_order_and_rank_over_limit_hosts_last() {
        assert_eq!(
            queued(2, &["a", "b", "c", "d"], ""),
            [["a0", "c2"], ["b1", "d3"]]
        );
        assert_eq!(
            queued(2, &["a", "a", "a", "a"], ""),
            [["a0", "a2"], ["a1", "a3"]]
        );
        assert_eq!(
            queued(2, &["a", "b", "a", "b"], "a"),
            [["b1", "a0"], ["b3", "a2"]]
        );
        assert_eq!(
            queued(1, &["a", "a", "b", "b", "c"], ""),
            [["a0", "b2", "c4", "a1"]]
        );
        assert_eq!(queued(3, &["a", "b"], ""), [["a0"], ["b1"]]);
    }
}
