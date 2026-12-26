//! Asking the person at the terminal of the `tether` command that made a call, when the host
//! has nobody to ask.
//!
//! # Who answers a question
//!
//! A call that needs a person (an approval, or `request_user`) goes to the host first: the app's
//! dialog or banner, or the terminal a standalone daemon runs in (`tether serve`). A host with
//! nobody there says so ([`ApprovalDecision::NobodyToAsk`], [`HandoffOutcome::NobodyThere`])
//! instead of answering no. The call then goes to the caller's own terminal, if the connection has
//! one, and otherwise fails with a sentence that starts with [`NOBODY_HERE_PREFIX`], so nobody is
//! ever said to have declined what nobody was asked.
//!
//! # The caller's terminal
//!
//! A connection has a terminal only when its client declared [`CAPABILITY`] under
//! `capabilities.experimental` in `initialize`. The `tether` command declares it only when its
//! standard input and standard error are both a terminal, and it answers [`METHOD`] by asking on
//! `/dev/tty`, after throwing away anything typed before the question appeared. So:
//!
//! - Piped input never answers: a `tether` whose input is a pipe or a file declares nothing.
//! - A tool's arguments never answer: no tool takes an approval argument, and the answer comes
//!   back as the reply to a request the server sends, on the caller's own connection.
//! - Another client cannot answer: the request goes only to the connection that made the call.
//! - An MCP client (an agent connected through `tether-mcp`, say) gets the refusal: the capability
//!   and the method are Tether's own, so a generic client neither declares nor answers them. An
//!   agent that runs `tether` in a subprocess has no terminal there (its standard input is a pipe),
//!   so it gets the refusal too.
//!
//! This keeps an agent from approving its own calls by accident or through the documented
//! commands. It is not a wall against a program that runs as the same user and sets out to
//! impersonate a person (it could equally start its own daemon with `--allow all`).
//!
//! # The wire
//!
//! The request's params are a [`Question`]; the reply's result is an [`Answer`]. A reply that is
//! an error, or that does not parse, counts as nobody there.
//!
//! # A passcode
//!
//! [`Question::Passcode`] is the one question whose answer carries a secret: the passcode a person
//! types, hidden, to unlock an iPhone or iPad. It travels only as the reply on the connection that
//! asked, which is the server's Unix socket: the `tether` command declares no terminal for a server
//! it reaches at a URL, the HTTP bridge of `tether serve` answers every such question with
//! "method not found", and a hub's connections have none. In both programs it is held in a
//! [`Passcode`], whose `Debug` hides it.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use rmcp::RoleServer;
use rmcp::model::{
    ClientResult, CustomNotification, CustomRequest, ServerNotification, ServerRequest,
};
use rmcp::service::{Peer, PeerRequestOptions};
use serde::{Deserialize, Serialize};

use crate::host::Passcode;
#[cfg(doc)]
use crate::host::{ApprovalDecision, HandoffOutcome};

/// The key a client puts under `capabilities.experimental` to say a person at its terminal can
/// answer [`METHOD`].
pub const CAPABILITY: &str = "tether/terminal";

/// The request the server sends such a client to ask its person.
pub const METHOD: &str = "tether/askTerminal";

/// The notification the server sends a connection when a question about one of its calls goes
/// to the host's person (the app's dialog, or the terminal `tether serve` runs in), so the
/// `tether` command can say it is waiting for an answer. A call that is refused, or needs no
/// question, sends nothing. A host that answers by a standing rule is still sent the question,
/// and the notification with it.
pub const ASKING: &str = "tether/asking";

/// The connection a call came in on, told when a question about the call goes out.
#[async_trait]
pub trait CallerNotice: Send + Sync {
    async fn asking(&self);
}

/// Tells over the MCP connection the call came in on.
pub struct PeerNotice {
    peer: Peer<RoleServer>,
}

impl PeerNotice {
    pub fn new(peer: Peer<RoleServer>) -> Arc<Self> {
        Arc::new(Self { peer })
    }
}

#[async_trait]
impl CallerNotice for PeerNotice {
    async fn asking(&self) {
        let notification =
            ServerNotification::CustomNotification(CustomNotification::new(ASKING, None));
        // A client that went away cannot be told, and the question goes out all the same.
        let _ = self.peer.send_notification(notification).await;
    }
}

