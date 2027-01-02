//! The answers to what Tether asks a person about. This host has no window, so `--allow` answers
//! ahead of time, and the server puts every other question to the caller's own terminal.
use std::collections::BTreeSet;

use async_trait::async_trait;
use tether_core::host::{ApprovalDecision, ApprovalProvider, ApprovalRequest};

pub struct Approvals {
    /// By [`ApprovalRequest::action_key`].
    pub allowed: BTreeSet<String>,
}

#[async_trait]
impl ApprovalProvider for Approvals {
    async fn decide(&self, request: ApprovalRequest) -> ApprovalDecision {
        if !request.erases_data && self.allowed.contains(&request.action_key) {
            ApprovalDecision::AllowedEarlier
        } else {
            ApprovalDecision::NobodyToAsk
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tether_core::host::AgentClient;

    #[tokio::test]
    async fn only_what_was_allowed_by_name_runs_and_nothing_that_erases_data() {
        let approvals = Approvals {
            allowed: ["install_app".to_owned()].into(),
        };
        let ask = async |key: &str, erases_data: bool| {
            approvals
                .decide(ApprovalRequest {
                    id: "1".into(),
                    client: AgentClient::new("Test"),
                    tool: key.into(),
                    title: "Install Notes?".into(),
                    detail: None,
                    device_id: None,
                    erases_data,
                    asked_every_time: erases_data,
                    action_key: key.into(),
                    can_stop_asking: false,
                })
                .await
        };
        assert_eq!(
            ask("install_app", false).await,
            ApprovalDecision::AllowedEarlier
        );
        assert_eq!(
            ask("uninstall_app", false).await,
            ApprovalDecision::NobodyToAsk
        );
        assert_eq!(
            ask("install_app", true).await,
            ApprovalDecision::NobodyToAsk
        );
    }
}
