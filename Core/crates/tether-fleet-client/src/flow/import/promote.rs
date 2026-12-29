//! Bind publication to this invocation's parsed bytes, never to a previous
//! run report, an edited file or an agent's opinion about a missing check.
use super::{Action, Converter, Environment, FORMAT, convert, files, stage};
use crate::flow::{Flow, fleet::Fleet, format};
use crate::spec::Parsed;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use tether_core::tools::Tool;

#[derive(PartialEq)]
pub(in crate::flow) struct Promotion {
    source: String,
    flow: String,
    target: PathBuf,
    revision: String,
    yaml: String,
    review: Option<String>,
    platform: Option<String>,
    tested: Option<String>,
}

impl Promotion {
    pub fn validate(parsed: &Parsed) -> Result<(), String> {
        if let Some(checksum) = parsed.value("reviewed-import")
            && (parsed.value("promote-import").is_none()
                || parsed.values("reviewed-import").len() != 1
                || checksum.len() != 64
                || !checksum.bytes().all(|b| b.is_ascii_hexdigit()))
        {
            return Err("Use --reviewed-import once with a reviewed report checksum and --promote-import SOURCE.".into());
        }
        if parsed.value("promote-import").is_none() {
            return Ok(());
        }
        if parsed.positionals.len() != 2
            || parsed.positionals[0] != "run"
            || parsed.values("promote-import").len() != 1
            || parsed.values("hub").len() != 1
            || parsed.values("build").len() != 1
            || parsed.has("no-install")
            || parsed.values("capabilities") != ["single_use"]
            || parsed.value("retries").is_some_and(|value| value != "0")
            || [
                "selector-patch",
                "edit-expect",
                "write-copy",
                "var",
                "include-tags",
                "exclude-tags",
            ]
            .iter()
            .any(|name| parsed.value(name).is_some())
        {
            return Err("Use --promote-import with one unchanged imported flow, flow run --hub, --build and --capabilities single_use. Omit retries, edits, filters and variable overrides.".into());
        }
        Ok(())
    }

    pub fn prepare(parsed: &Parsed) -> Result<Option<Self>, String> {
        let Some(source) = parsed.value("promote-import") else {
            return Ok(None);
        };
        Self::validate(parsed)?;
        Self::read(
            source,
            &parsed.positionals[1],
            parsed.value("reviewed-import"),
        )
        .map(Some)
    }

    fn read(source: &str, flow: &str, review: Option<&str>) -> Result<Self, String> {
        if let Some(checksum) = review {
            return Self::proposal(source, flow, checksum);
        }
        let mut inputs = files::discover(&[source.to_owned()], None, FORMAT)?;
        if inputs.len() != 1 || !Path::new(source).is_file() {
            return Err("Choose one original YAML source file.".into());
        }
        let paths = inputs.remove(0);
        if paths.flow != Path::new(flow) {
            return Err("Choose the matching default import under .tether/flows.".into());
        }
        let target = Path::new(".tether/verified").join(paths.flow.file_name().unwrap());
        if files::existing(&target)?.is_some() {
            return Err(
                "The verified flow already exists. Keep it or move it before replay.".into(),
            );
        }
        let mut outcome = Converter::default().convert(paths, &Environment::cli(&[])?);
        let counts = &outcome.report["assertions"];
        if outcome.yaml.is_none()
            || counts["source"].as_u64().unwrap_or(0) == 0
            || counts["source"] != counts["converted"]
        {
            return Err("Only gap-free imports with every source assertion converted can be promoted. Include at least one assertion.".into());
        }
        // A zero write budget makes this a strict, read-only resume check.
        files::publish(
            std::slice::from_mut(&mut outcome),
            files::Writing::Resume,
            0,
            None,
        )?;
        if outcome.action != Action::Unchanged {
            return Err("Import this source first and review the result.".into());
        }
        Ok(Self {
            source: source.into(),
            flow: flow.into(),
            target,
            revision: outcome.report["checksum"].to_string(),
            yaml: outcome.yaml.unwrap(),
            review: None,
            platform: None,
            tested: None,
        })
    }

