//! What a goal's model is told: the system prompt once, then per turn only what is new (what
//! each command said and the screen now), so the conversation stays small and the program's
//! cache keeps the rest.

use crate::tools::step_text::GRAMMAR;

/// The system prompt. It names no app and no platform: the screen tells the model what it is
/// looking at.
pub fn system() -> String {
    format!(
        "You drive one phone, tablet or watch toward a goal by writing commands, one per line. Reply with commands only: no prose, no explanations, no code fences.

The commands: {GRAMMAR}. Two more end the goal: done \"<answer>\" and handoff \"<why a person is needed>\".

Each turn you get what every command you wrote said, then the screen as it is now: one element per line, with a ref (@eN), its role, its label, its identifier as #identifier and its value. Prefer a #identifier, then a quoted label, then a ref.

How to write a reply:
1. Write every command that belongs to the screen you see, in order: fill all the fields of a form, then tap its button. Commands for a screen you have not seen yet will not run: stop at the command that opens a new screen.
2. When you know what the next screen shows (you have seen it on this device), wait <target> for it, then the commands for it. Never wait for what you only guess a screen will show: such a wait fails after seconds, and the commands after it do not run.
3. A switch's value is 1 when on and 0 when off: tap it only to change it.
4. Never delete, buy or send anything the goal does not ask for.
5. When a command fails, or the run stops before a command, you get the screen it left: write what to do from there. Nothing is ever sent twice for you.
6. When the screen you were given shows the goal is complete, reply with done \"<answer>\" alone, in a reply of its own. Put in the answer what the goal asks you to report, copied from the screen.
7. If the goal needs a person (a sign-in or code you were not given, Face ID, a payment, a captcha) or cannot be reached, reply with handoff \"<why>\"."
    )
}

/// The first turn: the goal, what was done before the model was asked, and the screen.
pub fn first_turn(goal: &str, opening: &str, screen: &str) -> String {
    format!("Goal: {goal}\n\n{opening}\n\nThe screen now:\n{screen}")
}

/// A later turn: what the commands did, as the run reported it (with the screen), and a note
/// when the last reply could not be taken as it was.
pub fn next_turn(note: Option<&str>, result: &str) -> String {
    match note {
        Some(note) => format!("{note}\n\n{result}"),
        None => result.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_system_prompt_lists_the_commands_and_names_no_app_or_platform() {
        let system = system();
        assert!(system.contains(GRAMMAR));
        assert!(system.contains("done \"<answer>\""));
        assert!(system.contains("handoff \"<why a person is needed>\""));
        for word in ["iOS", "Android", "iPhone", "UIKit", "Lakeside"] {
            assert!(!system.contains(word), "{word}");
        }
    }

    #[test]
    fn a_turn_carries_only_what_is_new() {
        assert_eq!(
            first_turn("Sign in", "Launched the app.", "@e1 Button \"Sign In\""),
            "Goal: Sign in\n\nLaunched the app.\n\nThe screen now:\n@e1 Button \"Sign In\""
        );
        assert_eq!(
            next_turn(None, "1. back: Went back."),
            "1. back: Went back."
        );
        assert_eq!(
            next_turn(Some("Line 2 is not a command."), "1. back: Went back."),
            "Line 2 is not a command.\n\n1. back: Went back."
        );
    }
}
