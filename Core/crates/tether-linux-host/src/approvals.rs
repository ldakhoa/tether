//! The answers to what Tether asks a person about. In order: what `--allow` named, the person at
//! the terminal `tether serve` runs in, and otherwise nobody here, so that the server asks the
//! terminal of the command that made the call, if it has one.
use std::collections::{BTreeSet, VecDeque};
use std::fmt::Write as _;
use std::io::BufRead;
use std::sync::{Arc, Mutex, MutexGuard};

use async_trait::async_trait;
use tether_core::host::{ApprovalDecision, ApprovalProvider, ApprovalRequest};
use tokio::sync::oneshot;

pub struct Approvals {
    state: Mutex<State>,
    /// Shows a question, or what became of it.
    say: Box<dyn Fn(String) + Send + Sync>,
}

struct State {
    /// By [`ApprovalRequest::action_key`].
    allowed: BTreeSet<String>,
    /// Somebody can answer here.
    attended: bool,
    /// The questions nobody has answered, the one on the terminal first.
    open: VecDeque<Question>,
}

struct Question {
    request: ApprovalRequest,
    answer: oneshot::Sender<ApprovalDecision>,
}

impl Approvals {
    pub fn new(
        allowed: BTreeSet<String>,
        attended: bool,
        say: impl Fn(String) + Send + Sync + 'static,
    ) -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(State {
                allowed,
                attended,
                open: VecDeque::new(),
            }),
            say: Box::new(say),
        })
    }

    /// Takes the answers from standard input, until it closes.
    pub fn read_answers(self: &Arc<Self>) {
        // In the background of a shell, a read would stop this process. Without the signal it
        // fails instead, which counts as nobody being here.
        // SAFETY: SIG_IGN is a valid disposition, and nothing else here handles this signal.
        unsafe { libc::signal(libc::SIGTTIN, libc::SIG_IGN) };
        let approvals = self.clone();
        // A thread of its own, as a read from a terminal cannot be stopped.
        std::thread::spawn(move || {
            for line in std::io::stdin().lock().lines() {
                match line {
                    Ok(line) => approvals.answer(line.trim()),
                    Err(_) => break,
                }
            }
            approvals.leave();
        });
    }

    fn answer(&self, typed: &str) {
        let mut state = self.state();
        let Some(first) = state.open.front() else {
            return;
        };
        let decision = match typed {
            "y" => ApprovalDecision::AllowOnce,
            "n" => ApprovalDecision::Deny,
            "a" if may_be_remembered(&first.request) => {
                let key = first.request.action_key.clone();
                state.allowed.insert(key);
                ApprovalDecision::AllowedEarlier
            }
            _ => return (self.say)(asked(&first.request)),
        };
        if let Some(first) = state.open.pop_front() {
            let _ = first.answer.send(decision);
        }
        self.show_next(state);
    }

    /// Answers what an earlier answer now covers, and shows the next question that is left.
    fn show_next(&self, mut state: MutexGuard<'_, State>) {
        while let Some(next) = state.open.pop_front() {
            if next.answer.is_closed() {
                continue;
            }
            if state.covers(&next.request) {
                let _ = next.answer.send(ApprovalDecision::AllowedEarlier);
                continue;
            }
            (self.say)(asked(&next.request));
            state.open.push_front(next);
            return;
        }
    }

    /// The terminal closed: what is still open goes to the terminal of whoever made the call.
    fn leave(&self) {
        let mut state = self.state();
        state.attended = false;
        for question in state.open.drain(..) {
            let _ = question.answer.send(ApprovalDecision::NobodyToAsk);
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

impl State {
    fn covers(&self, request: &ApprovalRequest) -> bool {
        !request.erases_data && self.allowed.contains(&request.action_key)
    }
}

#[async_trait]
impl ApprovalProvider for Approvals {
    async fn decide(&self, request: ApprovalRequest) -> ApprovalDecision {
        let (answer, answered) = oneshot::channel();
        let id = request.id.clone();
        {
            let mut state = self.state();
            if state.covers(&request) {
                return ApprovalDecision::AllowedEarlier;
            }
            if !state.attended {
                return ApprovalDecision::NobodyToAsk;
            }
            if state.open.is_empty() {
                (self.say)(asked(&request));
            }
            state.open.push_back(Question { request, answer });
        }
        // Whoever asked may give up first: their question then leaves the terminal.
        let _withdrawn = Withdrawn {
            approvals: self,
            id,
        };
        answered.await.unwrap_or(ApprovalDecision::NobodyToAsk)
    }
}

struct Withdrawn<'a> {
    approvals: &'a Approvals,
    id: String,
}

impl Drop for Withdrawn<'_> {
    fn drop(&mut self) {
        let mut state = self.approvals.state();
        let Some(place) = state.open.iter().position(|one| one.request.id == self.id) else {
            return;
        };
        state.open.remove(place);
        if place == 0 {
            (self.approvals.say)("That question is no longer open.".into());
            self.approvals.show_next(state);
        }
    }
}

