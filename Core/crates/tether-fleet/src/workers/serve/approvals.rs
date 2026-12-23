//! The answers to what Tether asks a person about. Nobody is at this machine, so its operator
//! says in advance what agents may do, with `--allow`, and everything else is refused with a
//! sentence that says so. The rules are those of `tether serve --allow`.
use std::collections::BTreeSet;
use std::sync::Arc;

use async_trait::async_trait;
use tether_core::host::{ApprovalDecision, ApprovalProvider, ApprovalRequest};

use super::events::Output;

/// Browser pairing cannot be remembered as other answers are, but may be named in advance.
const NAMED_ONLY: [&str; 2] = ["start_browser_pairing", "manage_browser_clients"];

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Allowed {
    all: bool,
    names: BTreeSet<String>,
}

impl Allowed {
    /// Reads `install_app,launch_app` or `all`.
    pub fn parse(text: &str) -> Result<Self, String> {
        let mut allowed = Self::default();
        for name in text.split(',').map(str::trim) {
            let valid = !name.is_empty()
                && name
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"_:-".contains(&b));
            if !valid {
                return Err(
                    "--allow expects tool names separated by commas, such as install_app, or all"
                        .into(),
                );
            }
            if name == "all" {
                allowed.all = true;
            } else {
                allowed.names.insert(name.to_owned());
            }
        }
        Ok(allowed)
    }

    /// What the operator said in advance, if it covers the request. Nothing that erases data is
    /// ever covered.
    fn decide(&self, request: &ApprovalRequest) -> Option<ApprovalDecision> {
        if request.erases_data {
            return None;
        }
        if request.asked_every_time {
            let nameable = request.can_stop_asking || NAMED_ONLY.contains(&request.tool.as_str());
            return (nameable && self.names.contains(&request.action_key))
                .then_some(ApprovalDecision::AllowedEarlier);
        }
        if self.names.contains(&request.tool) {
            return Some(ApprovalDecision::AllowedEarlier);
        }
        self.all.then_some(ApprovalDecision::AllowedWithoutAsking)
    }
}

pub struct Approvals {
    pub allowed: Allowed,
    pub output: Arc<Output>,
}

#[async_trait]
impl ApprovalProvider for Approvals {
    async fn decide(&self, request: ApprovalRequest) -> ApprovalDecision {
        let decision = self
            .allowed
            .decide(&request)
            .unwrap_or(ApprovalDecision::NobodyToAsk);
        let word = match decision {
            ApprovalDecision::AllowedEarlier => "allowedEarlier",
            ApprovalDecision::AllowedWithoutAsking => "allowedWithoutAsking",
            _ => "nobody_to_ask",
        };
        self.output.emit(
            "approval",
            &format!("{} approval: {word}", request.tool),
            &[
                ("id", &request.id),
                ("tool", &request.tool),
                ("title", &request.title),
                ("client", &request.client.name),
                ("decision", word),
            ],
        );
        decision
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tether_core::host::AgentClient;

    fn request(tool: &str) -> ApprovalRequest {
        ApprovalRequest {
            id: "1".into(),
            client: AgentClient::new("Test"),
            tool: tool.into(),
            title: "Install Shop on Pixel 9?".into(),
            detail: None,
            device_id: None,
            erases_data: false,
            asked_every_time: false,
            action_key: tool.into(),
            can_stop_asking: false,
        }
    }

    #[tokio::test]
    async fn the_operator_answers_in_advance_and_nobody_answers_the_rest() {
        let (output, lines) = super::super::events::tests::recorded();
        let answer = async |allow: &str, request: ApprovalRequest| {
            let allowed = if allow.is_empty() {
                Allowed::default()
            } else {
                Allowed::parse(allow).unwrap()
            };
            Approvals {
                allowed,
                output: output.clone(),
            }
            .decide(request)
            .await
        };
        use ApprovalDecision::{AllowedEarlier, AllowedWithoutAsking, NobodyToAsk};
        assert_eq!(answer("", request("install_app")).await, NobodyToAsk);
        assert_eq!(
            answer("install_app", request("install_app")).await,
            AllowedEarlier
        );
        assert_eq!(
            answer("install_app", request("terminate_app")).await,
            NobodyToAsk
        );
        assert_eq!(
            answer("all", request("terminate_app")).await,
            AllowedWithoutAsking
        );
        let erase = ApprovalRequest {
            erases_data: true,
            asked_every_time: true,
            ..request("erase_device")
        };
        assert_eq!(answer("all,erase_device", erase).await, NobodyToAsk);
        let script = ApprovalRequest {
            asked_every_time: true,
            can_stop_asking: true,
            action_key: "write_app_file:source".into(),
            ..request("write_app_file")
        };
        assert_eq!(answer("all", script.clone()).await, NobodyToAsk);
        assert_eq!(answer("write_app_file", script.clone()).await, NobodyToAsk);
        assert_eq!(
            answer("write_app_file:source", script).await,
            AllowedEarlier
        );
        let first = lines.lock().unwrap()[0].clone();
        assert_eq!(first["event"], "approval");
        assert_eq!(first["decision"], "nobody_to_ask");
    }

    #[test]
    fn a_list_with_a_gap_is_a_mistake() {
        for wrong in ["", "install_app,", "a,,b", "Install", "a b"] {
            assert!(Allowed::parse(wrong).is_err(), "{wrong:?}");
        }
        assert!(Allowed::parse(" install_app , launch_app").is_ok());
    }
}
