//! Publishes the running and finished `AgentActivity` of one call.

use std::sync::Arc;
use std::time::SystemTime;

use crate::host::{ActivityOutcome, AgentActivity, AgentClient, ServerObserver};

pub struct ActivityRecorder {
    observer: Arc<dyn ServerObserver>,
    activity: AgentActivity,
    /// Said after the summary on every publish, e.g. why no question was asked.
    note: Option<String>,
    started: bool,
    finished: bool,
    /// Publishes nothing ([`ActivityRecorder::unlisted`]).
    unlisted: bool,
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
            note: None,
            started: false,
            finished: false,
            unlisted: false,
        }
    }

    /// Keeps the call out of the activity list: for a status the browser page reads on its own,
    /// again and again, which nobody asked for and which changes nothing.
    pub fn unlisted(mut self) -> Self {
        self.unlisted = true;
        self
    }

    pub fn begin(&mut self, summary: String, device_id: Option<String>) {
        self.activity.summary = summary;
        self.activity.device_id = device_id;
        self.activity.started_at = SystemTime::now();
        self.activity.outcome = ActivityOutcome::Running;
        self.started = true;
        self.publish();
    }

    /// Adds a note after the summary ("allowed by an earlier choice"), in what is shown now
    /// and in every later line of this call.
    pub fn note(&mut self, note: impl Into<String>) {
        self.note = Some(note.into());
        if self.started {
            self.publish();
        }
    }

    fn publish(&self) {
        if self.unlisted {
            return;
        }
        let mut shown = self.activity.clone();
        if let Some(note) = &self.note {
            shown.summary = format!("{} · {note}", shown.summary);
        }
        self.observer.activity(shown);
    }

    /// Republishes the running activity with a new line, e.g. a build moving to its next step.
    pub fn progress(&mut self, summary: String) {
        if self.started && !self.finished {
            self.activity.summary = summary;
            self.publish();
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
        self.publish();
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
