//! Publishes the running and finished `AgentActivity` of one call.

use std::sync::Arc;
use std::time::SystemTime;

use crate::host::{ActivityOutcome, AgentActivity, AgentClient, ServerObserver};

pub struct ActivityRecorder {
    observer: Arc<dyn ServerObserver>,
    activity: AgentActivity,
    started: bool,
    finished: bool,
}

impl ActivityRecorder {
    pub fn new(observer: Arc<dyn ServerObserver>, client: AgentClient, tool: &str) -> Self {
        let activity = AgentActivity {
            id: uuid::Uuid::new_v4().to_string(),
            client,
            tool: tool.to_owned(),
            summary: tool.to_owned(),
            device_id: None,
            started_at: SystemTime::now(),
            finished_at: None,
            outcome: ActivityOutcome::Running,
        };
        Self {
            observer,
            activity,
            started: false,
            finished: false,
        }
    }

    pub fn begin(&mut self, summary: String, device_id: Option<String>) {
        self.activity.summary = summary;
        self.activity.device_id = device_id;
        self.activity.started_at = SystemTime::now();
        self.activity.outcome = ActivityOutcome::Running;
        self.started = true;
        self.observer.activity(self.activity.clone());
    }

    /// Republishes the running activity with a new line, e.g. a build moving to its next step.
    pub fn progress(&mut self, summary: String) {
        if self.started && !self.finished {
            self.activity.summary = summary;
            self.observer.activity(self.activity.clone());
        }
    }

    pub fn finish(&mut self, outcome: ActivityOutcome, summary: Option<String>) {
        if self.finished {
            return;
        }
        if !self.started {
            self.begin(self.activity.summary.clone(), None);
        }
        if let Some(summary) = summary {
            self.activity.summary = summary;
        }
        self.activity.outcome = outcome;
        self.activity.finished_at = Some(SystemTime::now());
        self.finished = true;
        self.observer.activity(self.activity.clone());
    }
}

impl Drop for ActivityRecorder {
    /// A call whose future is dropped (the agent cancelled or went away) still ends in the feed.
    fn drop(&mut self) {
        if self.started && !self.finished {
            self.finish(ActivityOutcome::Failed("Cancelled".into()), None);
        }
    }
}
