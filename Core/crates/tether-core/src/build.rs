//! Build & Run: build an Xcode project (Apple platforms) or Gradle project (Android) for a device,
//! then install and launch the product through the device session.
//!
//! Dropping a running build kills the build process and everything it started (it runs in its own
//! process group).

use std::path::{Path, PathBuf};
use std::pin::pin;
use std::process::Stdio;
use std::time::{Duration, Instant};

use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, Command};

use crate::device::DeviceSession;
use crate::model::{AppLaunchOptions, DeviceDescriptor, DeviceKind, DevicePlatform};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuildRequest {
    /// An `.xcodeproj`, an `.xcworkspace`, or a folder holding one.
    pub project: PathBuf,
    /// `None` picks the scheme automatically.
    pub scheme: Option<String>,
    pub configuration: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BuildStep {
    OpeningProject,
    Building,
    Installing,
    Launching,
}

impl BuildStep {
    pub fn describe(self) -> &'static str {
        match self {
            Self::OpeningProject => "opening the project",
            Self::Building => "building",
            Self::Installing => "installing",
            Self::Launching => "launching",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BuildEvent {
    Step(BuildStep),
    /// One line of build output.
    Log(String),
}

/// Gets every step and log line, in order. Must return quickly.
pub trait BuildObserver: Send + Sync {
    fn event(&self, event: BuildEvent);
}

impl<F: Fn(BuildEvent) + Send + Sync> BuildObserver for F {
    fn event(&self, event: BuildEvent) {
        self(event)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuiltProduct {
    pub app: PathBuf,
    pub bundle_id: String,
    pub scheme: String,
    /// Every line xcodebuild printed.
    pub log: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuildResult {
    pub bundle_id: String,
    pub product: PathBuf,
    pub scheme: String,
    pub duration: Duration,
    pub log: PathBuf,
    pub process_id: Option<i32>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct BuildFailure {
    pub step: BuildStep,
    /// One sentence a person or an agent can act on.
    pub message: String,
    /// Compiler errors and the like, most useful first.
    pub details: Vec<String>,
    pub log: Option<PathBuf>,
}

impl BuildFailure {
    fn new(step: BuildStep, message: impl Into<String>) -> Self {
        Self {
            step,
            message: message.into(),
            details: Vec::new(),
            log: None,
        }
    }

    /// The message, the details and where the log is, as one text for an agent.
    pub fn report(&self) -> String {
        let mut text = format!(
            "Build and run failed while {}. {}",
            self.step.describe(),
            self.message
        );
        for detail in &self.details {
            text.push('\n');
            text.push_str(detail);
        }
        if let Some(log) = &self.log {
            text.push_str(&format!("\nFull build log: {}", log.display()));
        }
        text
    }
}

/// Runs `xcodebuild`. One instance serves any number of builds.
#[derive(Debug, Clone)]
pub struct XcodeBuilder {
    pub xcodebuild: PathBuf,
    /// Each project builds in a private folder under here.
    pub derived_data_root: PathBuf,
}

impl XcodeBuilder {
    /// `/usr/bin/xcodebuild`, building under `~/Library/Caches/dev.tether.Tether/Builds` (the
    /// release's; the app passes its own build's folder).
    pub fn new(home: &Path) -> Self {
        Self {
            xcodebuild: PathBuf::from("/usr/bin/xcodebuild"),
            derived_data_root: crate::identity::AppIdentity::release()
                .caches_folder(home)
                .join("Builds"),
        }
    }

    pub async fn schemes(&self, project: &Path) -> Result<Vec<String>, BuildFailure> {
        match ProjectFile::find(project) {
            Ok(xcode) => self.list(&xcode).await,
            Err(xcode_err) => {
                if let Ok(gradle) = GradleProject::find(project) {
                    return Ok(gradle.modules());
                }
                Err(xcode_err)
            }
        }
    }

    /// Opens the project, picks the scheme/module and builds. Does not touch the device.
    pub async fn build(
        &self,
        request: &BuildRequest,
        device: &DeviceDescriptor,
        observer: &dyn BuildObserver,
    ) -> Result<BuiltProduct, BuildFailure> {
        if device.platform == DevicePlatform::Android {
            return self.build_gradle(request, observer).await;
        }
        observer.event(BuildEvent::Step(BuildStep::OpeningProject));
        let project = ProjectFile::find(&request.project)?;
        let destination =
            destination(device).map_err(|m| BuildFailure::new(BuildStep::OpeningProject, m))?;
        let derived = self
            .derived_data_root
            .join(derived_data_folder(&project.path));
        let arguments = |scheme: &str| {
            let mut args = project.arguments();
            args.extend([
                "-scheme".into(),
                scheme.to_owned(),
                "-configuration".into(),
                request.configuration.clone(),
                "-destination".into(),
                destination.clone(),
                "-derivedDataPath".into(),
                derived.display().to_string(),
            ]);
            args
        };
        // Listing the schemes and reading the build settings each take xcodebuild about as long
        // as a build with little to do, so both run beside the build where that is safe. A
        // project's first build, long anyway, goes step by step, so that a mistyped scheme
        // leaves nothing behind.
        let built_before = derived.join("Build/Products").is_dir();
        // With a scheme given, the build can start before the list has confirmed it. Nothing of
        // it shows until then: no step, no line and no change to the last build's log.
        let mut early = request
            .scheme
            .as_deref()
            .filter(|_| built_before)
            .map(|scheme| self.start_build(arguments(scheme), &project, scheme));
        let schemes = self.list(&project).await?;
        let scheme = choose_scheme(&schemes, &project.name, request.scheme.as_deref())
            .map_err(|m| BuildFailure::new(BuildStep::OpeningProject, m))?;
        if request.scheme.as_ref() != Some(&scheme)
            && let Some(started) = early.take()
        {
            // Asked for in another case than the project writes it. Two builds cannot share a
            // folder, so this one has to be gone before the right one starts.
            started.stop().await;
        }

        observer.event(BuildEvent::Step(BuildStep::Building));
        tokio::fs::create_dir_all(&derived).await.map_err(|e| {
            BuildFailure::new(
                BuildStep::Building,
                format!("Could not create {}: {e}.", derived.display()),
            )
        })?;
        let log = derived.join("tether-build.log");
        let failed = |message: String| BuildFailure {
            log: Some(log.clone()),
            ..BuildFailure::new(BuildStep::Building, message)
        };
        let args = arguments(&scheme);
        let StartedBuild { build, settings } = match early {
            Some(started) => started,
            None if built_before => self.start_build(args.clone(), &project, &scheme),
            None => StartedBuild {
                build: self.start_build_alone(args.clone()),
                settings: None,
            },
        };
        let (run, early_settings) = {
            let mut build = pin!(async { build?.stream(&log, observer).await });
            let mut settings = pin!(async {
                match settings {
                    Some(settings) => settings.finish().await.ok(),
                    None => None,
                }
            });
            let mut answer = None;
            // A failed build returns at once and stops the settings call with it.
            let run = loop {
                tokio::select! {
                    run = &mut build => break run.map_err(failed)?,
                    text = &mut settings, if answer.is_none() => answer = Some(text),
                }
            };
            if run.success && answer.is_none() {
                answer = Some(settings.await);
            }
            (run, answer.flatten())
        };
        if !run.success {
            let mut details = error_lines(&run.lines);
            if let Some(reason) = destination_reason(&run.lines, &device.id) {
                details.push(reason);
            }
            if let Some(hint) = generated_project_hint(&details, &project.path) {
                details.push(hint);
            }
            let message = match details.len() {
                0 => format!(
                    "The build of {scheme} failed. The log has no error: lines; read it for the cause."
                ),
                1 => format!("The build of {scheme} failed with 1 error:"),
                n => format!("The build of {scheme} failed with {n} errors:"),
            };
            return Err(BuildFailure {
                step: BuildStep::Building,
                message,
                details,
                log: Some(log),
            });
        }

        // An answer read beside the build counts only when it leads to an app that is there.
        // Otherwise the settings are read now, after the build, and that answer is final.
        let early_product = early_settings
            .and_then(|output| product_from_settings(&output, &scheme).ok())
            .filter(|(app, _)| bundle_id_of(app).is_some());
        let (app, setting_bundle_id) = match early_product {
            Some(product) => product,
            None => {
                let output = run_captured(&self.xcodebuild, &settings_arguments(args))
                    .await
                    .map_err(failed)?;
                product_from_settings(&output, &scheme).map_err(failed)?
            }
        };
        let bundle_id = bundle_id_of(&app).or(setting_bundle_id).ok_or_else(|| {
            BuildFailure::new(
                BuildStep::Building,
                format!("{} has no bundle identifier.", app.display()),
            )
        })?;
        Ok(BuiltProduct {
            app,
            bundle_id,
            scheme,
            log,
        })
    }

    /// Builds, then installs and launches through `session`, quitting a running copy first.
    pub async fn build_and_run(
        &self,
        request: &BuildRequest,
        session: &dyn DeviceSession,
        observer: &dyn BuildObserver,
    ) -> Result<BuildResult, BuildFailure> {
        let started = Instant::now();
        let product = self.build(request, &session.device(), observer).await?;
        let process_id = install_and_launch(session, &product, observer).await?;
        Ok(BuildResult {
            bundle_id: product.bundle_id,
            product: product.app,
            scheme: product.scheme,
            duration: started.elapsed(),
            log: product.log,
            process_id,
        })
    }

    /// Starts a build of `scheme`, and reading its settings beside it where the two cannot
    /// disturb each other.
    fn start_build(&self, args: Vec<String>, project: &ProjectFile, scheme: &str) -> StartedBuild {
        let settings = project
            .settings_can_be_read_beside_a_build(scheme)
            .then(|| Running::start(&self.xcodebuild, &settings_arguments(args.clone())).ok())
            .flatten();
        StartedBuild {
            build: self.start_build_alone(args),
            settings,
        }
    }

    fn start_build_alone(&self, mut args: Vec<String>) -> Result<Running, String> {
        args.push("build".into());
        Running::start(&self.xcodebuild, &args)
    }

    async fn list(&self, project: &ProjectFile) -> Result<Vec<String>, BuildFailure> {
        let mut args = project.arguments();
        args.extend(["-list".into(), "-json".into()]);
        let output = run_captured(&self.xcodebuild, &args)
            .await
            .map_err(|m| BuildFailure::new(BuildStep::OpeningProject, m))?;
        parse_scheme_list(&output).map_err(|m| BuildFailure::new(BuildStep::OpeningProject, m))
    }

    /// Opens a Gradle Android project, picks the module, runs `assemble<Configuration>`, and
    /// locates the built `.apk` and its `applicationId`.
    async fn build_gradle(
        &self,
        request: &BuildRequest,
        observer: &dyn BuildObserver,
    ) -> Result<BuiltProduct, BuildFailure> {
        observer.event(BuildEvent::Step(BuildStep::OpeningProject));
        let gradle = GradleProject::find(&request.project)?;
        let modules = gradle.modules();
        let module = choose_gradle_module(&modules, request.scheme.as_deref())
            .map_err(|m| BuildFailure::new(BuildStep::OpeningProject, m))?;
        let (program, mut args) = gradle.command()?;

        let variant = gradle_variant_name(&request.configuration);
        let task = if module.is_empty() {
            format!("assemble{variant}")
        } else {
            format!(":{module}:assemble{variant}")
        };
        args.extend([task, "--console=plain".into()]);

        observer.event(BuildEvent::Step(BuildStep::Building));
        let derived = self
            .derived_data_root
            .join(derived_data_folder(&gradle.root));
        tokio::fs::create_dir_all(&derived).await.map_err(|e| {
            BuildFailure::new(
                BuildStep::Building,
                format!("Could not create {}: {e}.", derived.display()),
            )
        })?;
        let log = derived.join("tether-build.log");
        let env = gradle_environment();
        let run = run_streaming_in(&program, &args, Some(&gradle.root), &env, &log, observer)
            .await
            .map_err(|message| BuildFailure {
                log: Some(log.clone()),
                ..BuildFailure::new(BuildStep::Building, message)
            })?;
        let display_module = if module.is_empty() {
            gradle.name.clone()
        } else {
            module.clone()
        };
        if !run.success {
            let details = gradle_error_lines(&run.lines);
            let message = match details.len() {
                0 => format!(
                    "The Gradle build of {display_module} failed. Read the build log for the cause."
                ),
                1 => format!("The Gradle build of {display_module} failed with 1 error:"),
                n => format!("The Gradle build of {display_module} failed with {n} errors:"),
            };
            return Err(BuildFailure {
                step: BuildStep::Building,
                message,
                details,
                log: Some(log),
            });
        }

        let module_dir = if module.is_empty() {
            gradle.root.clone()
        } else {
            gradle.root.join(module.replace(':', "/"))
        };
        let (apk, bundle_id) =
            find_gradle_apk(&module_dir, &request.configuration).map_err(|m| BuildFailure {
                log: Some(log.clone()),
                ..BuildFailure::new(BuildStep::Building, m)
            })?;
        Ok(BuiltProduct {
            app: apk,
            bundle_id,
            scheme: display_module,
            log,
        })
    }
}

/// An Android Gradle project root (`gradlew` or `settings.gradle(.kts)` / `build.gradle(.kts)`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GradleProject {
    pub root: PathBuf,
    pub name: String,
}

impl GradleProject {
    const MARKERS: [&'static str; 5] = [
        "settings.gradle.kts",
        "settings.gradle",
        "gradlew",
        "build.gradle.kts",
        "build.gradle",
    ];

    pub fn find(path: &Path) -> Result<Self, BuildFailure> {
        let fail = |message: String| BuildFailure::new(BuildStep::OpeningProject, message);
        if !path.exists() {
            return Err(fail(format!(
                "There is no Android project at {}.",
                path.display()
            )));
        }
        let dir = if path.is_file() {
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if !Self::MARKERS.contains(&name) {
                return Err(fail(format!(
                    "{} is not a Gradle build file or project folder.",
                    path.display()
                )));
            }
            let parent = path.parent().unwrap_or(path);
            // If someone chose `app/build.gradle(.kts)`, walk up to the Gradle root when present.
            if (name == "build.gradle" || name == "build.gradle.kts")
                && parent
                    .parent()
                    .is_some_and(Self::has_root_settings_or_wrapper)
            {
                parent.parent().unwrap_or(parent).to_path_buf()
            } else {
                parent.to_path_buf()
            }
        } else {
            path.to_path_buf()
        };

        let root = if Self::is_gradle_dir(&dir) {
            dir
        } else if Self::is_gradle_dir(&dir.join("android")) {
            // Flutter / React Native / KMP repositories put the Android project under `android/`.
            dir.join("android")
        } else {
            return Err(fail(format!(
                "There is no Gradle Android project in {} (expected gradlew, settings.gradle, or build.gradle).",
                path.display()
            )));
        };

        let name = root
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Android".into());
        Ok(Self { root, name })
    }

    fn has_root_settings_or_wrapper(dir: &Path) -> bool {
        ["settings.gradle.kts", "settings.gradle", "gradlew"]
            .iter()
            .any(|m| dir.join(m).is_file())
    }

    fn is_gradle_dir(dir: &Path) -> bool {
        Self::MARKERS.iter().any(|m| dir.join(m).is_file())
    }

    /// Android application modules declared in `settings.gradle(.kts)`, or `["app"]` when present.
    pub fn modules(&self) -> Vec<String> {
        let mut included = Vec::new();
        for name in ["settings.gradle.kts", "settings.gradle"] {
            let file = self.root.join(name);
            if let Ok(text) = std::fs::read_to_string(&file) {
                included = parse_gradle_settings_modules(&text);
                if !included.is_empty() {
                    break;
                }
            }
        }
        if included.is_empty() && self.root.join("app").is_dir() {
            included.push("app".into());
        }
        let app_modules: Vec<String> = included
            .iter()
            .filter(|m| self.is_android_app_module(m))
            .cloned()
            .collect();
        if !app_modules.is_empty() {
            return app_modules;
        }
        included
    }

    fn is_android_app_module(&self, module: &str) -> bool {
        let dir = self.root.join(module.replace(':', "/"));
        for file in ["build.gradle.kts", "build.gradle"] {
            if let Ok(text) = std::fs::read_to_string(dir.join(file))
                && (text.contains("com.android.application") || text.contains("androidApplication"))
            {
                return true;
            }
        }
        false
    }

    fn command(&self) -> Result<(PathBuf, Vec<String>), BuildFailure> {
        let wrapper = self.root.join("gradlew");
        if wrapper.is_file() {
            return Ok((
                PathBuf::from("/bin/sh"),
                vec![wrapper.display().to_string()],
            ));
        }
        for candidate in [
            PathBuf::from("/opt/homebrew/bin/gradle"),
            PathBuf::from("/usr/local/bin/gradle"),
        ] {
            if candidate.is_file() {
                return Ok((candidate, Vec::new()));
            }
        }
        Ok((PathBuf::from("gradle"), Vec::new()))
    }
}

/// Extracts module paths (`app`, `demo:android`) from `include(":app", ":core")` / `include ':app'`
/// in `settings.gradle` or `settings.gradle.kts`.
pub fn parse_gradle_settings_modules(text: &str) -> Vec<String> {
    let mut modules = Vec::new();
    for raw_line in text.lines() {
        let line = raw_line.split("//").next().unwrap_or("").trim();
        if !line.starts_with("include") {
            continue;
        }
        let rest = &line["include".len()..];
        let is_include_stmt = rest.starts_with('(')
            || rest.starts_with(char::is_whitespace)
            || rest.starts_with('"')
            || rest.starts_with('\'');
        if !is_include_stmt {
            continue;
        }
        let mut chars = rest.chars().peekable();
        while let Some(ch) = chars.next() {
            if ch == '"' || ch == '\'' {
                let mut token = String::new();
                for c in chars.by_ref() {
                    if c == ch {
                        break;
                    }
                    token.push(c);
                }
                let normalized = token.trim().trim_start_matches(':').to_owned();
                if !normalized.is_empty() && !modules.contains(&normalized) {
                    modules.push(normalized);
                }
            }
        }
    }
    modules
}

pub fn choose_gradle_module(modules: &[String], requested: Option<&str>) -> Result<String, String> {
    if let Some(req) = requested {
        let trimmed = req.trim().trim_start_matches(':');
        if trimmed.is_empty() {
            return Ok(String::new());
        }
        if modules.is_empty() {
            return Ok(trimmed.to_owned());
        }
        return modules
            .iter()
            .find(|m| m.eq_ignore_ascii_case(trimmed))
            .cloned()
            .ok_or_else(|| {
                format!(
                    "This Gradle project has no module named \"{trimmed}\". Its modules are: {}.",
                    modules.join(", ")
                )
            });
    }
    match modules {
        [] => Ok(String::new()),
        [only] => Ok(only.clone()),
        several => {
            if let Some(app) = several.iter().find(|m| m.eq_ignore_ascii_case("app")) {
                return Ok(app.clone());
            }
            Err(format!(
                "This Gradle project has several Android modules: {}. Pass scheme to say which module to build.",
                several.join(", ")
            ))
        }
    }
}

fn gradle_variant_name(configuration: &str) -> String {
    let trimmed = configuration.trim();
    if trimmed.is_empty() {
        return "Debug".into();
    }
    let mut chars = trimmed.chars();
    match chars.next() {
        Some(first) => format!("{}{}", first.to_uppercase(), chars.as_str()),
        None => "Debug".into(),
    }
}

fn gradle_environment() -> Vec<(String, String)> {
    let mut env = Vec::new();
    let home = std::env::var_os("HOME").map(PathBuf::from);
    if std::env::var_os("ANDROID_HOME").is_none()
        && std::env::var_os("ANDROID_SDK_ROOT").is_none()
        && let Some(sdk) = home.as_ref().map(|h| h.join("Library/Android/sdk"))
        && sdk.is_dir()
    {
        let path = sdk.display().to_string();
        env.push(("ANDROID_HOME".into(), path.clone()));
        env.push(("ANDROID_SDK_ROOT".into(), path));
    }
    let has_working_java = std::env::var_os("JAVA_HOME")
        .map(PathBuf::from)
        .is_some_and(|j| java_home_runs(&j));
    if !has_working_java {
        let mut candidates = vec![
            PathBuf::from("/Applications/Android Studio.app/Contents/jbr/Contents/Home"),
            PathBuf::from("/opt/homebrew/opt/openjdk@21"),
            PathBuf::from("/opt/homebrew/opt/openjdk@17"),
            PathBuf::from("/opt/homebrew/opt/openjdk"),
            PathBuf::from("/opt/homebrew/opt/openjdk@11"),
        ];
        if let Ok(entries) = std::fs::read_dir("/Library/Java/JavaVirtualMachines") {
            for entry in entries.flatten() {
                candidates.push(entry.path().join("Contents/Home"));
            }
        }
        if let Some(jdk) = candidates.into_iter().find(|p| java_home_runs(p)) {
            env.push(("JAVA_HOME".into(), jdk.display().to_string()));
        }
    }
    env
}

fn java_home_runs(home: &Path) -> bool {
    let java = home.join("bin/java");
    if !java.is_file() {
        return false;
    }
    std::process::Command::new(java)
        .arg("-version")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// Parses AGP's `output-metadata.json` into `(apk_filename, application_id)`.
pub fn parse_gradle_output_metadata(text: &str) -> Option<(String, String)> {
    let json: Value = serde_json::from_str(text).ok()?;
    let app_id = json.get("applicationId")?.as_str()?.to_owned();
    let file = json
        .get("elements")?
        .as_array()?
        .iter()
        .find_map(|el| el.get("outputFile").and_then(Value::as_str))?
        .to_owned();
    Some((file, app_id))
}

/// Locates the built `.apk` and its `applicationId` under `<module>/build/outputs/apk`.
pub fn find_gradle_apk(
    module_dir: &Path,
    configuration: &str,
) -> Result<(PathBuf, String), String> {
    let apk_root = module_dir.join("build/outputs/apk");
    if !apk_root.is_dir() {
        return Err(format!(
            "Gradle succeeded, but {} does not exist.",
            apk_root.display()
        ));
    }
    let wanted = configuration.trim().to_lowercase();
    let mut metadata_files = Vec::new();
    let mut apks = Vec::new();
    collect_gradle_outputs(&apk_root, &mut metadata_files, &mut apks);

    // Prefer output-metadata.json in a folder matching the requested configuration.
    metadata_files.sort_by_key(|p| {
        let matches_variant = p
            .parent()
            .and_then(|d| d.file_name())
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.eq_ignore_ascii_case(&wanted));
        let mtime = std::fs::metadata(p).and_then(|m| m.modified()).ok();
        (!matches_variant, std::cmp::Reverse(mtime))
    });
    for meta in &metadata_files {
        if let Ok(text) = std::fs::read_to_string(meta)
            && let Some((filename, app_id)) = parse_gradle_output_metadata(&text)
        {
            let apk = meta.parent().unwrap_or(&apk_root).join(filename);
            if apk.is_file() {
                return Ok((apk, app_id));
            }
        }
    }

    // Fallback: newest non-test APK + applicationId parsed from build.gradle(.kts) / manifest.
    apks.retain(|p| {
        p.file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| !n.contains("androidTest"))
    });
    apks.sort_by_key(|p| {
        let matches_variant = p.to_string_lossy().to_lowercase().contains(&wanted);
        let mtime = std::fs::metadata(p).and_then(|m| m.modified()).ok();
        (!matches_variant, std::cmp::Reverse(mtime))
    });
    let apk = apks.into_iter().next().ok_or_else(|| {
        format!(
            "Gradle succeeded, but no APK was found under {}.",
            apk_root.display()
        )
    })?;
    let app_id = read_gradle_application_id(module_dir).ok_or_else(|| {
        format!(
            "Built {}, but could not determine its Android applicationId.",
            apk.display()
        )
    })?;
    Ok((apk, app_id))
}

fn collect_gradle_outputs(dir: &Path, metadata: &mut Vec<PathBuf>, apks: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_gradle_outputs(&path, metadata, apks);
        } else if path.file_name().and_then(|n| n.to_str()) == Some("output-metadata.json") {
            metadata.push(path);
        } else if path.extension().and_then(|e| e.to_str()) == Some("apk") {
            apks.push(path);
        }
    }
}

/// Reads `applicationId` (or `namespace` / `AndroidManifest.xml` `package=`) from an Android module.
pub fn read_gradle_application_id(module_dir: &Path) -> Option<String> {
    for file in ["build.gradle.kts", "build.gradle"] {
        if let Ok(text) = std::fs::read_to_string(module_dir.join(file))
            && let Some(id) = extract_gradle_quoted_value(&text, "applicationId")
                .or_else(|| extract_gradle_quoted_value(&text, "namespace"))
        {
            return Some(id);
        }
    }
    if let Ok(manifest) = std::fs::read_to_string(module_dir.join("src/main/AndroidManifest.xml"))
        && let Some(id) = extract_gradle_quoted_value(&manifest, "package")
    {
        return Some(id);
    }
    None
}

fn extract_gradle_quoted_value(text: &str, key: &str) -> Option<String> {
    for raw_line in text.lines() {
        let line = raw_line.split("//").next().unwrap_or("").trim();
        let Some(pos) = line.find(key) else { continue };
        let after = &line[pos + key.len()..];
        let trimmed = after.trim_start();
        if !trimmed.starts_with('=')
            && !trimmed.starts_with('"')
            && !trimmed.starts_with('\'')
            && !after.starts_with(char::is_whitespace)
        {
            continue;
        }
        let rest = trimmed.trim_start_matches('=').trim_start();
        let quote = rest.chars().next()?;
        if quote != '"' && quote != '\'' {
            continue;
        }
        let value: String = rest[1..].chars().take_while(|&c| c != quote).collect();
        if !value.is_empty() && !value.contains('$') {
            return Some(value);
        }
    }
    None
}

/// Compiler and Gradle failure lines, without duplicates, at most 20.
pub fn gradle_error_lines(lines: &[String]) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    for line in lines {
        let trimmed = line.trim();
        let is_error = trimmed.starts_with("e: ")
            || trimmed.starts_with("> ")
            || trimmed.starts_with("FAILURE:")
            || trimmed.contains(": error: ")
            || trimmed.starts_with("error: ");
        if is_error && !found.iter().any(|f| f == trimmed) {
            found.push(trimmed.to_owned());
            if found.len() == 20 {
                break;
            }
        }
    }
    found
}

/// Installs the product and launches it, quitting a running copy first.
pub async fn install_and_launch(
    session: &dyn DeviceSession,
    product: &BuiltProduct,
    observer: &dyn BuildObserver,
) -> Result<Option<i32>, BuildFailure> {
    observer.event(BuildEvent::Step(BuildStep::Installing));
    // Not running is fine; the launch below quits a copy that is.
    let _ = session.terminate_app(&product.bundle_id).await;
    session.install_app(&product.app).await.map_err(|e| {
        BuildFailure::new(
            BuildStep::Installing,
            format!("Could not install {}: {e}", file_name(&product.app)),
        )
    })?;
    observer.event(BuildEvent::Step(BuildStep::Launching));
    let options = AppLaunchOptions {
        terminate_running: true,
        ..AppLaunchOptions::default()
    };
    session
        .launch_app(&product.bundle_id, &options)
        .await
        .map_err(|e| {
            BuildFailure::new(
                BuildStep::Launching,
                format!("Could not launch {}: {e}", product.bundle_id),
            )
        })
}

/// The project or workspace to pass to xcodebuild.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectFile {
    pub path: PathBuf,
    pub is_workspace: bool,
    /// File name without the extension.
    pub name: String,
}

impl ProjectFile {
    /// `path` itself when it is a project or workspace; otherwise the one in that folder
    /// (a workspace wins over a project).
    pub fn find(path: &Path) -> Result<Self, BuildFailure> {
        let fail = |message: String| BuildFailure::new(BuildStep::OpeningProject, message);
        if !path.exists() {
            return Err(fail(format!(
                "There is no Xcode project at {}.",
                path.display()
            )));
        }
        if let Some(project) = Self::from_path(path) {
            return Ok(project);
        }
        if !path.is_dir() {
            return Err(fail(format!(
                "{} is not an .xcodeproj or .xcworkspace.",
                path.display()
            )));
        }
        let mut found: Vec<Self> = std::fs::read_dir(path)
            .map_err(|e| fail(format!("Could not read {}: {e}.", path.display())))?
            .filter_map(|entry| entry.ok().and_then(|e| Self::from_path(&e.path())))
            .collect();
        found.sort_by(|a, b| (!a.is_workspace, &a.name).cmp(&(!b.is_workspace, &b.name)));
        let workspaces: Vec<&Self> = found.iter().filter(|p| p.is_workspace).collect();
        let candidates: Vec<&Self> = if workspaces.is_empty() {
            found.iter().collect()
        } else {
            workspaces
        };
        match candidates.as_slice() {
            [] => Err(fail(format!(
                "There is no .xcodeproj or .xcworkspace in {}.",
                path.display()
            ))),
            [only] => Ok((*only).clone()),
            several => Err(fail(format!(
                "{} holds more than one: {}. Pass the one to build.",
                path.display(),
                several
                    .iter()
                    .map(|p| file_name(&p.path))
                    .collect::<Vec<_>>()
                    .join(", ")
            ))),
        }
    }

    fn from_path(path: &Path) -> Option<Self> {
        let extension = path.extension()?.to_str()?;
        let is_workspace = match extension {
            "xcworkspace" => true,
            "xcodeproj" => false,
            _ => return None,
        };
        let name = path.file_stem()?.to_string_lossy().into_owned();
        Some(Self {
            path: path.to_path_buf(),
            is_workspace,
            name,
        })
    }

    /// Whether xcodebuild may read the settings of `scheme` while it builds it. It may not when
    ///
    /// - the scheme runs a script of its own first (a pre-action), which can rewrite the settings
    ///   that the same build then uses, so that an early answer names an outdated product;
    /// - a project uses Swift packages: when one has changed, both calls check it out into the
    ///   same folder and either can fail.
    ///
    /// What cannot be read or found counts as one of these.
    fn settings_can_be_read_beside_a_build(&self, scheme: &str) -> bool {
        let mut containers = vec![self.path.clone()];
        if self.is_workspace {
            let Some(projects) = self.workspace_projects() else {
                return false;
            };
            containers.extend(projects);
        }
        let file = format!("{scheme}.xcscheme");
        let mut found = false;
        for container in containers {
            if container.extension().is_some_and(|e| e == "xcodeproj") {
                let Ok(project) = std::fs::read(container.join("project.pbxproj")) else {
                    return false;
                };
                let project = String::from_utf8_lossy(&project);
                // A project inside this one may use packages too.
                if project.contains("SwiftPackage") || project.contains("wrapper.pb-project") {
                    return false;
                }
            }
            let mut folders = vec![container.join("xcshareddata/xcschemes")];
            if let Ok(users) = std::fs::read_dir(container.join("xcuserdata")) {
                folders.extend(users.flatten().map(|user| user.path().join("xcschemes")));
            }
            for path in folders.into_iter().map(|folder| folder.join(&file)) {
                match std::fs::read_to_string(&path) {
                    Ok(text) if text.contains("<PreActions") => return false,
                    Ok(_) => found = true,
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(_) => return false,
                }
            }
        }
        found
    }

    /// The projects a workspace names, or `None` when it names a package or a project that is
    /// not where a plain reading of the workspace file puts it.
    fn workspace_projects(&self) -> Option<Vec<PathBuf>> {
        let text = std::fs::read_to_string(self.path.join("contents.xcworkspacedata")).ok()?;
        let folder = self.path.parent()?;
        let mut projects = Vec::new();
        for value in text.split('"') {
            let Some((kind, path)) = value.split_once(':') else {
                continue;
            };
            let item = match kind {
                "group" | "container" => folder.join(path),
                "absolute" => PathBuf::from(path),
                _ => continue,
            };
            if path.ends_with(".xcodeproj") {
                if !item.is_dir() {
                    return None;
                }
                projects.push(item);
            } else if item.join("Package.swift").exists() {
                return None;
            }
        }
        Some(projects)
    }

    fn arguments(&self) -> Vec<String> {
        let flag = if self.is_workspace {
            "-workspace"
        } else {
            "-project"
        };
        vec![flag.into(), self.path.display().to_string()]
    }
}

/// Parses `xcodebuild -list -json`.
pub fn parse_scheme_list(output: &str) -> Result<Vec<String>, String> {
    let json: Value = serde_json::from_str(json_part(output)).map_err(|_| {
        format!(
            "xcodebuild -list printed something unexpected: {}",
            first_line(output)
        )
    })?;
    let container = json
        .get("workspace")
        .or_else(|| json.get("project"))
        .ok_or("xcodebuild -list found no project.")?;
    Ok(container
        .get("schemes")
        .and_then(Value::as_array)
        .map(|schemes| {
            schemes
                .iter()
                .filter_map(|s| s.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default())
}

/// A single scheme, else the one named like the project, else an error listing the choices.
pub fn choose_scheme(
    schemes: &[String],
    project_name: &str,
    requested: Option<&str>,
) -> Result<String, String> {
    let list = || schemes.join(", ");
    if let Some(requested) = requested {
        return schemes
            .iter()
            .find(|s| s.eq_ignore_ascii_case(requested))
            .cloned()
            .ok_or_else(|| {
                format!(
                    "{project_name} has no scheme named \"{requested}\". Its schemes are: {}.",
                    list()
                )
            });
    }
    match schemes {
        [] => Err(format!(
            "{project_name} has no schemes. Open it in Xcode once so Xcode creates them, then try again."
        )),
        [only] => Ok(only.clone()),
        _ => schemes.iter().find(|s| s.eq_ignore_ascii_case(project_name)).cloned().ok_or_else(|| {
            format!("{project_name} has several schemes: {}. Pass scheme to say which one to build.", list())
        }),
    }
}

/// The `-destination` for a device: `platform=iOS Simulator,id=<udid>` or `platform=iOS,id=<udid>`.
pub fn destination(device: &DeviceDescriptor) -> Result<String, String> {
    let platform = match device.platform {
        DevicePlatform::Ios | DevicePlatform::IpadOs => "iOS",
        DevicePlatform::TvOs => "tvOS",
        DevicePlatform::WatchOs => "watchOS",
        DevicePlatform::VisionOs => "visionOS",
        DevicePlatform::Android => {
            return Err(format!(
                "{} runs Android; xcodebuild cannot build for it.",
                device.name
            ));
        }
    };
    Ok(match device.kind {
        DeviceKind::Physical => format!("platform={platform},id={}", device.id),
        DeviceKind::Simulator | DeviceKind::Emulator => {
            format!("platform={platform} Simulator,id={}", device.id)
        }
    })
}

/// `error:` lines from xcodebuild output, without duplicates, at most 20.
pub fn error_lines(lines: &[String]) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    for line in lines {
        let trimmed = line.trim();
        let is_error = trimmed.contains(": error: ")
            || trimmed.contains(": fatal error: ")
            || trimmed.starts_with("error: ")
            || trimmed.starts_with("fatal error: ");
        if is_error && !found.iter().any(|f| f == trimmed) {
            found.push(trimmed.to_owned());
            if found.len() == 20 {
                break;
            }
        }
    }
    found
}

/// When xcodebuild cannot use the device, why: it lists each incompatible destination with
/// its `id:` and an `error:`.
pub fn destination_reason(lines: &[String], device_id: &str) -> Option<String> {
    let needle = format!("id:{device_id},");
    let line = lines
        .iter()
        .find(|l| l.contains(&needle) && l.contains("error:"))?;
    let reason = line
        .split("error:")
        .nth(1)?
        .trim()
        .trim_end_matches('}')
        .trim();
    Some(format!("The device cannot run this build: {reason}"))
}

/// Where the `.app` is and its bundle id, from `-showBuildSettings -json`.
pub fn product_from_settings(
    output: &str,
    scheme: &str,
) -> Result<(PathBuf, Option<String>), String> {
    let json: Value = serde_json::from_str(json_part(output)).map_err(|_| {
        format!(
            "xcodebuild -showBuildSettings printed something unexpected: {}",
            first_line(output)
        )
    })?;
    let targets = json
        .as_array()
        .ok_or("xcodebuild -showBuildSettings printed no targets.")?;
    let apps: Vec<&Value> = targets
        .iter()
        .filter(|t| t["buildSettings"]["WRAPPER_EXTENSION"].as_str() == Some("app"))
        .collect();
    let chosen = apps
        .iter()
        .find(|t| {
            t["target"]
                .as_str()
                .is_some_and(|name| name.eq_ignore_ascii_case(scheme))
        })
        .or(apps.first())
        .ok_or_else(|| format!("The scheme {scheme} does not build an app."))?;
    let settings = &chosen["buildSettings"];
    let directory = settings["TARGET_BUILD_DIR"]
        .as_str()
        .ok_or("The build settings have no TARGET_BUILD_DIR.")?;
    let name = settings["FULL_PRODUCT_NAME"]
        .as_str()
        .or(settings["WRAPPER_NAME"].as_str())
        .ok_or("The build settings have no FULL_PRODUCT_NAME.")?;
    let bundle_id = settings["PRODUCT_BUNDLE_IDENTIFIER"]
        .as_str()
        .map(str::to_owned);
    Ok((Path::new(directory).join(name), bundle_id))
}

/// `CFBundleIdentifier` from the app's `Info.plist`.
pub fn bundle_id_of(app: &Path) -> Option<String> {
    let value = plist::Value::from_file(app.join("Info.plist")).ok()?;
    value
        .as_dictionary()?
        .get("CFBundleIdentifier")?
        .as_string()
        .map(str::to_owned)
}

/// A folder name that is stable for a project path and does not clash between projects.
/// What to say when a build cannot find an input file and the project is one Tuist generates:
/// files such as the Info.plist are written by `tuist generate`, which a fresh checkout or a
/// changed manifest has not run yet.
fn generated_project_hint(errors: &[String], project: &Path) -> Option<String> {
    let missing_input = errors
        .iter()
        .any(|line| line.contains("Build input file cannot be found"));
    let folder = project.parent()?;
    (missing_input && folder.join("Project.swift").is_file()).then(|| {
        format!(
            "note: {} holds a Project.swift, so Tuist generates this project and the missing file with it: run `tuist generate --no-open` in that folder, then build again.",
            folder.display()
        )
    })
}

pub fn derived_data_folder(project: &Path) -> String {
    // FNV-1a: tiny, stable across releases (unlike `DefaultHasher`).
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in project.as_os_str().as_encoded_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    let stem: String = project
        .file_stem()
        .map(|s| {
            s.to_string_lossy()
                .chars()
                .map(|c| {
                    if c.is_alphanumeric() || c == '-' {
                        c
                    } else {
                        '_'
                    }
                })
                .collect()
        })
        .unwrap_or_else(|| "Project".into());
    format!("{stem}-{hash:016x}")
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

fn first_line(text: &str) -> &str {
    text.lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("(nothing)")
}

/// xcodebuild sometimes prints warnings before the JSON; start at the first `{` or `[`.
fn json_part(output: &str) -> &str {
    output
        .find(['{', '['])
        .map(|start| &output[start..])
        .unwrap_or(output)
}

/// How long a cancelled build gets to exit after SIGTERM before SIGKILL.
const KILL_GRACE: Duration = Duration::from_secs(2);

/// Kills a process group when dropped, unless disarmed.
struct GroupKiller(Option<i32>);

impl Drop for GroupKiller {
    fn drop(&mut self) {
        if let Some(group) = self.0.take() {
            // SAFETY: killpg only sends a signal; a stale group id fails with ESRCH.
            unsafe {
                libc::killpg(group, libc::SIGTERM);
            }
            // Whatever ignores SIGTERM gets SIGKILL a little later.
            std::thread::spawn(move || {
                std::thread::sleep(KILL_GRACE);
                // SAFETY: as above.
                unsafe {
                    if libc::killpg(group, 0) == 0 {
                        libc::killpg(group, libc::SIGKILL);
                    }
                }
            });
        }
    }
}

fn command(program: &Path, args: &[String]) -> Command {
    let mut command = Command::new(program);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .kill_on_drop(true);
    // Apps that handle signals with Dispatch ignore SIGTERM and SIGINT, and children
    // inherit ignored signals. Give xcodebuild the defaults so cancelling can stop it.
    // SAFETY: only async-signal-safe calls run between fork and exec.
    unsafe {
        command.pre_exec(|| {
            for signal in [
                libc::SIGTERM,
                libc::SIGINT,
                libc::SIGHUP,
                libc::SIGQUIT,
                libc::SIGPIPE,
            ] {
                libc::signal(signal, libc::SIG_DFL);
            }
            Ok(())
        });
    }
    command
}

fn spawn_failure(program: &Path, error: std::io::Error) -> String {
    format!(
        "Could not run {}: {error}. Is Xcode installed?",
        program.display()
    )
}

fn settings_arguments(mut args: Vec<String>) -> Vec<String> {
    args.extend(["-showBuildSettings".into(), "-json".into()]);
    args
}

/// A build that has started and, where it is safe, its settings being read beside it. Dropping
/// it kills both.
struct StartedBuild {
    build: Result<Running, String>,
    settings: Option<Running>,
}

impl StartedBuild {
    /// Kills both and waits until the build is gone.
    async fn stop(self) {
        drop(self.settings);
        if let Ok(build) = self.build {
            build.stop().await;
        }
    }
}

/// A child process in its own group. Dropping it kills the group.
struct Running {
    program: PathBuf,
    child: Child,
    killer: GroupKiller,
}

impl Running {
    fn start(program: &Path, args: &[String]) -> Result<Self, String> {
        Self::spawn(program, command(program, args))
    }

    fn spawn(program: &Path, mut command: Command) -> Result<Self, String> {
        let child = command.spawn().map_err(|e| spawn_failure(program, e))?;
        let killer = GroupKiller(child.id().map(|id| id as i32));
        Ok(Self {
            program: program.to_owned(),
            child,
            killer,
        })
    }

    async fn stop(self) {
        let Self {
            mut child, killer, ..
        } = self;
        drop(killer);
        let _ = child.wait().await;
    }
}

/// Runs to completion and returns stdout, as [`Running::finish`] does.
async fn run_captured(program: &Path, args: &[String]) -> Result<String, String> {
    Running::start(program, args)?.finish().await
}

impl Running {
    /// Waits for the end and returns stdout. A failure carries the last line of stderr.
    async fn finish(self) -> Result<String, String> {
        let Self {
            program,
            child,
            mut killer,
        } = self;
        let output = child
            .wait_with_output()
            .await
            .map_err(|e| format!("{} failed: {e}", program.display()))?;
        killer.0 = None;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            let reason = error_lines(&stderr.lines().map(str::to_owned).collect::<Vec<_>>())
                .into_iter()
                .next()
                .or_else(|| {
                    stderr
                        .lines()
                        .rev()
                        .find(|l| !l.trim().is_empty())
                        .map(str::to_owned)
                })
                .unwrap_or_else(|| format!("exit status {}", output.status));
            return Err(format!("xcodebuild failed: {reason}"));
        }
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    }
}

struct StreamedRun {
    success: bool,
    lines: Vec<String>,
}

/// Runs to completion, sending every line to the observer and the log file.
async fn run_streaming_in(
    program: &Path,
    args: &[String],
    cwd: Option<&Path>,
    env: &[(String, String)],
    log: &Path,
    observer: &dyn BuildObserver,
) -> Result<StreamedRun, String> {
    let mut cmd = command(program, args);
    if let Some(dir) = cwd {
        cmd.current_dir(dir);
    }
    for (key, value) in env {
        cmd.env(key, value);
    }
    Running::spawn(program, cmd)?.stream(log, observer).await
}

impl Running {
    /// Waits for the end, sending every line so far and to come to the observer and the log file.
    async fn stream(self, log: &Path, observer: &dyn BuildObserver) -> Result<StreamedRun, String> {
        let Self {
            program,
            mut child,
            mut killer,
        } = self;
        let mut file = tokio::fs::File::create(log)
            .await
            .map_err(|e| format!("Could not write {}: {e}.", log.display()))?;
        let stdout = child.stdout.take().expect("piped");
        let stderr = child.stderr.take().expect("piped");
        let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel::<String>();
        let forward = |stream: Box<dyn tokio::io::AsyncRead + Unpin + Send>,
                       sender: tokio::sync::mpsc::UnboundedSender<String>| {
            tokio::spawn(async move {
                let mut lines = BufReader::new(stream).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    if sender.send(line).is_err() {
                        break;
                    }
                }
            })
        };
        let readers = [
            forward(Box::new(stdout), sender.clone()),
            forward(Box::new(stderr), sender),
        ];
        let mut lines = Vec::new();
        while let Some(line) = receiver.recv().await {
            let _ = file.write_all(line.as_bytes()).await;
            let _ = file.write_all(b"\n").await;
            observer.event(BuildEvent::Log(line.clone()));
            lines.push(line);
        }
        for reader in readers {
            let _ = reader.await;
        }
        let status = child
            .wait()
            .await
            .map_err(|e| format!("{} failed: {e}", program.display()))?;
        killer.0 = None;
        let _ = file.flush().await;
        Ok(StreamedRun {
            success: status.success(),
            lines,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_input_in_a_tuist_project_says_to_generate_it() {
        let folder =
            std::env::temp_dir().join(format!("tether-tuist-hint-test-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let project = folder.join("Notes.xcodeproj");
        let missing =
            vec!["error: Build input file cannot be found: 'Derived/Info.plist'".to_owned()];
        assert_eq!(generated_project_hint(&missing, &project), None);
        std::fs::write(folder.join("Project.swift"), "").unwrap();
        let hint = generated_project_hint(&missing, &project).unwrap();
        assert!(hint.contains("run `tuist generate --no-open`"), "{hint}");
        let other = vec!["error: cannot find 'x' in scope".to_owned()];
        assert_eq!(generated_project_hint(&other, &project), None);
        std::fs::remove_dir_all(&folder).unwrap();
    }
    use crate::model::DeviceState;

    #[test]
    fn explains_an_unusable_destination() {
        let lines = vec![
            "xcodebuild: error: Unable to find a destination matching the provided destination specifier:".to_owned(),
            "\t\t{ platform:iOS Simulator, arch:arm64, id:ABC-1, OS:18.6, name:iPad, error:iPad's iOS Simulator 18.6 doesn't match the deployment target. }".to_owned(),
        ];
        assert_eq!(
            destination_reason(&lines, "ABC-1").as_deref(),
            Some(
                "The device cannot run this build: iPad's iOS Simulator 18.6 doesn't match the deployment target."
            )
        );
        assert_eq!(destination_reason(&lines, "XYZ"), None);
    }

    #[test]
    fn picks_a_scheme() {
        let one = vec!["App".to_owned()];
        let several = vec![
            "AppKit".to_owned(),
            "Notes".to_owned(),
            "NotesTests".to_owned(),
        ];
        assert_eq!(choose_scheme(&one, "Whatever", None).unwrap(), "App");
        assert_eq!(choose_scheme(&several, "notes", None).unwrap(), "Notes");
        assert_eq!(
            choose_scheme(&several, "Notes", Some("appkit")).unwrap(),
            "AppKit"
        );
        assert_eq!(
            choose_scheme(&several, "Other", None).unwrap_err(),
            "Other has several schemes: AppKit, Notes, NotesTests. Pass scheme to say which one to build."
        );
        assert_eq!(
            choose_scheme(&several, "Notes", Some("Nope")).unwrap_err(),
            "Notes has no scheme named \"Nope\". Its schemes are: AppKit, Notes, NotesTests."
        );
        assert!(
            choose_scheme(&[], "Notes", None)
                .unwrap_err()
                .starts_with("Notes has no schemes.")
        );
    }

    #[test]
    fn parses_scheme_lists() {
        let project = r#"{"project": {"configurations": ["Debug"], "name": "Notes", "schemes": ["Notes", "NotesTests"], "targets": ["Notes"]}}"#;
        assert_eq!(
            parse_scheme_list(project).unwrap(),
            vec!["Notes", "NotesTests"]
        );
        let workspace =
            "Warning: something\n{\"workspace\": {\"name\": \"W\", \"schemes\": [\"A\"]}}";
        assert_eq!(parse_scheme_list(workspace).unwrap(), vec!["A"]);
        assert!(parse_scheme_list("garbage").is_err());
    }

    #[test]
    fn extracts_errors() {
        let log: Vec<String> = [
            "CompileSwift normal arm64 /p/Notes/NoteStore.swift",
            "/p/Notes/NoteStore.swift:42:9: error: cannot find 'nots' in scope",
            "        nots.append(note)",
            "/p/Notes/NoteStore.swift:42:9: error: cannot find 'nots' in scope",
            "/p/Notes/View.swift:3:1: warning: unused variable",
            "error: linker command failed with exit code 1",
            "** BUILD FAILED **",
        ]
        .map(str::to_owned)
        .to_vec();
        assert_eq!(
            error_lines(&log),
            vec![
                "/p/Notes/NoteStore.swift:42:9: error: cannot find 'nots' in scope",
                "error: linker command failed with exit code 1"
            ]
        );
    }

    #[test]
    fn finds_the_app_in_build_settings() {
        let settings = r#"[
            {"action": "build", "target": "NotesKit", "buildSettings": {"WRAPPER_EXTENSION": "framework", "TARGET_BUILD_DIR": "/d", "FULL_PRODUCT_NAME": "NotesKit.framework"}},
            {"action": "build", "target": "Notes", "buildSettings": {"WRAPPER_EXTENSION": "app", "TARGET_BUILD_DIR": "/d/Build/Products/Debug-iphonesimulator", "FULL_PRODUCT_NAME": "Notes.app", "PRODUCT_BUNDLE_IDENTIFIER": "com.example.Notes"}}
        ]"#;
        let (app, id) = product_from_settings(settings, "Notes").unwrap();
        assert_eq!(
            app,
            PathBuf::from("/d/Build/Products/Debug-iphonesimulator/Notes.app")
        );
        assert_eq!(id.as_deref(), Some("com.example.Notes"));
        assert_eq!(
            product_from_settings(
                r#"[{"target": "K", "buildSettings": {"WRAPPER_EXTENSION": "framework"}}]"#,
                "K"
            )
            .unwrap_err(),
            "The scheme K does not build an app."
        );
    }

    #[test]
    fn settings_are_read_beside_a_build_only_when_nothing_can_disturb_them() {
        let folder = tether_scratch::folder("beside");
        let project = folder.join("App/Notes.xcodeproj");
        let shared = project.join("xcshareddata/xcschemes");
        let own = project.join("xcuserdata/someone.xcuserdatad/xcschemes");
        let workspace = folder.join("All.xcworkspace");
        for path in [&shared, &own, &workspace, &folder.join("Kit")] {
            std::fs::create_dir_all(path).unwrap();
        }
        let write = |path: PathBuf, text: &str| std::fs::write(path, text).unwrap();
        let list = |locations: &[&str]| {
            let files: String = locations
                .iter()
                .map(|l| format!("<FileRef\n location = \"{l}\"></FileRef>"))
                .collect();
            write(
                workspace.join("contents.xcworkspacedata"),
                &format!("<Workspace version = \"1.0\">{files}</Workspace>"),
            );
        };
        // The answers for the project itself and for the workspace around it.
        let beside = || {
            ["App/Notes.xcodeproj", "All.xcworkspace"].map(|path| {
                ProjectFile::from_path(&folder.join(path))
                    .unwrap()
                    .settings_can_be_read_beside_a_build("Notes")
            })
        };
        let app = "group:App/Notes.xcodeproj";
        list(&[app, "group:Kit"]);
        write(project.join("project.pbxproj"), "// !$*UTF8*$!");
        assert_eq!(beside(), [false, false], "no scheme file");
        write(shared.join("Notes.xcscheme"), "<Scheme/>");
        assert_eq!(beside(), [true, true]);

        list(&["group:Moved/Notes.xcodeproj"]);
        assert_eq!(beside(), [true, false], "a project that is not there");
        list(&[app, "group:Kit"]);
        write(folder.join("Kit/Package.swift"), "");
        assert_eq!(beside(), [true, false], "a package in the workspace");
        list(&[app]);
        for part in [
            "isa = XCRemoteSwiftPackageReference;",
            "lastKnownFileType = \"wrapper.pb-project\";",
        ] {
            write(project.join("project.pbxproj"), part);
            assert_eq!(beside(), [false, false], "{part}");
        }
        write(project.join("project.pbxproj"), "");
        write(own.join("Notes.xcscheme"), "<PreActions>");
        assert_eq!(beside(), [false, false], "a pre-action");
    }

    #[test]
    fn destinations() {
        let mut device = DeviceDescriptor {
            id: "UDID".into(),
            name: "Phone".into(),
            kind: DeviceKind::Simulator,
            platform: DevicePlatform::Ios,
            os_version: "26.3".into(),
            model_name: "iPhone".into(),
            model_identifier: None,
            state: DeviceState::Booted,
            backend_id: "fake".into(),
            unavailability_reason: None,
            simulator: Default::default(),
        };
        assert_eq!(
            destination(&device).unwrap(),
            "platform=iOS Simulator,id=UDID"
        );
        device.kind = DeviceKind::Physical;
        assert_eq!(destination(&device).unwrap(), "platform=iOS,id=UDID");
        device.platform = DevicePlatform::Android;
        assert!(destination(&device).is_err());
    }

    #[test]
    fn derived_data_folders_are_stable_and_distinct() {
        let a = derived_data_folder(Path::new("/p/Notes.xcodeproj"));
        assert_eq!(a, derived_data_folder(Path::new("/p/Notes.xcodeproj")));
        assert_ne!(a, derived_data_folder(Path::new("/q/Notes.xcodeproj")));
        assert!(a.starts_with("Notes-"));
    }

    #[test]
    fn parses_gradle_settings_and_picks_module() {
        let settings = r#"
            rootProject.name = "Sample"
            include(":app", ":feature:home")
            // include(":ignored")
            include ':wear'
        "#;
        let modules = parse_gradle_settings_modules(settings);
        assert_eq!(modules, vec!["app", "feature:home", "wear"]);
        assert_eq!(choose_gradle_module(&modules, None).unwrap(), "app");
        assert_eq!(
            choose_gradle_module(&modules, Some(":wear")).unwrap(),
            "wear"
        );
        assert!(choose_gradle_module(&modules, Some("missing")).is_err());
    }

    #[test]
    fn parses_gradle_output_metadata_and_errors() {
        let meta = r#"{
            "version": 3,
            "applicationId": "com.example.folddemo",
            "variantName": "debug",
            "elements": [{"type": "SINGLE", "outputFile": "app-debug.apk"}]
        }"#;
        assert_eq!(
            parse_gradle_output_metadata(meta),
            Some(("app-debug.apk".into(), "com.example.folddemo".into()))
        );
        assert_eq!(
            extract_gradle_quoted_value(
                "android {\n    defaultConfig {\n        applicationId = \"com.example.demo\"\n    }\n}",
                "applicationId"
            ),
            Some("com.example.demo".into())
        );
        let lines: Vec<String> = [
            "> Task :app:compileDebugKotlin FAILED",
            "e: file:///src/Main.kt:12:5 Unresolved reference: foo",
            "FAILURE: Build failed with an exception.",
            "> Compilation error. See log for more details",
        ]
        .map(str::to_owned)
        .to_vec();
        let errors = gradle_error_lines(&lines);
        assert!(
            errors
                .iter()
                .any(|l| l.contains("Unresolved reference: foo"))
        );
        assert!(errors.iter().any(|l| l.starts_with("FAILURE:")));
    }

    #[test]
    fn discovers_gradle_project_and_apk() {
        let dir = std::env::temp_dir().join(format!("tether-gradle-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let apk_dir = dir.join("app/build/outputs/apk/debug");
        std::fs::create_dir_all(&apk_dir).unwrap();
        std::fs::write(dir.join("settings.gradle.kts"), "include(\":app\")\n").unwrap();
        std::fs::write(
            dir.join("app/build.gradle.kts"),
            "plugins { id(\"com.android.application\") }\n",
        )
        .unwrap();
        std::fs::write(apk_dir.join("app-debug.apk"), b"fake-apk").unwrap();
        std::fs::write(
            apk_dir.join("output-metadata.json"),
            r#"{"applicationId":"com.example.notes","elements":[{"outputFile":"app-debug.apk"}]}"#,
        )
        .unwrap();

        let project = GradleProject::find(&dir).unwrap();
        assert_eq!(project.modules(), vec!["app"]);
        let (apk, id) = find_gradle_apk(&dir.join("app"), "Debug").unwrap();
        assert_eq!(apk, apk_dir.join("app-debug.apk"));
        assert_eq!(id, "com.example.notes");

        // Selecting app/build.gradle.kts walks up to the Gradle root.
        let from_file = GradleProject::find(&dir.join("app/build.gradle.kts")).unwrap();
        assert_eq!(from_file.root, dir);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
