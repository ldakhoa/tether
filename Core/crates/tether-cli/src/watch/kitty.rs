//! The Kitty graphics protocol and the layout of one frame on a terminal, as bytes and numbers.
//! Nothing here touches a terminal.
//!
//! A frame is one PNG, sent as it is (`f=100`) under a fixed image and placement id, so the next
//! frame replaces it. It goes through the terminal's input as base64, or, when the terminal said
//! at the start that it can read files this command writes, as the path of a file holding it.

use base64::Engine;

use super::frame::Area;

/// The most base64 bytes one escape sequence carries.
pub const CHUNK: usize = 4096;

/// The image ids the support queries are sent with: the image itself, and the image in a
/// temporary file or in a file.
const QUERY_ID: u32 = 31;
const TEMPORARY_QUERY_ID: u32 = 32;
const FILE_QUERY_ID: u32 = 33;

/// What a one-pixel RGB image (`f=24,s=1,v=1`) holds, for the queries.
pub const PROBE_PIXEL: [u8; 3] = [0, 0, 0];

/// How a frame reaches the terminal when not through its input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Medium {
    /// A temporary file (`t=t`), which the terminal deletes once it has read it.
    Temporary,
    /// A file (`t=f`) that is left for this command to delete.
    File,
}

/// Files holding [`PROBE_PIXEL`], one for each [`Medium`], to ask whether the terminal reads them.
#[derive(Debug, Clone, Copy)]
pub struct Probes<'a> {
    pub temporary: &'a [u8],
    pub file: &'a [u8],
}

/// Asks whether the terminal takes Kitty graphics (a one-pixel image that is checked, not shown),
/// and with `probes`, whether it reads the same image from a temporary file and from a file;
/// then for its primary device attributes, which every terminal answers: a reply to the last
/// without one to a graphics query means no to it. The paths are bytes, as the system keeps them.
///
/// `also` is put before the device attributes query, so that its reply comes before that one too.
pub fn query(probes: Option<Probes>, also: &[u8]) -> Vec<u8> {
    let mut out = format!("\x1b_Gi={QUERY_ID},s=1,v=1,a=q,t=d,f=24;AAAA\x1b\\").into_bytes();
    if let Some(probes) = probes {
        for (id, medium, path) in [
            (TEMPORARY_QUERY_ID, 't', probes.temporary),
            (FILE_QUERY_ID, 'f', probes.file),
        ] {
            out.extend_from_slice(format!("\x1b_Gi={id},s=1,v=1,a=q,t={medium},f=24;").as_bytes());
            out.extend_from_slice(
                base64::engine::general_purpose::STANDARD
                    .encode(path)
                    .as_bytes(),
            );
            out.extend_from_slice(b"\x1b\\");
        }
    }
    out.extend_from_slice(also);
    out.extend_from_slice(b"\x1b[c");
    out
}

/// What the terminal has answered to [`query`] so far.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    /// It shows images; read from files too, the first medium it took.
    Supported(Option<Medium>),
    Unsupported,
    /// No device attributes reply yet: nothing, part of an answer, or bytes that are no answer.
    Unanswered,
}

/// Reads the replies to [`query`]. A graphics reply counts only when it comes before the device
/// attributes reply. Files count only when the image itself does: a terminal that reads a file
/// but refuses the plain image is not one to send frames to.
pub fn answer(reply: &[u8]) -> Answer {
    let Some(attributes) = device_attributes(reply) else {
        return Answer::Unanswered;
    };
    let replies = &reply[..attributes];
    let ok = |id: u32| find(replies, format!("\x1b_Gi={id};OK\x1b\\").as_bytes()).is_some();
    if !ok(QUERY_ID) {
        return Answer::Unsupported;
    }
    Answer::Supported(if ok(TEMPORARY_QUERY_ID) {
        Some(Medium::Temporary)
    } else if ok(FILE_QUERY_ID) {
        Some(Medium::File)
    } else {
        None
    })
}

