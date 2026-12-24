//! Reads server-sent events as they arrive.

/// The longest event, and the longest single line.
const LONGEST: usize = 64 * 1024;
/// The longest ID that is kept: it goes back to the hub in a header.
const LONGEST_ID: usize = 256;

/// The stream sent an event longer than any the hub writes.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct TooLong;

/// What of a stream has been read. Everything it keeps is bounded.
#[derive(Default)]
pub(crate) struct Reader {
    line: Vec<u8>,
    data: Option<String>,
    /// The ID of the event that is being read. It counts once the event is complete.
    next: Option<String>,
    id: Option<String>,
}

impl Reader {
    /// The ID a listener goes on from, as far as the stream said one.
    pub fn id(&self) -> Option<&str> {
        self.id.as_deref()
    }

    /// Takes the next bytes and gives the data of every event they complete, each with the ID to
    /// go on from once it is dealt with.
    pub fn take(&mut self, bytes: &[u8]) -> Result<Vec<(String, Option<String>)>, TooLong> {
        let mut events = Vec::new();
        for byte in bytes {
            if *byte != b'\n' {
                if self.line.len() == LONGEST {
                    return Err(TooLong);
                }
                self.line.push(*byte);
                continue;
            }
            let line = std::mem::take(&mut self.line);
            let line = String::from_utf8_lossy(line.strip_suffix(b"\r").unwrap_or(&line));
            if line.is_empty() {
                self.id.clone_from(&self.next);
                if let Some(data) = self.data.take() {
                    events.push((data, self.id.clone()));
                }
                continue;
            }
            let (name, value) = line.split_once(':').unwrap_or((&line, ""));
            let value = value.strip_prefix(' ').unwrap_or(value);
            match name {
                "data" => {
                    let data = self.data.get_or_insert_default();
                    if data.len() + value.len() >= LONGEST {
                        return Err(TooLong);
                    }
                    if !data.is_empty() {
                        data.push('\n');
                    }
                    data.push_str(value);
                }
                "id" if value.len() <= LONGEST_ID
                    && value.bytes().all(|b| b.is_ascii_graphic()) =>
                {
                    self.next = (!value.is_empty()).then(|| value.to_owned());
                }
                // A comment, a name or a wait: nothing here is chosen by them.
                _ => {}
            }
        }
        Ok(events)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(data: &str, id: Option<&str>) -> (String, Option<String>) {
        (data.to_owned(), id.map(str::to_owned))
    }

    #[test]
    fn events_are_read_however_they_are_cut() {
        let text =
            b":\nid: a:1\n\nid: a:2\ndata: {\"n\":1}\n\ndata: one\r\ndata: two\r\n\r\nretry: 5\n\n";
        for size in [1, 3, 7, text.len()] {
            let mut reader = Reader::default();
            let read: Vec<_> = (text.chunks(size))
                .flat_map(|chunk| reader.take(chunk).unwrap())
                .collect();
            assert_eq!(
                read,
                [
                    event("{\"n\":1}", Some("a:2")),
                    event("one\ntwo", Some("a:2"))
                ],
                "{size}"
            );
        }
    }

    #[test]
    fn a_heartbeat_moves_the_place_to_go_on_from() {
        let mut reader = Reader::default();
        assert_eq!(reader.id(), None);
        assert_eq!(reader.take(b":\nid: a:7\n"), Ok(vec![]));
        assert_eq!(reader.id(), None, "the event may still be cut off");
        assert_eq!(reader.take(b"\n"), Ok(vec![]));
        assert_eq!(reader.id(), Some("a:7"));
        // An ID that could not go into a header again is not taken.
        for id in ["x".repeat(LONGEST_ID + 1), "a 8".into(), "é".into()] {
            let text = format!("id: {id}\n\n");
            assert_eq!(reader.take(text.as_bytes()), Ok(vec![]));
            assert_eq!(reader.id(), Some("a:7"), "{id}");
        }
    }

    #[test]
    fn a_stream_without_an_end_is_given_up() {
        let mut reader = Reader::default();
        assert_eq!(reader.take(&vec![b'x'; LONGEST]), Ok(vec![]));
        assert_eq!(reader.take(b"x"), Err(TooLong));
        let mut reader = Reader::default();
        let half = format!("data: {}\n", "x".repeat(LONGEST / 2));
        assert_eq!(reader.take(half.as_bytes()), Ok(vec![]));
        assert_eq!(reader.take(half.as_bytes()), Err(TooLong));
    }
}
