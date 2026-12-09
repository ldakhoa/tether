//! What a WebCodecs `VideoDecoder` needs to decode the host's H.264: the codec string and the
//! `avcC` decoder configuration record, built from the SPS and PPS that come with keyframes.
//!
//! The record's layout is the AVCDecoderConfigurationRecord of ISO/IEC 14496-15 (5.3.3.1); the
//! SPS fields it repeats are read as ITU-T H.264 (7.3.2.1.1) defines them.

/// The codec string and `avcC` record for these parameter sets, or `None` when there is no
/// usable SPS and PPS among them.
pub fn avc_decoder_config(parameter_sets: &[Vec<u8>]) -> Option<(String, Vec<u8>)> {
    let units: Vec<&[u8]> = parameter_sets
        .iter()
        .map(|unit| strip_start_code(unit))
        .filter(|unit| !unit.is_empty())
        .collect();
    let sps: Vec<&[u8]> = units
        .iter()
        .copied()
        .filter(|unit| unit[0] & 0x1F == 7)
        .collect();
    let pps: Vec<&[u8]> = units
        .iter()
        .copied()
        .filter(|unit| unit[0] & 0x1F == 8)
        .collect();
    let first = *sps.first()?;
    if first.len() < 4 || pps.is_empty() || sps.len() > 31 || pps.len() > 255 {
        return None;
    }
    let (profile, constraints, level) = (first[1], first[2], first[3]);

    let mut record = vec![
        1, // configurationVersion
        profile,
        constraints,
        level,
        0xFC | 3, // six reserved bits, then lengthSizeMinusOne: 4-byte NAL lengths
        0xE0 | sps.len() as u8,
    ];
    for unit in &sps {
        push_unit(&mut record, unit)?;
    }
    record.push(pps.len() as u8);
    for unit in &pps {
        push_unit(&mut record, unit)?;
    }
    // Profiles whose SPS carries a chroma format append it and the bit depths (and no SPS
    // extensions).
    if has_chroma_fields(profile) {
        let chroma = high_profile_chroma(first).unwrap_or(ChromaInfo {
            chroma_format_idc: 1,
            bit_depth_luma_minus8: 0,
            bit_depth_chroma_minus8: 0,
        });
        record.push(0xFC | (chroma.chroma_format_idc & 3));
        record.push(0xF8 | (chroma.bit_depth_luma_minus8 & 7));
        record.push(0xF8 | (chroma.bit_depth_chroma_minus8 & 7));
        record.push(0); // numOfSequenceParameterSetExt
    }
    let codec = format!("avc1.{profile:02X}{constraints:02X}{level:02X}");
    Some((codec, record))
}

/// The profiles whose SPS has `chroma_format_idc` and the bit depths (H.264 7.3.2.1.1).
fn has_chroma_fields(profile: u8) -> bool {
    matches!(
        profile,
        100 | 110 | 122 | 244 | 44 | 83 | 86 | 118 | 128 | 138 | 139 | 134 | 135
    )
}

fn push_unit(record: &mut Vec<u8>, unit: &[u8]) -> Option<()> {
    let length = u16::try_from(unit.len()).ok()?;
    record.extend_from_slice(&length.to_be_bytes());
    record.extend_from_slice(unit);
    Some(())
}

/// Parameter sets arrive bare; tolerate an Annex B start code in front anyway.
fn strip_start_code(unit: &[u8]) -> &[u8] {
    if let Some(rest) = unit.strip_prefix(&[0, 0, 0, 1]) {
        rest
    } else if let Some(rest) = unit.strip_prefix(&[0, 0, 1]) {
        rest
    } else {
        unit
    }
}

#[derive(Debug, PartialEq, Eq)]
struct ChromaInfo {
    chroma_format_idc: u8,
    bit_depth_luma_minus8: u8,
    bit_depth_chroma_minus8: u8,
}

/// Reads `chroma_format_idc` and the bit depths from an SPS of one of those profiles.
fn high_profile_chroma(sps: &[u8]) -> Option<ChromaInfo> {
    // The RBSP: the bytes after the NAL header and the three fixed bytes, without the
    // emulation-prevention bytes (the 3 in 00 00 03).
    let mut rbsp = Vec::with_capacity(sps.len());
    let mut zeros = 0;
    for &byte in sps.get(4..)? {
        if zeros >= 2 && byte == 3 {
            zeros = 0;
            continue;
        }
        zeros = if byte == 0 { zeros + 1 } else { 0 };
        rbsp.push(byte);
    }
    let mut bits = BitReader::new(&rbsp);
    let _seq_parameter_set_id = bits.exp_golomb()?;
    let chroma_format_idc = bits.exp_golomb()?;
    if chroma_format_idc == 3 {
        let _separate_colour_plane = bits.bit()?;
    }
    let bit_depth_luma_minus8 = bits.exp_golomb()?;
    let bit_depth_chroma_minus8 = bits.exp_golomb()?;
    Some(ChromaInfo {
        chroma_format_idc: u8::try_from(chroma_format_idc).ok()?,
        bit_depth_luma_minus8: u8::try_from(bit_depth_luma_minus8).ok()?,
        bit_depth_chroma_minus8: u8::try_from(bit_depth_chroma_minus8).ok()?,
    })
}