/// Where a whole device attributes reply (`ESC [ ? 6 2 ; 2 2 c`) starts.
fn device_attributes(reply: &[u8]) -> Option<usize> {
    let mut from = 0;
    while let Some(start) = find(&reply[from..], b"\x1b[?").map(|at| from + at) {
        let rest = &reply[start + 3..];
        let end = rest
            .iter()
            .position(|b| !(b.is_ascii_digit() || *b == b';'));
        if end.is_some_and(|end| rest[end] == b'c') {
            return Some(start);
        }
        from = start + 3;
    }
    None
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

/// The width and height a PNG says it has, from its header chunk.
pub fn png_size(png: &[u8]) -> Option<(u32, u32)> {
    if png.get(..8)? != b"\x89PNG\r\n\x1a\n" || png.get(12..16)? != b"IHDR" {
        return None;
    }
    let number = |at: usize| {
        Some(u32::from_be_bytes(png.get(at..at + 4)?.try_into().ok()?)).filter(|n| *n > 0)
    };
    Some((number(16)?, number(20)?))
}

pub use tether_fleet_client::tty::Window;

/// The cells an image covers: the top left one (counted from 1) and how many each way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cells {
    pub column: u16,
    pub row: u16,
    pub columns: u16,
    pub rows: u16,
}

/// The largest box of cells above the status line (the last row) that keeps the image's aspect
/// ratio, centred. `None` when there is no room for it.
#[cfg(test)]
pub fn fit(window: Window, image: (u32, u32)) -> Option<Cells> {
    fit_in(
        window,
        Area::across(window, 1, window.rows.checked_sub(1)?),
        image,
    )
}

/// The largest box of cells in `area` that keeps the image's aspect ratio, centred. `None` when
/// there is no room for it.
pub fn fit_in(window: Window, area: Area, image: (u32, u32)) -> Option<Cells> {
    let room = area.rows;
    let across = area.columns;
    if room == 0
        || across == 0
        || window.rows == 0
        || window.columns == 0
        || image.0 == 0
        || image.1 == 0
    {
        return None;
    }
    // Without pixel sizes, take a cell to be twice as tall as it is wide.
    let (cell_width, cell_height) = if window.width == 0 || window.height == 0 {
        (1.0, 2.0)
    } else {
        (
            f64::from(window.width) / f64::from(window.columns),
            f64::from(window.height) / f64::from(window.rows),
        )
    };
    let scale = (f64::from(across) * cell_width / f64::from(image.0))
        .min(f64::from(room) * cell_height / f64::from(image.1));
    let cells = |pixels: u32, cell: f64, most: u16| {
        ((f64::from(pixels) * scale / cell).round() as u16).clamp(1, most)
    };
    let columns = cells(image.0, cell_width, across);
    let rows = cells(image.1, cell_height, room);
    Some(Cells {
        column: area.column + (across - columns) / 2,
        row: area.row + (room - rows) / 2,
        columns,
        rows,
    })
}

/// The longest side, in pixels, of an image that fills `cells`; `None` when the terminal does not
/// say how big it is in pixels.
pub fn cells_edge(window: Window, cells: Cells) -> Option<u32> {
    if window.width == 0 || window.height == 0 || window.rows == 0 || window.columns == 0 {
        return None;
    }
    let width = f64::from(cells.columns) * f64::from(window.width) / f64::from(window.columns);
    let height = f64::from(cells.rows) * f64::from(window.height) / f64::from(window.rows);
    Some(width.max(height).ceil() as u32)
}

/// What a frame carries.
#[derive(Debug, Clone, Copy)]
pub enum Payload<'a> {
    /// The PNG itself.
    Direct(&'a [u8]),
    /// The path of a file holding the PNG, as the system keeps it.
    File(&'a [u8], Medium),
}

/// The part of an image shown, in its pixels: left, top, width, height.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Source {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

/// Where an image is shown: over `cells`, and only its `source` part when not all of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Placing {
    pub cells: Cells,
    pub source: Option<Source>,
}

impl Placing {
    pub fn whole(cells: Cells) -> Self {
        Self {
            cells,
            source: None,
        }
    }

    /// The keys that say where, and which part of the image.
    fn keys(&self) -> String {
        let mut keys = format!("c={},r={},", self.cells.columns, self.cells.rows);
        if let Some(source) = self.source {
            keys.push_str(&format!(
                "x={},y={},w={},h={},",
                source.x, source.y, source.width, source.height
            ));
        }
        keys
    }
}

