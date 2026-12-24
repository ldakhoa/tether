//! Reads Android's binary XML: the hub for what an APK says about itself, and a Mac for the one
//! thing it does not take the hub's word for, the package an APK installs.

pub const XML: u16 = 0x0003;
pub const STRING_POOL: u16 = 0x0001;
const START_NAMESPACE: u16 = 0x0100;
pub const START_ELEMENT: u16 = 0x0102;
pub const END_ELEMENT: u16 = 0x0103;
const RESOURCE_MAP: u16 = 0x0180;
pub const TYPE_STRING: u8 = 0x03;
const NO_NAMESPACE: u32 = u32::MAX;

pub fn short(bytes: &[u8], offset: usize) -> Option<u16> {
    Some(u16::from_le_bytes(*bytes.get(offset..)?.first_chunk()?))
}

pub fn word(bytes: &[u8], offset: usize) -> Option<u32> {
    Some(u32::from_le_bytes(*bytes.get(offset..)?.first_chunk()?))
}

/// One chunk of the format, with its header and what follows it.
pub struct Chunk<'a> {
    pub kind: u16,
    pub header: &'a [u8],
    pub body: &'a [u8],
}

/// Takes the next chunk off `input`.
pub fn chunk<'a>(input: &mut &'a [u8]) -> Option<Chunk<'a>> {
    let kind = short(input, 0)?;
    let header_size = usize::from(short(input, 2)?);
    let size = word(input, 4)? as usize;
    if header_size < 8 || size < header_size {
        return None;
    }
    let (bytes, rest) = input.split_at_checked(size)?;
    *input = rest;
    let (header, body) = bytes.split_at(header_size);
    Some(Chunk { kind, header, body })
}

impl Chunk<'_> {
    /// The string at `index` of a string pool.
    pub fn string(&self, index: u32) -> Option<String> {
        let count = word(self.header, 8)?;
        let utf8 = word(self.header, 16)? & 0x100 != 0;
        let start = (word(self.header, 20)? as usize).checked_sub(self.header.len())?;
        if index >= count || count as usize > start / 4 {
            return None;
        }
        let offset = word(self.body, index as usize * 4)? as usize;
        let mut data = self.body.get(start..)?.get(offset..)?;
        if utf8 {
            let length = |data: &mut &[u8]| -> Option<usize> {
                let first = usize::from(*data.split_off_first()?);
                Some(if first & 0x80 == 0 {
                    first
                } else {
                    (first & 0x7f) << 8 | usize::from(*data.split_off_first()?)
                })
            };
            length(&mut data)?;
            let size = length(&mut data)?;
            if size > 4096 || *data.get(size)? != 0 {
                return None;
            }
            Some(std::str::from_utf8(&data[..size]).ok()?.to_owned())
        } else {
            let size = usize::from(short(data, 0)?);
            if size > 4096 || short(data, 2 + size * 2)? != 0 {
                return None;
            }
            let units = data[2..2 + size * 2]
                .as_chunks::<2>()
                .0
                .iter()
                .map(|&unit| u16::from_le_bytes(unit));
            char::decode_utf16(units)
                .collect::<std::result::Result<_, _>>()
                .ok()
        }
    }
}

/// A document whose names can be read in one way only: its string pool, and its chunks from the
/// root element on.
///
/// Android lets a later string pool take the place of the first one, which gives every name in the
/// document another meaning. So a second pool is refused wherever it stands, and before the root
/// element nothing is accepted but what the build tools write there.
pub fn document(mut bytes: &[u8]) -> Option<(Chunk<'_>, &[u8])> {
    let document = chunk(&mut bytes)?;
    if document.kind != XML || !bytes.is_empty() {
        return None;
    }
    let mut remaining = document.body;
    let pool = chunk(&mut remaining)?;
    if pool.kind != STRING_POOL {
        return None;
    }
    let nodes = loop {
        let start = remaining;
        match chunk(&mut remaining)?.kind {
            RESOURCE_MAP | START_NAMESPACE => (),
            START_ELEMENT => break start,
            _ => return None,
        }
    };
    while !remaining.is_empty() {
        if chunk(&mut remaining)?.kind == STRING_POOL {
            return None;
        }
    }
    Some((pool, nodes))
}

/// The package an AndroidManifest.xml names. None when it cannot be read or names it in more
/// than one way.
pub fn package(bytes: &[u8]) -> Option<String> {
    let (pool, mut nodes) = document(bytes)?;
    let root = chunk(&mut nodes)?;
    if pool.string(word(root.body, 4)?)? != "manifest" {
        return None;
    }
    let start = usize::from(short(root.body, 8)?);
    let stride = usize::from(short(root.body, 10)?);
    let count = usize::from(short(root.body, 12)?);
    if start < 20 || stride < 20 || count > 256 {
        return None;
    }
    let attributes = root.body.get(start..)?.get(..count * stride)?;
    let mut found = None;
    for attribute in attributes.chunks_exact(stride) {
        if pool.string(word(attribute, 4)?)? != "package" {
            continue;
        }
        if found.is_some() || word(attribute, 0)? != NO_NAMESPACE || attribute[15] != TYPE_STRING {
            return None;
        }
        found = Some(pool.string(word(attribute, 16)?)?);
    }
    found
}

/// A manifest that says `package` as often as it is given, for tests of either side.
#[doc(hidden)]
pub fn manifest_for_tests(packages: &[&str]) -> Vec<u8> {
    manifest_with_for_tests(packages, [&[], &[], &[]])
}