    fn proposal(source: &str, flow: &str, checksum: &str) -> Result<Self, String> {
        // Resolve the expected path from the original source first. Never
        // open an arbitrary report or follow any paths it supplies.
        let path = Path::new(source);
        let kind = ["xcuitest", "espresso", "appium"]
            .into_iter()
            .find(|kind| files::accepts(path, kind))
            .ok_or("Choose one original Swift, Espresso or Appium source file.")?;
        let inputs = files::discover(&[source.to_owned()], None, kind)?;
        if inputs.len() != 1 || !path.is_file() {
            return Err("Choose one original source file.".into());
        }
        let mut outcome = convert(inputs, kind, &Environment::cli(&[])?)?
            .into_iter()
            .find(|item| item.paths.report == Path::new(flow))
            .ok_or("Use the matching code report under .tether/import.")?;
        let paths = &outcome.paths;
        let target = Path::new(".tether/verified").join(paths.flow.file_name().unwrap());
        if files::existing(&target)?.is_some() {
            return Err("Keep or move the existing verified flow before replay.".into());
        }
        let saved = files::existing(&paths.report)?.ok_or("Missing code review.")?;
        let report: Value = serde_json::from_slice(&saved).map_err(|_| "Invalid code review.")?;
        let format = report["source"]["format"]
            .as_str()
            .filter(|f| matches!(*f, "appium" | "xcuitest" | "espresso") && files::accepts(path, f))
            .ok_or("The review format does not match the source.")?;
        if report["checksum"] != checksum {
            return Err("Review this version of the report and its original source first.".into());
        }
        // Java and Kotlin can be Espresso or Appium. The source extension
        // pins the path but only the existing report tells us which format.
        if format != kind {
            outcome = convert(vec![outcome.paths], format, &Environment::cli(&[])?)?.remove(0);
        }
        files::publish(
            std::slice::from_mut(&mut outcome),
            files::Writing::Resume,
            0,
            None,
        )?;
        if outcome.action != Action::Unchanged || outcome.report != report {
            return Err("The reviewed source or proposal changed.".into());
        }
        // Resume preserves helper decisions. Independently rebuild the
        // proposal and all gap decisions from the source before using them.
        let draft =
            stage::draft(&outcome.report).ok_or("This source still needs manual review.")?;
        let decisions: Vec<_> = outcome.report["items"]
            .as_array()
            .unwrap()
            .iter()
            .enumerate()
            .filter(|(_, item)| item["kind"] == "gap")
            .map(|(i, _)| json!({"item":i+1,"action":"stage"}))
            .collect();
        let reviewed = if report.get("repair").is_some() {
            report["repair"] == json!({"decisions":decisions, "draft":draft})
        } else {
            report["draft"] == draft
        };
        if !reviewed {
            return Err(
                "Only an unchanged proposal covering every statement can be replayed.".into(),
            );
        }
        let yaml = serde_yaml_ng::to_string(&json!({"steps":draft["steps"]}))
            .map_err(|_| "Cannot encode the reviewed proposal.")?;
        Ok(Self {
            source: source.into(),
            flow: flow.into(),
            target,
            revision: checksum.to_owned(),
            yaml,
            review: Some(checksum.to_owned()),
            platform: draft["platform"].as_str().map(str::to_owned),
            tested: None,
        })
    }

    pub fn parse(&mut self, fleet: Option<&Fleet>) -> Result<Flow, String> {
        let launch = fleet.and_then(Fleet::bundle);
        let yaml = if self.review.is_some() {
            let app = launch.ok_or("A reviewed proposal requires a library build.")?;
            if self
                .platform
                .as_deref()
                .is_some_and(|p| Some(p) != fleet.and_then(Fleet::build_platform))
            {
                return Err("The selected build does not match this test platform.".into());
            }
            format!("app_id: {}\n{}", json!(app), self.yaml)
        } else {
            self.yaml.clone()
        };
        let flow = Flow::parse_observed(&self.flow, &yaml, &Default::default(), launch, |_| {})?;
        if flow.app_id.is_none()
            || flow.app_id.as_deref() != launch
            || !matches!(
                flow.steps.first().map(|step| &step.action),
                Some(format::Action::Call {
                    tool: Tool::LaunchApp,
                    ..
                })
            )
        {
            return Err(
                "Start the imported test by launching the app from the selected build.".into(),
            );
        }
        self.tested = Some(yaml);
        Ok(flow)
    }

    pub fn save(mut self) -> Result<PathBuf, String> {
        let tested = self.tested.take().ok_or("The import was not replayed.")?;
        if Self::read(&self.source, &self.flow, self.review.as_deref())? != self {
            return Err("The import changed during replay. No verified copy saved.".into());
        }
        files::save_verified(&self.target, tested)?;
        Ok(self.target)
    }
}