/// Shows the image already sent as `image` again with `placing`, replacing the placement with
/// the same ids, without sending its pixels again (`a=p`).
pub fn place(image: u32, placement: u32, placing: Placing) -> Vec<u8> {
    let cells = placing.cells;
    format!(
        "\x1b[?2026h\x1b[{};{}H\x1b_Ga=p,i={image},p={placement},q=2,C=1,{}\x1b\\\x1b[?2026l",
        cells.row,
        cells.column,
        placing.keys().trim_end_matches(',')
    )
    .into_bytes()
}

/// Draws a PNG over `placing`'s cells, replacing what was last drawn with the same ids: the
/// cursor is moved there, then the image is transmitted and displayed (`a=T`) without replies
/// (`q=2`) and without moving the cursor (`C=1`). The update is marked as one (mode 2026), so a
/// terminal that knows the mode never shows it half done.
pub fn frame(payload: Payload, image: u32, placement: u32, placing: Placing) -> Vec<u8> {
    let cells = placing.cells;
    let (data, medium) = match payload {
        Payload::Direct(png) => (png, ""),
        Payload::File(path, Medium::Temporary) => (path, "t=t,"),
        Payload::File(path, Medium::File) => (path, "t=f,"),
    };
    let payload = base64::engine::general_purpose::STANDARD.encode(data);
    let mut out = Vec::with_capacity(payload.len() + payload.len() / CHUNK * 16 + 128);
    out.extend_from_slice(b"\x1b[?2026h");
    out.extend_from_slice(format!("\x1b[{};{}H", cells.row, cells.column).as_bytes());
    let chunks: Vec<&[u8]> = if payload.is_empty() {
        vec![b""]
    } else {
        payload.as_bytes().chunks(CHUNK).collect()
    };
    for (index, chunk) in chunks.iter().enumerate() {
        let more = u8::from(index + 1 < chunks.len());
        out.extend_from_slice(b"\x1b_G");
        // Only the first chunk says what the image is; the rest carry on with it.
        if index == 0 {
            out.extend_from_slice(
                format!(
                    "a=T,f=100,{medium}i={image},p={placement},q=2,C=1,{}",
                    placing.keys()
                )
                .as_bytes(),
            );
        }
        out.extend_from_slice(format!("m={more};").as_bytes());
        out.extend_from_slice(chunk);
        out.extend_from_slice(b"\x1b\\");
    }
    out.extend_from_slice(b"\x1b[?2026l");
    out
}

/// Where an image's top left corner goes: a cell (counted from 1) and an offset in pixels within
/// it, less than a cell each way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Spot {
    pub column: u16,
    pub row: u16,
    pub x: u32,
    pub y: u32,
}

/// The escape sequences that carry `payload` (base64), cut into chunks, the first with `keys`.
fn chunked(keys: &str, payload: &[u8], out: &mut Vec<u8>) {
    let payload = base64::engine::general_purpose::STANDARD.encode(payload);
    let chunks: Vec<&[u8]> = if payload.is_empty() {
        vec![b""]
    } else {
        payload.as_bytes().chunks(CHUNK).collect()
    };
    for (index, chunk) in chunks.iter().enumerate() {
        let more = u8::from(index + 1 < chunks.len());
        out.extend_from_slice(b"\x1b_G");
        if index == 0 {
            out.extend_from_slice(keys.as_bytes());
        }
        out.extend_from_slice(format!("m={more};").as_bytes());
        out.extend_from_slice(chunk);
        out.extend_from_slice(b"\x1b\\");
    }
}

/// Draws RGBA pixels, zlib-compressed (`o=z`), at their own size in pixels with their top left
/// corner at `spot`, above images with a lower `z`, replacing what was drawn with the same ids.
pub fn rgba(
    compressed: &[u8],
    size: (u32, u32),
    image: u32,
    placement: u32,
    spot: Spot,
    z: i32,
) -> Vec<u8> {
    let mut out = Vec::with_capacity(compressed.len() * 4 / 3 + 128);
    out.extend_from_slice(b"\x1b[?2026h");
    out.extend_from_slice(format!("\x1b[{};{}H", spot.row, spot.column).as_bytes());
    let keys = format!(
        "a=T,f=32,o=z,s={},v={},i={image},p={placement},q=2,C=1,X={},Y={},z={z},",
        size.0, size.1, spot.x, spot.y
    );
    chunked(&keys, compressed, &mut out);
    out.extend_from_slice(b"\x1b[?2026l");
    out
}