/// The same manifest with more chunks before its root element, inside it and after it.
#[doc(hidden)]
pub fn manifest_with_for_tests(packages: &[&str], more: [&[u8]; 3]) -> Vec<u8> {
    let strings: Vec<&str> = ["manifest", "package"]
        .into_iter()
        .chain(packages.iter().copied())
        .collect();
    // Its namespace and name, then where the attributes start, their size and their count.
    let mut element = [NO_NAMESPACE, 0].map(u32::to_le_bytes).concat();
    for field in [20, 20, packages.len() as u16, 0, 0, 0] {
        element.extend(field.to_le_bytes());
    }
    for index in 0..packages.len() as u32 {
        element.extend([NO_NAMESPACE, 1, index + 2].map(u32::to_le_bytes).concat());
        element.extend([8, 0, 0, TYPE_STRING]);
        element.extend((index + 2).to_le_bytes());
    }
    let end = [NO_NAMESPACE, 0].map(u32::to_le_bytes).concat();
    let [before, inside, after] = more;
    let mut body = pool_for_tests(&strings);
    body.extend(before);
    body.extend(chunk_for_tests(START_ELEMENT, &[1, u32::MAX], &element));
    body.extend(inside);
    body.extend(chunk_for_tests(END_ELEMENT, &[1, u32::MAX], &end));
    body.extend(after);
    chunk_for_tests(XML, &[], &body)
}

#[doc(hidden)]
pub fn pool_for_tests(strings: &[&str]) -> Vec<u8> {
    let mut offsets = Vec::new();
    let mut data = Vec::new();
    for string in strings {
        offsets.extend((data.len() as u32).to_le_bytes());
        data.extend([string.len() as u8, string.len() as u8]);
        data.extend(string.as_bytes());
        data.push(0);
    }
    data.resize(data.len().next_multiple_of(4), 0);
    let start = 28 + offsets.len() as u32;
    chunk_for_tests(
        STRING_POOL,
        &[strings.len() as u32, 0, 0x100, start, 0],
        &[offsets, data].concat(),
    )
}

#[doc(hidden)]
pub fn chunk_for_tests(kind: u16, fields: &[u32], body: &[u8]) -> Vec<u8> {
    let header = 8 + fields.len() * 4;
    let mut bytes = kind.to_le_bytes().to_vec();
    bytes.extend((header as u16).to_le_bytes());
    bytes.extend(((header + body.len()) as u32).to_le_bytes());
    bytes.extend(fields.iter().flat_map(|value| value.to_le_bytes()));
    bytes.extend(body);
    bytes
}

/// What the build tools write around the elements: the ids of the attribute names and the start of
/// a namespace, a piece of text, and the end of the namespace.
#[doc(hidden)]
pub fn surroundings_for_tests() -> [Vec<u8>; 3] {
    let line = [1, u32::MAX];
    let namespace = [0u32, 1].map(u32::to_le_bytes).concat();
    let text = [0u32, 0x0300_0008, 0].map(u32::to_le_bytes).concat();
    [
        [
            chunk_for_tests(RESOURCE_MAP, &[], &0x0101_021b_u32.to_le_bytes()),
            chunk_for_tests(START_NAMESPACE, &line, &namespace),
        ]
        .concat(),
        chunk_for_tests(0x0104, &line, &text),
        chunk_for_tests(0x0101, &line, &namespace),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_manifest_names_exactly_one_package() {
        let manifest = manifest_for_tests(&["com.example.notes"]);
        assert_eq!(package(&manifest).as_deref(), Some("com.example.notes"));
        for packages in [&[][..], &["com.example.notes", "com.example.kept"]] {
            assert_eq!(package(&manifest_for_tests(packages)), None);
        }
        assert_eq!(package(b"<manifest package='com.example.notes'/>"), None);
        // Cut anywhere it ends in an answer, never in a panic or another name.
        for length in 0..manifest.len() {
            assert_eq!(package(&manifest[..length]), None);
        }
    }
    #[test]
    fn a_manifest_as_the_build_tools_write_it_is_read() {
        let around = surroundings_for_tests();
        let manifest =
            manifest_with_for_tests(&["com.example.notes"], around.each_ref().map(Vec::as_slice));
        assert_eq!(package(&manifest).as_deref(), Some("com.example.notes"));
    }

    #[test]
    fn a_manifest_whose_names_a_second_pool_could_change_is_refused() {
        let pool = pool_for_tests(&["manifest", "package", "com.example.other"]);
        for place in 0..3 {
            let mut more: [&[u8]; 3] = [&[], &[], &[]];
            more[place] = &pool;
            let manifest = manifest_with_for_tests(&["com.example.notes"], more);
            assert_eq!(package(&manifest), None, "{place}");
        }
        // It is found behind chunks that belong there too.
        let [mut before, ..] = surroundings_for_tests();
        before.extend(&pool);
        let manifest = manifest_with_for_tests(&["com.example.notes"], [&before, &[], &[]]);
        assert_eq!(package(&manifest), None);
    }

    #[test]
    fn nothing_unknown_stands_before_the_root_element() {
        for kind in [0x0000, 0x0002, XML, 0x0101, END_ELEMENT, 0x0104, 0x0200] {
            let other = chunk_for_tests(kind, &[1, u32::MAX], &[0; 8]);
            let manifest = manifest_with_for_tests(&["com.example.notes"], [&other, &[], &[]]);
            assert_eq!(package(&manifest), None, "{kind:#x}");
        }
        // A document that ends in half a chunk is damaged.
        let manifest = manifest_with_for_tests(&["com.example.notes"], [&[], &[], &[3, 0, 8]]);
        assert_eq!(package(&manifest), None);
    }
}
