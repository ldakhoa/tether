//! Removing Content-Encoding from captured bodies.

use std::io::Read;

/// `data` with the encodings in `content_encoding` (e.g. "gzip" or "deflate, br") undone, last
/// applied first. Decoded output stops at `limit` bytes; the flag says it was cut there. A body
/// that was itself cut short decodes as far as it goes. An unknown encoding, or one that does
/// not decode at all, leaves the bytes as they are.
pub(crate) fn decode(data: &[u8], content_encoding: Option<&str>, limit: usize) -> (Vec<u8>, bool) {
    let Some(encodings) = content_encoding else {
        return (data.to_vec(), false);
    };
    let mut current = data.to_vec();
    let mut cut = false;
    for encoding in encodings.split(',').rev() {
        let encoding = encoding.trim().to_ascii_lowercase();
        let decoded = match encoding.as_str() {
            "" | "identity" => continue,
            "gzip" | "x-gzip" => read_all(flate2::read::MultiGzDecoder::new(&current[..]), limit),
            "deflate" => {
                let zlib = read_all(flate2::read::ZlibDecoder::new(&current[..]), limit);
                if zlib.is_some() {
                    zlib
                } else {
                    read_all(flate2::read::DeflateDecoder::new(&current[..]), limit)
                }
            }
            "br" => read_all(brotli::Decompressor::new(&current[..], 8192), limit),
            "zstd" => ruzstd::decoding::StreamingDecoder::new(&current[..])
                .ok()
                .and_then(|decoder| read_all(decoder, limit)),
            _ => None,
        };
        match decoded {
            Some((bytes, was_cut)) => {
                current = bytes;
                cut |= was_cut;
            }
            None => return (current, cut),
        }
    }
    (current, cut)
}

/// Reads until the end, an error or `limit`. None when nothing at all could be read.
fn read_all(mut reader: impl Read, limit: usize) -> Option<(Vec<u8>, bool)> {
    let mut out = Vec::new();
    let mut buf = [0u8; 16 * 1024];
    let mut failed = false;
    loop {
        match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                let room = limit.saturating_sub(out.len());
                if n > room {
                    out.extend_from_slice(&buf[..room]);
                    return Some((out, true));
                }
                out.extend_from_slice(&buf[..n]);
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => {
                failed = true;
                break;
            }
        }
    }
    if failed && out.is_empty() {
        None
    } else {
        Some((out, false))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn gzip(data: &[u8]) -> Vec<u8> {
        let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        e.write_all(data).unwrap();
        e.finish().unwrap()
    }

    fn brotli(data: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        {
            let mut w = brotli::CompressorWriter::new(&mut out, 4096, 5, 22);
            w.write_all(data).unwrap();
        }
        out
    }

    #[test]
    fn decodes_each_encoding() {
        let text = b"hello hello hello hello hello".repeat(20);
        assert_eq!(decode(&gzip(&text), Some("gzip"), 1 << 20).0, text);
        assert_eq!(decode(&brotli(&text), Some("br"), 1 << 20).0, text);

        let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        z.write_all(&text).unwrap();
        assert_eq!(
            decode(&z.finish().unwrap(), Some("deflate"), 1 << 20).0,
            text
        );

        let mut raw =
            flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
        raw.write_all(&text).unwrap();
        assert_eq!(
            decode(&raw.finish().unwrap(), Some("deflate"), 1 << 20).0,
            text
        );

        let zstd = ruzstd::encoding::compress_to_vec(
            &text[..],
            ruzstd::encoding::CompressionLevel::Fastest,
        );
        assert_eq!(decode(&zstd, Some("zstd"), 1 << 20).0, text);
    }

    #[test]
    fn stacked_encodings_are_undone_in_reverse() {
        let text = b"stacked".repeat(50);
        let both = brotli(&gzip(&text));
        assert_eq!(decode(&both, Some("gzip, br"), 1 << 20).0, text);
    }

    #[test]
    fn truncated_input_decodes_as_far_as_it_goes() {
        let text: Vec<u8> = (0..200_000u32).flat_map(|i| i.to_le_bytes()).collect();
        let packed = gzip(&text);
        let (partial, _) = decode(&packed[..packed.len() / 2], Some("gzip"), usize::MAX);
        assert!(!partial.is_empty());
        assert_eq!(&text[..partial.len()], &partial[..]);
    }

    #[test]
    fn output_stops_at_the_limit() {
        let text = vec![b'a'; 100_000];
        let (out, cut) = decode(&gzip(&text), Some("gzip"), 1000);
        assert_eq!(out.len(), 1000);
        assert!(cut);
    }

    #[test]
    fn unknown_or_broken_encodings_leave_the_bytes() {
        assert_eq!(decode(b"plain", Some("compress"), 100).0, b"plain");
        assert_eq!(decode(b"not gzip", Some("gzip"), 100).0, b"not gzip");
        assert_eq!(decode(b"plain", None, 100).0, b"plain");
    }
}