/// How a failure for want of a person begins, after "Nobody is here to". The `tether` command
/// exits with its own code for it.
pub const NOBODY_HERE_PREFIX: &str = "Nobody is here to ";

/// What to put to the person.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Question {
    /// The same question and details the app's approval sheet shows. Answered yes or no.
    Approve {
        /// The agent that wants it, e.g. "tether-cli".
        client: String,
        /// The tool's name.
        tool: String,
        /// E.g. "Open https://example.com on iPhone 17?"
        title: String,
        detail: Option<String>,
        /// The call erases data or cannot be undone, so it is asked about every time.
        erases_data: bool,
    },
    /// `request_user`: the person does something on the device, then says it is done (yes) or
    /// that they will not (no).
    HandOver {
        client: String,
        /// The device's name, when the call named one.
        device: Option<String>,
        message: String,
    },
    /// The device's passcode, typed without being shown. Answered with [`Answer::passcode`], or
    /// no.
    Passcode {
        client: String,
        /// The device's name.
        device: String,
    },
}

/// The person's answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reply {
    /// Allowed, or done.
    Yes,
    /// Declined.
    No,
}

/// The reply's result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Answer {
    pub answer: Reply,
    /// With a yes to [`Question::Passcode`] only.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "passcode_on_the_wire"
    )]
    pub passcode: Option<Passcode>,
}

impl From<Reply> for Answer {
    fn from(answer: Reply) -> Self {
        Self {
            answer,
            passcode: None,
        }
    }
}

/// The person's answer to [`Question::Passcode`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PasscodeReply {
    Typed(Passcode),
    Declined,
}

impl From<PasscodeReply> for Answer {
    fn from(reply: PasscodeReply) -> Self {
        match reply {
            PasscodeReply::Typed(passcode) => Self {
                answer: Reply::Yes,
                passcode: Some(passcode),
            },
            PasscodeReply::Declined => Reply::No.into(),
        }
    }
}

impl Answer {
    /// The answer to [`Question::Passcode`]; `None` for a yes that brings no passcode.
    fn passcode_reply(self) -> Option<PasscodeReply> {
        match (self.answer, self.passcode) {
            (Reply::Yes, Some(passcode)) => Some(PasscodeReply::Typed(passcode)),
            (Reply::Yes, None) => None,
            (Reply::No, _) => Some(PasscodeReply::Declined),
        }
    }
}

/// [`Passcode`] has no `Serialize` of its own, so this reply is the only place one is written.
mod passcode_on_the_wire {
    use serde::{Deserialize, Deserializer, Serializer, de::Error};

    use crate::host::Passcode;

    pub fn serialize<S: Serializer>(
        passcode: &Option<Passcode>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        match passcode {
            Some(passcode) => serializer.serialize_str(passcode.reveal()),
            None => serializer.serialize_none(),
        }
    }

    /// An error never repeats what was there.
    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<Passcode>, D::Error> {
        let wrong = || {
            D::Error::custom(
                "the passcode must be a string of 1 to 128 characters of a US keyboard",
            )
        };
        match Option::<String>::deserialize(deserializer).map_err(|_| wrong())? {
            Some(text) => Passcode::new(text).map(Some).ok_or_else(wrong),
            None => Ok(None),
        }
    }
}

/// The person at the terminal of the process that made the call.
#[async_trait]
pub trait CallerTerminal: Send + Sync {
    /// The person's reply, or `None` when nobody could be asked after all (the client refused the
    /// request or went away). Dropping the future withdraws the question.
    async fn ask(&self, question: Question) -> Option<Reply>;

    /// Asks for the passcode of `device`, for `client`, as [`Question::Passcode`]. `None` as in
    /// [`CallerTerminal::ask`], and from a terminal that has no hidden entry.
    async fn ask_passcode(&self, client: String, device: String) -> Option<PasscodeReply> {
        let _ = (client, device);
        None
    }
}

/// Asks over the MCP connection the call came in on.
pub struct PeerTerminal {
    peer: Peer<RoleServer>,
}

impl PeerTerminal {
    pub fn new(peer: Peer<RoleServer>) -> Arc<Self> {
        Arc::new(Self { peer })
    }

