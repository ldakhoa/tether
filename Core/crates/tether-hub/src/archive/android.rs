use quick_xml::{Reader, XmlVersion, events::Event};

use super::{Metadata, Result, text};

const BAD_MANIFEST: &str = "The APK must contain a readable AndroidManifest.xml.";
const XML: u16 = 0x0003;
const STRING_POOL: u16 = 0x0001;
const START_ELEMENT: u16 = 0x0102;
const END_ELEMENT: u16 = 0x0103;
const RESOURCE_TABLE: u16 = 0x0002;
const PACKAGE: u16 = 0x0200;
const RESOURCE_TYPE: u16 = 0x0201;
const TYPE_REFERENCE: u8 = 0x01;
const TYPE_STRING: u8 = 0x03;

pub(super) fn metadata(bytes: &[u8], resources: &[u8]) -> Result<Metadata> {
    let mut metadata = Metadata {
        platform: "android",
        name: None,
        bundle_id: None,
        process_name: None,
        version: None,
        number: None,
        abis: None,
    };
    if bytes.starts_with(&XML.to_le_bytes()) {
        binary_manifest(bytes, resources, &mut metadata).ok_or(BAD_MANIFEST)?;
    } else {
        xml_manifest(bytes, &mut metadata).map_err(|_| BAD_MANIFEST)?;
    }
    metadata.process_name = match metadata.process_name.take() {
        Some(name) if name.starts_with(':') => metadata
            .bundle_id
            .as_ref()
            .map(|package| format!("{package}{name}")),
        Some(name) => Some(name),
        None => metadata.bundle_id.clone(),
    }
    .filter(|name| name.len() <= 255 && !name.contains(char::is_whitespace));
    Ok(metadata)
}

fn attribute(metadata: &mut Metadata, element: &str, key: &str, value: &str) {
    if value.starts_with(['@', '?']) {
        return;
    }
    match (element, key) {
        ("manifest", "package") => metadata.bundle_id = text(value),
        ("manifest", "versionCode") => metadata.number = text(value),
        ("manifest", "versionName") => metadata.version = text(value),
        ("application", "label") => metadata.name = text(value),
        ("application", "process") => metadata.process_name = text(value),
        _ => (),
    }
}

fn xml_manifest(bytes: &[u8], metadata: &mut Metadata) -> Result<()> {
    let mut reader = Reader::from_reader(bytes);
    reader.config_mut().expand_empty_elements = true;
    let mut depth = 0usize;
    let mut root = false;
    loop {
        match reader.read_event()? {
            Event::Start(tag) => {
                let element = tag.name();
                let element = element.as_ref();
                if depth == 0 {
                    if root || element != "manifest" {
                        return Err(BAD_MANIFEST.into());
                    }
                    root = true;
                }
                if depth == 0 || (depth == 1 && element == "application") {
                    for (index, attr) in tag.attributes().enumerate() {
                        if index >= 256 {
                            return Err(BAD_MANIFEST.into());
                        }
                        let attr = attr?;
                        let key = attr.key.as_ref();
                        let value = attr.normalized_value(XmlVersion::Implicit1_0)?;
                        attribute(
                            metadata,
                            element,
                            key.strip_prefix("android:").unwrap_or(key),
                            &value,
                        );
                    }
                }
                depth += 1;
                if depth > 128 {
                    return Err(BAD_MANIFEST.into());
                }
            }
            Event::End(_) => depth = depth.checked_sub(1).ok_or(BAD_MANIFEST)?,
            Event::DocType(_) => return Err(BAD_MANIFEST.into()),
            Event::Eof if root && depth == 0 => return Ok(()),
            Event::Eof => return Err(BAD_MANIFEST.into()),
            _ => (),
        }
    }
}

fn short(bytes: &[u8], offset: usize) -> Option<u16> {
    Some(u16::from_le_bytes(*bytes.get(offset..)?.first_chunk()?))
}

fn word(bytes: &[u8], offset: usize) -> Option<u32> {
    Some(u32::from_le_bytes(*bytes.get(offset..)?.first_chunk()?))
}

struct Chunk<'a> {
    kind: u16,
    header: &'a [u8],
    body: &'a [u8],
}

fn chunk<'a>(input: &mut &'a [u8]) -> Option<Chunk<'a>> {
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

