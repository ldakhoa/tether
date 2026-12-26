//! `"sandbox"` of a target: its simulators run in a sandbox of macOS, which keeps their apps from
//! this account's files and from the other programs of the Mac. The worker applies it, checks
//! every start and never offers a device that is not inside. Here is what the workers file says
//! about it and what an operator reads when it did not work.
use std::path::{Path, PathBuf};

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Value, json};
use tether_hub_link::lease::port_list::PortList;

/// The most ports one sandbox takes together: each is a rule of its own in its profile.
pub const MOST_PORTS: usize = 1024;
/// The library that puts a simulator into its sandbox. It is installed with the `tether` command.
const LIBRARY: &str = "TetherSimSandbox.dylib";
const FORM: &str = "sandbox takes true, or the ports of this Mac's localhost that apps may reach, \
                    such as {\"ports\": [8081, \"3000-3010\"]}";

/// `true`, or the ports of this Mac's `localhost` that apps in the simulator reach.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Sandbox {
    pub ports: PortList,
}

/// Between the baseline and the sandbox in the recipe of a slot's record.
const MARK: &str = "+sandbox=";

/// What the recipe of a slot's record says for a target with this sandbox.
pub fn recipe(baseline: &str, sandbox: &Sandbox) -> String {
    format!("{baseline}{MARK}{}", sandbox.list())
}

/// The baseline in the recipe of a slot's record.
pub fn baseline(recipe: &str) -> &str {
    recipe.split_once(MARK).map_or(recipe, |(name, _)| name)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Named {
    ports: PortList,
}

impl Sandbox {
    /// The options its worker starts with.
    pub fn arguments(&self) -> Vec<String> {
        let mut arguments = vec!["--fleet-simulator-sandbox".to_owned()];
        if self.ports.count() > 0 {
            arguments.extend(["--fleet-simulator-sandbox-ports".into(), self.list()]);
        }
        arguments
    }

    /// The ports as an option takes them. Empty for none.
    pub fn list(&self) -> String {
        if self.ports.count() == 0 {
            String::new()
        } else {
            self.ports.to_string().replace(' ', "")
        }
    }
}

impl Serialize for Sandbox {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        if self.ports.count() == 0 {
            true.serialize(serializer)
        } else {
            json!({"ports": self.ports}).serialize(serializer)
        }
    }
}

/// Reads the field: `false` is the same as leaving it out.
pub fn read<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<Sandbox>, D::Error> {
    use serde::de::Error;
    match Value::deserialize(deserializer)? {
        Value::Bool(on) => Ok(on.then(Sandbox::default)),
        value @ Value::Object(_) => {
            let named: Named = serde_json::from_value(value).map_err(D::Error::custom)?;
            Ok(Some(Sandbox { ports: named.ports }))
        }
        _ => Err(D::Error::custom(FORM)),
    }
}

/// The reason a worker gave for not offering its simulator, when it is one about the sandbox:
/// `sandbox_` and a word. Anything else is dropped, so nothing a worker writes becomes text here.
pub fn reason(text: Option<&str>) -> Option<String> {
    let text = text?;
    let word = text.strip_prefix("sandbox_")?;
    (!word.is_empty()
        && text.len() <= 32
        && word.bytes().all(|b| b.is_ascii_lowercase() || b == b'_'))
    .then(|| text.to_owned())
}

/// What a [`reason`] says, as one sentence.
pub fn sentence(reason: &str) -> &'static str {
    match reason.strip_prefix("sandbox_").unwrap_or(reason) {
        "library_missing" => {
            "The library of the simulator sandbox is not next to the tether command, so no \
             simulator is offered. Install Tether again."
        }
        "no_compiler" => {
            "This macOS does not take the profile of the simulator sandbox, so no simulator is \
             offered."
        }
        "too_many_ports" => {
            "The simulator sandbox names more than 1024 ports, so no simulator is offered."
        }
        "unusable_folder" => {
            "The simulator sandbox could not use the folders of the device, so it was not offered."
        }
        "process_outside" => {
            "The simulator had a process outside its sandbox, so it was stopped and is not offered."
        }
        "no_process" => {
            "The processes of the simulator could not be found to check its sandbox, so it was \
             not offered."
        }
        "test_not_run" => {
            "The test inside the simulator sandbox did not run, so the simulator was not offered."
        }
        "test_reached" => {
            "A test inside the simulator reached something of this Mac that its sandbox has to \
             refuse, so it was not offered."
        }
        "test_failed" => {
            "The simulator could not use its own files inside its sandbox, so it was not offered."
        }
        _ => "The simulator was not in its sandbox, so it was not offered.",
    }
}