/// Whether the person may answer for the rest of the run.
fn may_be_remembered(request: &ApprovalRequest) -> bool {
    !request.erases_data && !request.asked_every_time
}

/// The question in the terminal. The caller chose parts of it: nothing in it may pass for a line
/// of Tether's own.
fn asked(request: &ApprovalRequest) -> String {
    let mut text = format!(
        "[{}] {}",
        printable(&request.client.name),
        printable(&request.title)
    );
    for line in request.detail.iter().flat_map(|detail| detail.lines()) {
        let _ = write!(text, "\n  {}", printable(line));
    }
    text.push_str(if may_be_remembered(request) {
        " [y/a/n]"
    } else {
        " [y/n]"
    });
    text
}

/// `text` without what could move the cursor or turn the writing direction.
fn printable(text: &str) -> String {
    text.chars()
        .map(|character| match character {
            '\t' => ' ',
            '\u{61c}'
            | '\u{200e}'
            | '\u{200f}'
            | '\u{2028}'..='\u{202e}'
            | '\u{2066}'..='\u{2069}' => char::REPLACEMENT_CHARACTER,
            _ if character.is_control() => char::REPLACEMENT_CHARACTER,
            _ => character,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tether_core::host::AgentClient;

    fn request(key: &str, erases_data: bool) -> ApprovalRequest {
        ApprovalRequest {
            id: uuid(),
            client: AgentClient::new("Test"),
            tool: key.into(),
            title: format!("Run {key}?"),
            detail: Some("one\ntwo\u{1b}[2J".into()),
            device_id: None,
            erases_data,
            asked_every_time: erases_data,
            action_key: key.into(),
            can_stop_asking: false,
        }
    }

    fn uuid() -> String {
        use std::sync::atomic::{AtomicU32, Ordering};
        static NEXT: AtomicU32 = AtomicU32::new(1);
        NEXT.fetch_add(1, Ordering::Relaxed).to_string()
    }

    fn attended(allowed: &[&str]) -> (Arc<Approvals>, Arc<Mutex<Vec<String>>>) {
        let said = Arc::new(Mutex::new(Vec::new()));
        let lines = said.clone();
        let allowed = allowed.iter().map(|key| (*key).to_owned()).collect();
        let approvals = Approvals::new(allowed, true, move |line| lines.lock().unwrap().push(line));
        (approvals, said)
    }

    async fn ask(
        approvals: &Arc<Approvals>,
        request: ApprovalRequest,
    ) -> tokio::task::JoinHandle<ApprovalDecision> {
        let approvals = approvals.clone();
        let asking = tokio::spawn(async move { approvals.decide(request).await });
        tokio::task::yield_now().await;
        asking
    }

    #[tokio::test]
    async fn without_a_terminal_only_what_was_allowed_by_name_runs() {
        let approvals = Approvals::new(["install_app".to_owned()].into(), false, |_| {});
        for (key, erases_data, expected) in [
            ("install_app", false, ApprovalDecision::AllowedEarlier),
            ("uninstall_app", false, ApprovalDecision::NobodyToAsk),
            ("install_app", true, ApprovalDecision::NobodyToAsk),
        ] {
            assert_eq!(approvals.decide(request(key, erases_data)).await, expected);
        }
    }

    #[tokio::test]
    async fn the_person_at_the_terminal_answers_one_question_at_a_time() {
        let (approvals, said) = attended(&[]);
        let first = ask(&approvals, request("install_app", false)).await;
        let second = ask(&approvals, request("erase_device", true)).await;
        let third = ask(&approvals, request("install_app", false)).await;
        assert_eq!(
            *said.lock().unwrap(),
            ["[Test] Run install_app?\n  one\n  two\u{fffd}[2J [y/a/n]"]
        );
        approvals.answer("what?");
        assert!(!first.is_finished());
        approvals.answer("a");
        assert_eq!(first.await.unwrap(), ApprovalDecision::AllowedEarlier);

        // Erasing is never answered for the rest of the run.
        approvals.answer("a");
        assert!(!second.is_finished());
        approvals.answer("n");
        assert_eq!(second.await.unwrap(), ApprovalDecision::Deny);
        assert_eq!(third.await.unwrap(), ApprovalDecision::AllowedEarlier);
    }

    #[tokio::test]
    async fn a_withdrawn_question_makes_room_and_a_closed_terminal_answers_nothing() {
        let (approvals, said) = attended(&[]);
        let first = ask(&approvals, request("install_app", false)).await;
        let second = ask(&approvals, request("uninstall_app", false)).await;
        first.abort();
        assert!(first.await.is_err());
        assert!(
            said.lock()
                .unwrap()
                .last()
                .unwrap()
                .contains("uninstall_app")
        );
        approvals.leave();
        assert_eq!(second.await.unwrap(), ApprovalDecision::NobodyToAsk);
        assert_eq!(
            approvals.decide(request("install_app", false)).await,
            ApprovalDecision::NobodyToAsk
        );
    }
}