/// Shows an image sent before by `rgba` again with its top left corner at `spot`.
pub fn place_at(image: u32, placement: u32, spot: Spot, z: i32) -> Vec<u8> {
    format!(
        "\x1b[?2026h\x1b[{};{}H\x1b_Ga=p,i={image},p={placement},q=2,C=1,X={},Y={},z={z}\x1b\\\x1b[?2026l",
        spot.row, spot.column, spot.x, spot.y
    )
    .into_bytes()
}

/// Takes the image off the screen and keeps its data.
pub fn remove_placement(image: u32) -> Vec<u8> {
    format!("\x1b_Ga=d,d=i,i={image},q=2\x1b\\").into_bytes()
}

/// Takes the image off the screen and frees it.
pub fn delete_image(image: u32) -> Vec<u8> {
    format!("\x1b_Ga=d,d=I,i={image},q=2\x1b\\").into_bytes()
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// A PNG header saying `width` by `height`, padded to `length` bytes. Not a picture: only
    /// its size is read.
    pub fn png(width: u32, height: u32, length: usize) -> Vec<u8> {
        let mut data = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
        data.extend_from_slice(&width.to_be_bytes());
        data.extend_from_slice(&height.to_be_bytes());
        data.resize(length.max(data.len()), 0);
        data
    }

    /// The control keys and payload of each graphics sequence in `bytes`.
    fn sequences(bytes: &[u8]) -> Vec<(String, String)> {
        let text = std::str::from_utf8(bytes).unwrap();
        text.split("\x1b_G")
            .skip(1)
            .map(|rest| {
                let (body, _) = rest.split_once("\x1b\\").expect("a terminated sequence");
                let (keys, payload) = body.split_once(';').unwrap_or((body, ""));
                (keys.to_owned(), payload.to_owned())
            })
            .collect()
    }

    const CELLS: Cells = Cells {
        column: 3,
        row: 2,
        columns: 20,
        rows: 10,
    };

    #[test]
    fn a_small_frame_is_one_chunk_at_its_cell() {
        let out = frame(Payload::Direct(b"hello"), 7, 1, Placing::whole(CELLS));
        assert_eq!(
            out,
            b"\x1b[?2026h\x1b[2;3H\x1b_Ga=T,f=100,i=7,p=1,q=2,C=1,c=20,r=10,m=0;aGVsbG8=\x1b\\\x1b[?2026l"
        );
    }

    #[test]
    fn payloads_are_cut_at_the_chunk_size() {
        // 3072 bytes are exactly 4096 base64 characters.
        let exact = sequences(&frame(
            Payload::Direct(&vec![1; 3072]),
            7,
            1,
            Placing::whole(CELLS),
        ));
        assert_eq!(exact.len(), 1);
        assert_eq!(exact[0].1.len(), CHUNK);
        assert!(exact[0].0.ends_with(",m=0"));

        // Base64 comes in fours, so the first length past 4096 is 4100.
        let over = sequences(&frame(
            Payload::Direct(&vec![1; 3073]),
            7,
            1,
            Placing::whole(CELLS),
        ));
        assert_eq!(
            over.iter().map(|(_, p)| p.len()).collect::<Vec<_>>(),
            [CHUNK, 4]
        );
        assert_eq!(over[0].0, "a=T,f=100,i=7,p=1,q=2,C=1,c=20,r=10,m=1");
        assert_eq!(over[1].0, "m=0");

        let three = sequences(&frame(
            Payload::Direct(&vec![1; 3072 * 2 + 1]),
            7,
            1,
            Placing::whole(CELLS),
        ));
        assert_eq!(
            three.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>()[1..],
            ["m=1", "m=0"]
        );
        let joined: String = three.iter().map(|(_, p)| p.as_str()).collect();
        assert_eq!(
            base64::engine::general_purpose::STANDARD
                .decode(joined)
                .unwrap(),
            vec![1; 3072 * 2 + 1]
        );

        let empty = sequences(&frame(Payload::Direct(b""), 7, 1, Placing::whole(CELLS)));
        assert_eq!(empty.len(), 1);
        assert_eq!(empty[0].1, "");
        assert!(empty[0].0.ends_with(",m=0"));
    }

    #[test]
    fn a_frame_in_a_file_carries_its_path() {
        let path = b"/Users/someone/tmp/tty-graphics-protocol-1.png";
        let temporary = frame(
            Payload::File(path, Medium::Temporary),
            7,
            1,
            Placing::whole(CELLS),
        );
        let sent = sequences(&temporary);
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].0, "a=T,f=100,t=t,i=7,p=1,q=2,C=1,c=20,r=10,m=0");
        assert_eq!(
            base64::engine::general_purpose::STANDARD
                .decode(&sent[0].1)
                .unwrap(),
            path
        );
        let file = sequences(&frame(
            Payload::File(path, Medium::File),
            7,
            1,
            Placing::whole(CELLS),
        ));
        assert_eq!(file[0].0, "a=T,f=100,t=f,i=7,p=1,q=2,C=1,c=20,r=10,m=0");
    }

    #[test]
    fn the_query_asks_about_files_only_with_probes() {
        assert_eq!(
            query(None, b""),
            b"\x1b_Gi=31,s=1,v=1,a=q,t=d,f=24;AAAA\x1b\\\x1b[c"
        );
        let probes = Probes {
            temporary: b"/t/tty-graphics-protocol-a",
            file: b"/t/tty-graphics-protocol-b",
        };
        let text = String::from_utf8(query(Some(probes), b"")).unwrap();
        let encode = |path: &[u8]| base64::engine::general_purpose::STANDARD.encode(path);
        assert_eq!(
            text,
            format!(
                "\x1b_Gi=31,s=1,v=1,a=q,t=d,f=24;AAAA\x1b\\\
                 \x1b_Gi=32,s=1,v=1,a=q,t=t,f=24;{}\x1b\\\
                 \x1b_Gi=33,s=1,v=1,a=q,t=f,f=24;{}\x1b\\\x1b[c",
                encode(probes.temporary),
                encode(probes.file)
            )
        );
    }

    #[test]
    fn replies_say_which_files_the_terminal_reads() {
        let reply = |ids: &[(u32, &str)]| {
            let mut out = String::new();
            for (id, answer) in ids {
                out.push_str(&format!("\x1b_Gi={id};{answer}\x1b\\"));
            }
            out.push_str("\x1b[?62;22c");
            out.into_bytes()
        };
        let both = reply(&[(31, "OK"), (32, "OK"), (33, "OK")]);
        assert_eq!(answer(&both), Answer::Supported(Some(Medium::Temporary)));
        let file = reply(&[(31, "OK"), (32, "EINVAL:not a temporary file"), (33, "OK")]);
        assert_eq!(answer(&file), Answer::Supported(Some(Medium::File)));
        // A terminal on another machine cannot open the files: images still go through its input.
        let remote = reply(&[(31, "OK"), (32, "ENOENT:no"), (33, "ENOENT:no")]);
        assert_eq!(answer(&remote), Answer::Supported(None));
        // One that does not answer the file queries at all, as for a plain query.
        assert_eq!(answer(&reply(&[(31, "OK")])), Answer::Supported(None));
        // Files without the image itself are no use.
        let files_only = reply(&[(31, "ENOTSUPPORTED:no"), (32, "OK"), (33, "OK")]);
        assert_eq!(answer(&files_only), Answer::Unsupported);
        // Too late: after the device attributes.
        let mut late = reply(&[(31, "OK")]);
        late.extend_from_slice(b"\x1b_Gi=32;OK\x1b\\");
        assert_eq!(answer(&late), Answer::Supported(None));
    }

    fn window(rows: u16, columns: u16, width: u16, height: u16) -> Window {
        Window {
            rows,
            columns,
            width,
            height,
        }
    }

    #[test]
    fn a_tall_phone_fills_the_height_of_a_wide_terminal() {
        // Cells of 10 by 20 pixels; 49 rows above the status line are 980 pixels.
        let cells = fit(window(50, 200, 2000, 1000), (402, 874)).unwrap();
        assert_eq!(
            cells,
            Cells {
                column: 78,
                row: 1,
                columns: 45,
                rows: 49
            }
        );
        let shown = f64::from(cells.columns * 10) / f64::from(cells.rows * 20);
        assert!((shown - 402.0 / 874.0).abs() < 0.01, "{shown}");
    }

    #[test]
    fn a_tablet_fills_the_width_of_a_narrow_terminal() {
        let cells = fit(window(60, 60, 600, 1200), (1032, 1376)).unwrap();
        assert_eq!(
            cells,
            Cells {
                column: 1,
                row: 10,
                columns: 60,
                rows: 40
            }
        );
    }

    #[test]
    fn without_pixel_sizes_a_cell_is_twice_as_tall_as_wide() {
        let unknown = fit(window(50, 200, 0, 0), (402, 874)).unwrap();
        assert_eq!(unknown, fit(window(50, 200, 200, 100), (402, 874)).unwrap());
        assert_eq!((unknown.columns, unknown.rows), (45, 49));
    }

    #[test]
    fn a_terminal_without_room_shows_no_image() {
        assert_eq!(fit(window(1, 80, 0, 0), (402, 874)), None);
        assert_eq!(fit(window(24, 0, 0, 0), (402, 874)), None);
        assert_eq!(fit(window(24, 80, 0, 0), (0, 874)), None);
        // A sliver still shows one cell each way at least.
        let cells = fit(window(2, 1, 0, 0), (402, 874)).unwrap();
        assert_eq!((cells.columns, cells.rows), (1, 1));
    }

    #[test]
    fn the_longest_edge_is_the_box_the_image_is_drawn_in() {
        // Cells of 10 by 20 pixels: a phone fills 49 rows, 980 pixels, of a wide terminal.
        let wide = window(50, 200, 2000, 1000);
        let edge = |window, image| cells_edge(window, fit(window, image).unwrap());
        assert_eq!(edge(wide, (402, 874)), Some(980));
        // Only the shape counts: the same phone at native resolution needs the same box.
        assert_eq!(edge(wide, (1206, 2622)), Some(980));
        // Turned, it fills the width of a narrow one.
        assert_eq!(edge(window(60, 60, 600, 1200), (874, 402)), Some(600));
        // A terminal that gives no pixel size asks for no limit.
        assert_eq!(edge(window(50, 200, 0, 0), (402, 874)), None);
    }

    #[test]
    fn the_png_header_gives_the_size() {
        assert_eq!(png_size(&png(402, 874, 0)), Some((402, 874)));
        assert_eq!(png_size(&png(402, 874, 0)[..23]), None);
        assert_eq!(png_size(&png(0, 874, 0)), None);
        assert_eq!(png_size(b"\xff\xd8\xff\xe0 a jpeg, not a png at all"), None);
        assert_eq!(png_size(b""), None);
    }

    #[test]
    fn replies_to_the_query_are_told_apart() {
        let ok = b"\x1b_Gi=31;OK\x1b\\\x1b[?62;22c";
        assert_eq!(answer(ok), Answer::Supported(None));
        assert_eq!(answer(b"\x1b[?62;22c"), Answer::Unsupported);
        assert_eq!(
            answer(b"\x1b_Gi=31;ENOTSUPPORTED:no\x1b\\\x1b[?1;2c"),
            Answer::Unsupported
        );
        // Too late: the graphics reply must come first.
        assert_eq!(answer(b"\x1b[?62c\x1b_Gi=31;OK\x1b\\"), Answer::Unsupported);
        // Another image's reply is not an answer to this query.
        assert_eq!(answer(b"\x1b_Gi=3;OK\x1b\\\x1b[?62c"), Answer::Unsupported);
        // Keys typed meanwhile do not change the answer.
        assert_eq!(
            answer(b"q\x1b[A\x1b_Gi=31;OK\x1b\\\x1b[?62c"),
            Answer::Supported(None)
        );
        for garbage in [
            b"".as_slice(),
            b"hello\r\n",
            b"\x1b_Gi=31;OK\x1b\\",
            b"\x1b[?62;2",
            b"\x1b[?25h",
            b"\xff\xfe\x00",
        ] {
            assert_eq!(answer(garbage), Answer::Unanswered, "{garbage:?}");
        }
    }
}
