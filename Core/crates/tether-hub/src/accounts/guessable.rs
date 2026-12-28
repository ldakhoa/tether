//! The passwords that are tried first against any sign-in.
//!
//! A wrong password makes the next try wait (`SignIns`), which leaves whoever guesses a few
//! hundred tries a day for one account from each address they have. Those go to what people
//! choose most: a common word, alone or with a few digits around it; one character or one group,
//! repeated; and a run along the keyboard, the alphabet or the digits. No account may have one
//! of these.
//!
//! What this finds is a slip, not every weak password. It knows a short list of English words
//! and nothing about the person: not their name, their address or their team's.

/// What a person is told about a password this refuses.
pub(super) const REFUSAL: &str = "That password is one of the first anyone would try. \
    Choose one that is not a common word, a repeat, or a run of keys, letters or digits.";

/// Words people use as passwords: alone, two in a row, or with digits and signs around them.
const WORDS: &[&str] = &[
    // What it is, and what it is for.
    "password",
    "passwords",
    "passwort",
    "passwd",
    "passcode",
    "passphrase",
    "pass",
    "secret",
    "secure",
    "security",
    "private",
    "login",
    "logon",
    "signin",
    "access",
    "enter",
    "letmein",
    "welcome",
    "hello",
    "changeme",
    "change",
    "default",
    "temp",
    "temporary",
    "test",
    "tester",
    "testing",
    "demo",
    "sample",
    "example",
    // Who it belongs to.
    "admin",
    "administrator",
    "root",
    "superuser",
    "sysadmin",
    "system",
    "server",
    "manager",
    "master",
    "owner",
    "guest",
    "user",
    "username",
    "staff",
    "team",
    "office",
    "company",
    "work",
    // What a fleet is about.
    "tether",
    "fleet",
    "hub",
    "device",
    "devices",
    "simulator",
    "emulator",
    "iphone",
    "ipad",
    "android",
    "apple",
    "xcode",
    "mac",
    "macbook",
    "mobile",
    "phone",
    "developer",
    "dev",
    "viewer",
    "lab",
    // Favourites everywhere.
    "iloveyou",
    "loveyou",
    "love",
    "lovely",
    "sunshine",
    "princess",
    "dragon",
    "monkey",
    "shadow",
    "football",
    "baseball",
    "basketball",
    "soccer",
    "hockey",
    "freedom",
    "whatever",
    "trustno",
    "computer",
    "internet",
    "network",
    "killer",
    "hunter",
    "ranger",
    "ginger",
    "pepper",
    "cheese",
    "cookie",
    "banana",
    "orange",
    "purple",
    "silver",
    "flower",
    "angel",
    "tiger",
    "happy",
    "lucky",
    "magic",
    "ninja",
    "star",
    "super",
    // With the year behind them.
    "spring",
    "summer",
    "autumn",
    "winter",
    "january",
    "february",
    "march",
    "april",
    "june",
    "july",
    "august",
    "september",
    "october",
    "november",
    "december",
];

/// The rows of a keyboard, the ways down and across it, the alphabet and the digits. A run
/// follows one of them, forwards or backwards.
const LINES: &[&str] = &[
    "abcdefghijklmnopqrstuvwxyz",
    "01234567890",
    "qwertyuiop",
    "asdfghjkl",
    "zxcvbnm",
    "azertyuiop",
    "qsdfghjklm",
    "wxcvbn",
    "qwertzuiop",
    "yxcvbnm",
    "1qaz2wsx3edc4rfv5tgb6yhn7ujm8ik9ol0p",
    "qazwsxedcrfvtgbyhnujmikolp",
    "1q2w3e4r5t6y7u8i9o0p",
    "q1w2e3r4t5y6u7i8o9p0",
];

/// How many digits and signs before or after a word still leave it a word: `Welcome@2026!`.
const AROUND: usize = 6;

/// Whether `password` is one of those tried first.
pub(super) fn tried_first(password: &str) -> bool {
    let text: Vec<char> = password.chars().flat_map(char::to_lowercase).collect();
    // A character or two in front of a pattern or behind it hides nothing: `a1234567`.
    let ends = [(0, 0), (1, 0), (0, 1), (2, 0), (1, 1), (0, 2)];
    let patterned = ends.iter().any(|(front, back)| {
        text.len() >= front + back + 6 && pattern(&text[*front..text.len() - back])
    });
    if patterned {
        return true;
    }
    // Nor do digits and signs around a word or a short pattern: `Password1!`, `Abc@1234`.
    let letter = |c: &char| c.is_alphabetic();
    let (Some(first), Some(last)) = (text.iter().position(letter), text.iter().rposition(letter))
    else {
        return false;
    };
    let (before, core, after) = (&text[..first], &text[first..=last], &text[last + 1..]);
    let plain = |part: &[char]| part.len() <= AROUND || pattern(part);
    (words(core) || (core.len() >= 3 && pattern(core))) && plain(before) && plain(after)
}

/// A repeat, or runs one after another.
fn pattern(text: &[char]) -> bool {
    repeated(text) || runs(text)
}