    async fn put(&self, question: Question) -> Option<Answer> {
        let params = serde_json::to_value(&question).ok()?;
        let request = ServerRequest::CustomRequest(CustomRequest::new(METHOD, Some(params)));
        // The server's own approval timeout bounds the wait; this only keeps rmcp from giving up
        // first.
        let options = PeerRequestOptions::with_timeout(Duration::from_secs(24 * 60 * 60));
        let handle = self
            .peer
            .send_request_with_option(request, options)
            .await
            .ok()?;
        match handle.await_response().await.ok()? {
            ClientResult::CustomResult(result) => serde_json::from_value(result.0).ok(),
            _ => None,
        }
    }
}

#[async_trait]
impl CallerTerminal for PeerTerminal {
    async fn ask(&self, question: Question) -> Option<Reply> {
        self.put(question).await.map(|answer| answer.answer)
    }

    async fn ask_passcode(&self, client: String, device: String) -> Option<PasscodeReply> {
        self.put(Question::Passcode { client, device })
            .await?
            .passcode_reply()
    }
}

/// Whether an `initialize` request's capabilities declare [`CAPABILITY`].
pub fn declared(capabilities: &rmcp::model::ClientCapabilities) -> bool {
    capabilities
        .experimental
        .as_ref()
        .is_some_and(|experimental| experimental.contains_key(CAPABILITY))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_wire_format_is_stable() {
        let question = Question::Approve {
            client: "tether-cli".into(),
            tool: "open_url".into(),
            title: "Open https://example.com on Test iPhone?".into(),
            detail: Some("tether-cli wants to open this URL.".into()),
            erases_data: false,
        };
        assert_eq!(
            serde_json::to_value(&question).unwrap(),
            json!({"kind": "approve", "client": "tether-cli", "tool": "open_url",
                   "title": "Open https://example.com on Test iPhone?",
                   "detail": "tether-cli wants to open this URL.", "erases_data": false})
        );
        let answer: Answer = serde_json::from_value(json!({"answer": "yes"})).unwrap();
        assert_eq!(answer.answer, Reply::Yes);
        assert!(serde_json::from_value::<Answer>(json!({"answer": "always"})).is_err());
        // A plain answer carries no other field.
        assert_eq!(
            serde_json::to_value(Answer::from(Reply::Yes)).unwrap(),
            json!({"answer": "yes"})
        );
    }

    #[test]
    fn a_passcode_travels_only_in_its_own_answer_and_is_never_shown() {
        let question = Question::Passcode {
            client: "tether-cli".into(),
            device: "Test iPhone".into(),
        };
        let wire = json!({"kind": "passcode", "client": "tether-cli", "device": "Test iPhone"});
        assert_eq!(serde_json::to_value(&question).unwrap(), wire);
        assert_eq!(serde_json::from_value::<Question>(wire).unwrap(), question);

        let typed = PasscodeReply::Typed(Passcode::new("482913").unwrap());
        assert!(!format!("{typed:?}").contains("482913"));
        let answer = Answer::from(typed.clone());
        assert!(!format!("{answer:?}").contains("482913"));
        let wire = json!({"answer": "yes", "passcode": "482913"});
        assert_eq!(serde_json::to_value(&answer).unwrap(), wire);
        let read: Answer = serde_json::from_value(wire).unwrap();
        assert_eq!(read.passcode_reply(), Some(typed));

        let declined = Answer::from(PasscodeReply::Declined);
        assert_eq!(
            serde_json::to_value(&declined).unwrap(),
            json!({"answer": "no"})
        );
        assert_eq!(declined.passcode_reply(), Some(PasscodeReply::Declined));
        // A yes without a passcode is not an answer to this question.
        assert_eq!(Answer::from(Reply::Yes).passcode_reply(), None);

        for wrong in [json!(""), json!("48291é"), json!(482913), json!(["482913"])] {
            let error =
                serde_json::from_value::<Answer>(json!({"answer": "yes", "passcode": wrong}))
                    .unwrap_err()
                    .to_string();
            assert!(!error.contains("4829"), "{error}");
        }
    }

    #[test]
    fn only_the_experimental_key_declares_a_terminal() {
        let parse = |value: serde_json::Value| {
            declared(&serde_json::from_value::<rmcp::model::ClientCapabilities>(value).unwrap())
        };
        assert!(parse(json!({"experimental": {"tether/terminal": {}}})));
        assert!(!parse(json!({})));
        // A client that can show MCP elicitation forms is an agent's client, not a terminal.
        assert!(!parse(json!({"elicitation": {}})));
        assert!(!parse(json!({"experimental": {"other": {}}})));
    }
}
