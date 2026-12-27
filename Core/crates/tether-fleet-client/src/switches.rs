//! What the person at a computer may allow the fleet beside using its devices. Each is a switch in
//! the list, a word of `--allow`, and whatever turns it on (`G`).

use crate::menu::Row;

pub struct Switch<G> {
    /// Its word in `--allow`, in the record and in `--json`.
    pub word: &'static str,
    pub label: &'static str,
    /// What to know before turning it on.
    pub detail: &'static str,
    pub gives: G,
    /// Whether it means nothing without the first switch of its table.
    pub needs_first: bool,
}

/// What the switches named by `words` give, in the order of the table.
pub fn given<'a, G>(all: &'a [Switch<G>], words: &'a [String]) -> impl Iterator<Item = &'a G> {
    all.iter()
        .filter(|switch| words.iter().any(|word| word == switch.word))
        .map(|switch| &switch.gives)
}

/// The switches as rows of a menu, on where `words` name them.
pub fn rows<G>(all: &[Switch<G>], words: &[String]) -> Vec<Row> {
    all.iter()
        .map(|switch| Row {
            label: switch.label.into(),
            detail: switch.detail.into(),
            on: words.iter().any(|word| word == switch.word),
            needs: switch.needs_first.then_some(0),
        })
        .collect()
}

/// The words of the switches whose `rows` are on.
pub fn chosen<G>(all: &[Switch<G>], rows: &[Row]) -> Vec<String> {
    (all.iter().zip(rows))
        .filter(|(_, row)| row.on)
        .map(|(switch, _)| switch.word.to_owned())
        .collect()
}

/// Reads `--allow`: words separated by commas, or none.
pub fn parse<G>(all: &[Switch<G>], text: &str) -> Result<Vec<String>, String> {
    if text.trim() == "none" {
        return Ok(Vec::new());
    }
    let given: Vec<&str> = text.split(',').map(str::trim).collect();
    if let Some(unknown) = (given.iter()).find(|word| all.iter().all(|one| one.word != **word)) {
        let words: Vec<&str> = all.iter().map(|switch| switch.word).collect();
        return Err(format!(
            "--allow takes {} or none, not \"{unknown}\"",
            words.join(", ")
        ));
    }
    let chosen: Vec<&Switch<G>> = (all.iter())
        .filter(|switch| given.contains(&switch.word))
        .collect();
    let first = all[0].word;
    if let Some(alone) =
        (chosen.iter()).find(|switch| switch.needs_first && !given.contains(&first))
    {
        return Err(format!(
            "--allow {} needs {first} too: --allow {first},{0}",
            alone.word
        ));
    }
    Ok((chosen.iter())
        .map(|switch| switch.word.to_owned())
        .collect())
}