/// What this Mac lacks for the sandbox, as a [`reason`]: the library beside the program that
/// starts the workers, or what makes a profile. A worker looks for both again and starts nothing
/// without them.
pub fn missing(program: &Path) -> Option<&'static str> {
    if !library(program).is_some_and(|path| path.is_file()) {
        Some("sandbox_library_missing")
    } else if !compiles() {
        Some("sandbox_no_compiler")
    } else {
        None
    }
}

/// Beside the program itself, not beside a link to it; in Tether.app with its other resources.
fn library(program: &Path) -> Option<PathBuf> {
    let program = program.canonicalize().ok()?;
    let folder = program.parent()?;
    let resources = folder.parent()?.join("Resources").join(LIBRARY);
    let beside = folder.join(LIBRARY);
    Some(if resources.is_file() {
        resources
    } else {
        beside
    })
}

/// Whether macOS still has the functions that make a profile. Nothing documents them.
#[cfg(target_os = "macos")]
fn compiles() -> bool {
    // SAFETY: both names are constant C strings. The library is macOS's own, already loaded by
    // the loader for other programs, and nothing in it is called.
    unsafe {
        let library = libc::dlopen(c"/usr/lib/libsandbox.1.dylib".as_ptr(), libc::RTLD_LAZY);
        !library.is_null() && !libc::dlsym(library, c"sandbox_compile_string".as_ptr()).is_null()
    }
}

#[cfg(not(target_os = "macos"))]
fn compiles() -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reason_is_a_short_word_about_the_sandbox() {
        assert_eq!(
            reason(Some("sandbox_process_outside")).as_deref(),
            Some("sandbox_process_outside")
        );
        for bad in [
            None,
            Some("service_not_answering"),
            Some("sandbox_"),
            Some("sandbox_/Users/someone"),
            Some("sandbox_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"),
        ] {
            assert_eq!(reason(bad), None, "{bad:?}");
        }
        // A later worker may have another word.
        assert!(sentence("sandbox_something_new").contains("not in its sandbox"));
        assert!(sentence("sandbox_library_missing").contains("Install Tether again"));
    }

    #[test]
    fn the_baseline_of_a_record_is_found_with_and_without_a_sandbox() {
        let sandbox = Sandbox {
            ports: PortList::parse("8081, 3000-3010").unwrap(),
        };
        let recipe = recipe("phone@1#abc", &sandbox);
        assert_eq!(recipe, "phone@1#abc+sandbox=8081,3000-3010");
        assert_eq!(baseline(&recipe), "phone@1#abc");
        assert_eq!(baseline("phone@1#abc"), "phone@1#abc");
    }

    #[test]
    fn the_library_is_looked_for_beside_the_program_a_link_leads_to() {
        let root = tempfile::tempdir().unwrap();
        let (real, linked) = (root.path().join("real/bin"), root.path().join("linked"));
        std::fs::create_dir_all(&real).unwrap();
        std::fs::create_dir(&linked).unwrap();
        std::fs::write(real.join("tether"), b"").unwrap();
        let program = linked.join("tether");
        assert_eq!(missing(&program), Some("sandbox_library_missing"));
        std::os::unix::fs::symlink(real.join("tether"), &program).unwrap();
        // One beside the link does not count: the worker would not load it.
        std::fs::write(linked.join(LIBRARY), b"").unwrap();
        assert_eq!(missing(&program), Some("sandbox_library_missing"));
        std::fs::write(real.join(LIBRARY), b"").unwrap();
        assert_ne!(missing(&program), Some("sandbox_library_missing"));
        std::fs::remove_file(real.join(LIBRARY)).unwrap();
        std::fs::create_dir(root.path().join("real/Resources")).unwrap();
        std::fs::write(root.path().join("real/Resources").join(LIBRARY), b"").unwrap();
        assert_ne!(missing(&program), Some("sandbox_library_missing"));
    }
}