fn binary_manifest(mut bytes: &[u8], resources: &[u8], metadata: &mut Metadata) -> Option<()> {
    let document = chunk(&mut bytes)?;
    if document.kind != XML || !bytes.is_empty() {
        return None;
    }
    let mut remaining = document.body;
    let pool = chunk(&mut remaining)?;
    if pool.kind != STRING_POOL {
        return None;
    }
    let mut stack = Vec::new();
    let mut root = false;
    let mut application = false;
    let mut label_ref = None;
    let mut version_ref = None;
    while !remaining.is_empty() {
        let node = chunk(&mut remaining)?;
        match node.kind {
            START_ELEMENT => {
                let index = word(node.body, 4)?;
                let element = match stack.len() {
                    0 => {
                        if root || pool.string(index)? != "manifest" {
                            return None;
                        }
                        root = true;
                        Some("manifest")
                    }
                    1 if !application && pool.string(index)? == "application" => {
                        application = true;
                        Some("application")
                    }
                    128.. => return None,
                    _ => None,
                };
                stack.push(index);
                if let Some(element) = element {
                    let start = usize::from(short(node.body, 8)?);
                    let stride = usize::from(short(node.body, 10)?);
                    let count = usize::from(short(node.body, 12)?);
                    if start < 20 || stride < 20 || count > 256 {
                        return None;
                    }
                    let attrs = node.body.get(start..)?.get(..count * stride)?;
                    for attr in attrs.chunks_exact(stride) {
                        let key = pool.string(word(attr, 4)?)?;
                        let data = word(attr, 16)?;
                        let value = match attr[15] {
                            TYPE_STRING => pool.string(data)?,
                            TYPE_REFERENCE => {
                                match (element, key.as_str()) {
                                    ("application", "label") => label_ref = Some(data),
                                    ("manifest", "versionName") => version_ref = Some(data),
                                    _ => (),
                                }
                                continue;
                            }
                            0x10 | 0x11 => data.to_string(),
                            _ => continue,
                        };
                        attribute(metadata, element, &key, &value);
                    }
                }
            }
            END_ELEMENT => {
                let end = word(node.body, 4)?;
                stack.pop().filter(|&start| start == end)?;
            }
            _ => (),
        }
    }
    if !root || !stack.is_empty() {
        return None;
    }
    if let Some(reference) = label_ref {
        metadata.name = resource_string(resources, reference);
    }
    if let Some(reference) = version_ref {
        metadata.version = resource_string(resources, reference);
    }
    Some(())
}

fn resource_string(mut bytes: &[u8], reference: u32) -> Option<String> {
    let table = chunk(&mut bytes)?;
    let mut packages = table.body;
    let pool = chunk(&mut packages)?;
    if table.kind != RESOURCE_TABLE || pool.kind != STRING_POOL {
        return None;
    }
    while !packages.is_empty() {
        let package = chunk(&mut packages)?;
        if package.kind != PACKAGE || word(package.header, 8)? != reference >> 24 {
            continue;
        }
        let mut types = package.body;
        while !types.is_empty() {
            let kind = chunk(&mut types)?;
            if kind.kind != RESOURCE_TYPE || *kind.header.get(8)? != (reference >> 16) as u8 {
                continue;
            }
            let index = (reference & 0xffff) as usize;
            if kind.header.get(28..32)? != [0; 4] || index >= word(kind.header, 12)? as usize {
                continue;
            }
            let offset = match kind.header[9] {
                0 => word(kind.body, index * 4)? as usize,
                2 => usize::from(short(kind.body, index * 2)?) * 4,
                _ => continue,
            };
            let start = (word(kind.header, 16)? as usize).checked_sub(kind.header.len())?;
            let entry = kind.body.get(start..)?.get(offset..)?;
            let flags = short(entry, 2)?;
            let (value_type, value) = if flags & 8 != 0 {
                ((flags >> 8) as u8, word(entry, 4)?)
            } else if flags & 1 == 0 {
                let value = entry.get(usize::from(short(entry, 0)?)..)?;
                (*value.get(3)?, word(value, 4)?)
            } else {
                continue;
            };
            if value_type == TYPE_STRING {
                return text(&pool.string(value)?);
            }
        }
    }
    None
}

impl Chunk<'_> {
    fn string(&self, index: u32) -> Option<String> {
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

#[test]
fn reads_default_string_resources_and_bounds_invalid_offsets() {
    fn block(kind: u16, fields: &[u32], body: &[u8]) -> Vec<u8> {
        let header = 8 + fields.len() * 4;
        let mut bytes = kind.to_le_bytes().to_vec();
        bytes.extend((header as u16).to_le_bytes());
        bytes.extend(((header + body.len()) as u32).to_le_bytes());
        bytes.extend(fields.iter().flat_map(|value| value.to_le_bytes()));
        bytes.extend(body);
        bytes
    }
    let strings = block(
        STRING_POOL,
        &[1, 0, 0x100, 32, 0],
        b"\0\0\0\0\x03\x03Tea\0\0\0",
    );
    let kind = block(
        RESOURCE_TYPE,
        &[1, 1, 36, 12, 0, 0],
        &[
            0,
            0,
            0,
            0,
            8,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            8,
            0,
            0,
            TYPE_STRING,
            0,
            0,
            0,
            0,
        ],
    );
    let package = block(PACKAGE, &[0x7f], &kind);
    let mut table = block(RESOURCE_TABLE, &[1], &[strings, package].concat());
    assert_eq!(resource_string(&table, 0x7f010000).as_deref(), Some("Tea"));
    assert_eq!(resource_string(&table, 0x7f010001), None);
    *table.last_mut().unwrap() = 0xff;
    assert_eq!(resource_string(&table, 0x7f010000), None);
}