struct BitReader<'a> {
    bytes: &'a [u8],
    position: usize,
}

impl<'a> BitReader<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        BitReader { bytes, position: 0 }
    }

    fn bit(&mut self) -> Option<u32> {
        let byte = *self.bytes.get(self.position / 8)?;
        let bit = (byte >> (7 - self.position % 8)) & 1;
        self.position += 1;
        Some(u32::from(bit))
    }

    /// An unsigned Exp-Golomb code, `ue(v)`.
    fn exp_golomb(&mut self) -> Option<u32> {
        let mut leading_zeros = 0;
        while self.bit()? == 0 {
            leading_zeros += 1;
            if leading_zeros > 31 {
                return None;
            }
        }
        let mut value = 0u32;
        for _ in 0..leading_zeros {
            value = (value << 1) | self.bit()?;
        }
        Some((1u32 << leading_zeros) - 1 + value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A Constrained High SPS (profile 100, constraint flags 0x0C, level 3.1) as VideoToolbox
    /// writes them: seq_parameter_set_id 0, chroma_format_idc 1, 8-bit.
    const HIGH_SPS: [u8; 10] = [0x67, 0x64, 0x0C, 0x1F, 0xAC, 0xB4, 0x02, 0x80, 0x2D, 0xD0];
    const PPS: [u8; 4] = [0x68, 0xEE, 0x3C, 0xB0];

    #[test]
    fn builds_the_record_for_a_high_profile_stream() {
        let (codec, record) = avc_decoder_config(&[HIGH_SPS.to_vec(), PPS.to_vec()]).unwrap();
        assert_eq!(codec, "avc1.640C1F");
        let mut expected = vec![1, 0x64, 0x0C, 0x1F, 0xFF, 0xE1, 0, 10];
        expected.extend_from_slice(&HIGH_SPS);
        expected.extend_from_slice(&[1, 0, 4]);
        expected.extend_from_slice(&PPS);
        // 4:2:0, 8-bit luma and chroma, no extensions.
        expected.extend_from_slice(&[0xFD, 0xF8, 0xF8, 0]);
        assert_eq!(record, expected);
    }

    #[test]
    fn reads_the_chroma_format_from_the_sps() {
        // ue(0) = 1, ue(1) = 010, ue(0) = 1, ue(0) = 1 → 1010 11.. = 0xAC.
        assert_eq!(
            high_profile_chroma(&HIGH_SPS),
            Some(ChromaInfo {
                chroma_format_idc: 1,
                bit_depth_luma_minus8: 0,
                bit_depth_chroma_minus8: 0
            })
        );
        // sps id 0, chroma 3 (00100), separate planes 0, luma +2 (011), chroma +2 (011).
        let sps = [0x67, 0xF4, 0x00, 0x1F, 0b1001_0000, 0b1101_1000];
        assert_eq!(
            high_profile_chroma(&sps),
            Some(ChromaInfo {
                chroma_format_idc: 3,
                bit_depth_luma_minus8: 2,
                bit_depth_chroma_minus8: 2
            })
        );
    }

    #[test]
    fn skips_emulation_prevention_bytes() {
        // sps id ue(…) begins after 00 00 03: the 03 must not be read as data.
        let sps = [0x67, 0x64, 0x00, 0x1F, 0x00, 0x00, 0x03, 0x01, 0xAC];
        // RBSP 00 00 01 AC: 23 zeros, a one, 23 more bits → a large sps id, then the chroma
        // fields run past the end.
        assert_eq!(high_profile_chroma(&sps), None);
        let record = avc_decoder_config(&[sps.to_vec(), PPS.to_vec()]).unwrap().1;
        // Falls back to 4:2:0 8-bit when the SPS cannot be read.
        assert_eq!(&record[record.len() - 4..], &[0xFD, 0xF8, 0xF8, 0]);
    }

    #[test]
    fn baseline_streams_have_no_extension() {
        let sps = [0x67, 0x42, 0xC0, 0x1E, 0x95];
        let (codec, record) = avc_decoder_config(&[sps.to_vec(), PPS.to_vec()]).unwrap();
        assert_eq!(codec, "avc1.42C01E");
        assert_eq!(record.len(), 6 + 2 + sps.len() + 1 + 2 + PPS.len());
    }

    #[test]
    fn needs_both_parameter_sets() {
        assert_eq!(avc_decoder_config(&[]), None);
        assert_eq!(avc_decoder_config(&[HIGH_SPS.to_vec()]), None);
        assert_eq!(avc_decoder_config(&[PPS.to_vec()]), None);
        assert_eq!(avc_decoder_config(&[vec![0x67, 0x64], PPS.to_vec()]), None);
    }

    #[test]
    fn tolerates_start_codes() {
        let mut sps = vec![0, 0, 0, 1];
        sps.extend_from_slice(&HIGH_SPS);
        let mut pps = vec![0, 0, 1];
        pps.extend_from_slice(&PPS);
        let plain = avc_decoder_config(&[HIGH_SPS.to_vec(), PPS.to_vec()]);
        assert_eq!(avc_decoder_config(&[sps, pps]), plain);
    }
}