/// One character or one group, over and over: `aaaaaaaa`, `abcabcabc`, `passpass`.
fn repeated(text: &[char]) -> bool {
    (1..=text.len() / 2).any(|group| {
        text.len().is_multiple_of(group) && text.chunks(group).all(|chunk| chunk == &text[..group])
    })
}

/// Runs of three or more, one after another, and nothing else: `qwerty123`, `1qaz2wsx`,
/// `aaa111`.
fn runs(text: &[char]) -> bool {
    // Whether the characters before each place are runs.
    let mut reached = vec![false; text.len() + 1];
    reached[0] = true;
    for start in 0..text.len() {
        if !reached[start] {
            continue;
        }
        let longest = run(&text[start..]);
        if longest >= 3 {
            reached[start + 3..=start + longest].fill(true);
        }
    }
    reached[text.len()]
}

/// How many characters at the start of `text`, which is not empty, are one run: the same
/// character, or neighbours on one of the lines.
fn run(text: &[char]) -> usize {
    let same = text.iter().take_while(|c| **c == text[0]).count();
    let along = LINES.iter().flat_map(|line| {
        let line = line.as_bytes();
        let forwards = (0..line.len()).map(move |from| follows(text, line[from..].iter()));
        let backwards = (0..line.len()).map(move |from| follows(text, line[..=from].iter().rev()));
        forwards.chain(backwards)
    });
    along.fold(same, usize::max)
}

/// How many characters at the start of `text` are the ones `line` gives, in its order.
fn follows<'a>(text: &[char], line: impl Iterator<Item = &'a u8>) -> usize {
    text.iter()
        .zip(line)
        .take_while(|(c, key)| **c == char::from(**key))
        .count()
}

/// Whether `text` is one of the words, or two of them in a row, also when digits and signs stand
/// in for letters: `p@ssw0rd`, `adminpassword`.
fn words(text: &[char]) -> bool {
    let text: Vec<char> = text.iter().map(|c| letter_for(*c)).collect();
    let word = |part: &[char]| {
        WORDS.iter().any(|word| {
            word.len() == part.len() && word.chars().map(letter_for).eq(part.iter().copied())
        })
    };
    word(&text) || (1..text.len()).any(|at| word(&text[..at]) && word(&text[at..]))
}

/// The letter that a digit or a sign is written for. `l` and `i` count as one letter, because
/// `1` and `!` stand for either.
fn letter_for(c: char) -> char {
    match c {
        '0' => 'o',
        '1' | '!' | '|' | 'l' => 'i',
        '3' => 'e',
        '4' | '@' => 'a',
        '5' | '$' => 's',
        '7' | '+' => 't',
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_common_words_with_digits_around_them_or_in_them() {
        for password in [
            "password",
            "Password1",
            "P@ssw0rd!",
            "passw0rd2026",
            "2026welcome",
            "Welcome@123",
            "letmein1",
            "l3tm31n!!",
            "iloveyou",
            "trustno1",
            "AdminPassword",
            "testuser1",
            "tether2026",
            "Summer2026!",
            "admin123456",
        ] {
            assert!(tried_first(password), "{password}");
        }
    }

    #[test]
    fn finds_repeats_and_runs_along_the_keyboard_the_alphabet_and_the_digits() {
        for password in [
            "12345678",
            "1234567890",
            "0987654321",
            "87654321",
            "12344321",
            "abcdefgh",
            "abcd1234",
            "Abc@1234",
            "a1234567",
            "1234567a",
            "Aa123456",
            "11111111",
            "aaaaaaaa",
            "aaa111bbb",
            "abcabcabc",
            "12341234",
            "passpass",
            "adminadmin",
            "qwertyuiop",
            "qwerty123",
            "Qwerty2026!",
            "asdfghjkl",
            "asdfjkl;",
            "zxcvbnm123",
            "azertyuiop",
            "1qaz2wsx",
            "zaq12wsx",
            "1q2w3e4r",
            "qazwsxedc",
        ] {
            assert!(tried_first(password), "{password}");
        }
    }

    #[test]
    fn leaves_other_passwords_alone() {
        for password in [
            "correct horse battery",
            "a new test password",
            "welcome to the jungle",
            "dragonmonkeyshadow",
            "x9$k2!m4",
            "K7#mQ2!x",
            "9#4$7!2a",
            "tr0ub4dor&3",
            "Ivy-covered-wall-7",
            "password#9$2!7^4xQ",
            "admin-9f3k2m",
            "xy1234zw",
            "19901231",
            "пароль-длинный",
            "über-geheim-7",
            // What the checks of a hub make for themselves.
            "3f9a61c07be2d45819aa0c6f72d3e5b1904c",
        ] {
            assert!(!tried_first(password), "{password}");
        }
    }

    #[test]
    fn tells_the_longest_passwords_apart_too() {
        assert!(tried_first(&"a".repeat(1024)));
        assert!(tried_first(&"1q2w3e4r".repeat(128)));
        assert!(tried_first(&format!("{}!", "qwerty".repeat(170))));
        // Thirteen letters that follow no line, over and over, and cut off in the middle.
        let mixed: String = (0..1024_u32)
            .map(|at| char::from(b'a' + ((at * at + 7 * at) % 26) as u8))
            .collect();
        assert!(!tried_first(&mixed));
    }
}
