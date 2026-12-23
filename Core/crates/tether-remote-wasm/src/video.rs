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

/// The colour description of the first SPS among these parameter sets, if it has one.
pub fn parameter_sets_colour(parameter_sets: &[Vec<u8>]) -> Option<VideoColour> {
    parameter_sets
        .iter()
        .map(|unit| strip_start_code(unit))
        .find(|unit| unit.first().is_some_and(|header| header & 0x1F == 7))
        .and_then(sps_colour)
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

/// The RBSP of an SPS: the bytes after the NAL header and the three fixed bytes (profile,
/// constraint flags, level), without the emulation-prevention bytes (the 3 in 00 00 03).
fn sps_rbsp(sps: &[u8]) -> Option<Vec<u8>> {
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
    Some(rbsp)
}

/// Reads `chroma_format_idc` and the bit depths from an SPS of one of those profiles.
fn high_profile_chroma(sps: &[u8]) -> Option<ChromaInfo> {
    let rbsp = sps_rbsp(sps)?;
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

/// The colour description an SPS's VUI gives (H.264 E.2.1): the code points of Table E-3,
/// E-4 and E-5, which are those of ITU-T H.273.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VideoColour {
    pub primaries: u8,
    pub transfer: u8,
    pub matrix: u8,
    pub full_range: bool,
}

impl VideoColour {
    /// The `VideoColorSpaceInit` names WebCodecs uses for these code points; `None` for a code
    /// point it has no name for, which leaves the browser's own default in place.
    pub fn primaries_name(self) -> Option<&'static str> {
        match self.primaries {
            1 => Some("bt709"),
            5 => Some("bt470bg"),
            6 => Some("smpte170m"),
            9 => Some("bt2020"),
            12 => Some("smpte432"),
            _ => None,
        }
    }

    pub fn transfer_name(self) -> Option<&'static str> {
        match self.transfer {
            1 => Some("bt709"),
            6 => Some("smpte170m"),
            8 => Some("linear"),
            13 => Some("iec61966-2-1"),
            16 => Some("pq"),
            18 => Some("hlg"),
            _ => None,
        }
    }

    pub fn matrix_name(self) -> Option<&'static str> {
        match self.matrix {
            0 => Some("rgb"),
            1 => Some("bt709"),
            5 => Some("bt470bg"),
            6 => Some("smpte170m"),
            9 => Some("bt2020-ncl"),
            _ => None,
        }
    }
}

/// The colour description in an SPS's VUI, or `None` when the SPS has none or cannot be read.
/// The host's encoder writes one into every SPS: Display P3 primaries for a display whose
/// pictures are Display P3, BT.709 otherwise.
pub fn sps_colour(sps: &[u8]) -> Option<VideoColour> {
    let sps = strip_start_code(sps);
    if sps.len() < 4 || sps[0] & 0x1F != 7 {
        return None;
    }
    let profile = sps[1];
    let rbsp = sps_rbsp(sps)?;
    let mut bits = BitReader::new(&rbsp);
    let _seq_parameter_set_id = bits.exp_golomb()?;
    if has_chroma_fields(profile) {
        let chroma_format_idc = bits.exp_golomb()?;
        if chroma_format_idc == 3 {
            bits.bit()?; // separate_colour_plane_flag
        }
        bits.exp_golomb()?; // bit_depth_luma_minus8
        bits.exp_golomb()?; // bit_depth_chroma_minus8
        bits.bit()?; // qpprime_y_zero_transform_bypass_flag
        if bits.bit()? == 1 {
            // seq_scaling_matrix_present_flag: skip each list present (7.3.2.1.1.1).
            let lists = if chroma_format_idc == 3 { 12 } else { 8 };
            for list in 0..lists {
                if bits.bit()? == 1 {
                    bits.skip_scaling_list(if list < 6 { 16 } else { 64 })?;
                }
            }
        }
    }
    bits.exp_golomb()?; // log2_max_frame_num_minus4
    match bits.exp_golomb()? {
        0 => {
            bits.exp_golomb()?; // log2_max_pic_order_cnt_lsb_minus4
        }
        1 => {
            bits.bit()?; // delta_pic_order_always_zero_flag
            bits.signed_exp_golomb()?; // offset_for_non_ref_pic
            bits.signed_exp_golomb()?; // offset_for_top_to_bottom_field
            let cycle = bits.exp_golomb()?;
            if cycle > 255 {
                return None;
            }
            for _ in 0..cycle {
                bits.signed_exp_golomb()?;
            }
        }
        _ => {}
    }
    bits.exp_golomb()?; // max_num_ref_frames
    bits.bit()?; // gaps_in_frame_num_value_allowed_flag
    bits.exp_golomb()?; // pic_width_in_mbs_minus1
    bits.exp_golomb()?; // pic_height_in_map_units_minus1
    if bits.bit()? == 0 {
        bits.bit()?; // mb_adaptive_frame_field_flag, when frame_mbs_only_flag is 0
    }
    bits.bit()?; // direct_8x8_inference_flag
    if bits.bit()? == 1 {
        for _ in 0..4 {
            bits.exp_golomb()?; // frame_crop_*_offset
        }
    }
    if bits.bit()? == 0 {
        return None; // no vui_parameters
    }
    if bits.bit()? == 1 {
        // aspect_ratio_info_present_flag
        if bits.bits(8)? == 255 {
            bits.bits(32)?; // Extended_SAR: sar_width, sar_height
        }
    }
    if bits.bit()? == 1 {
        bits.bit()?; // overscan_appropriate_flag
    }
    if bits.bit()? == 0 {
        return None; // no video_signal_type
    }
    bits.bits(3)?; // video_format
    let full_range = bits.bit()? == 1;
    if bits.bit()? == 0 {
        return None; // no colour_description
    }
    Some(VideoColour {
        primaries: bits.bits(8)? as u8,
        transfer: bits.bits(8)? as u8,
        matrix: bits.bits(8)? as u8,
        full_range,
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

    /// A signed Exp-Golomb code, `se(v)`.
    fn signed_exp_golomb(&mut self) -> Option<i64> {
        let code = i64::from(self.exp_golomb()?);
        Some(if code % 2 == 1 {
            (code + 1) / 2
        } else {
            -(code / 2)
        })
    }

    /// `count` bits (at most 32) as an unsigned number.
    fn bits(&mut self, count: u32) -> Option<u32> {
        let mut value = 0u32;
        for _ in 0..count {
            value = (value << 1) | self.bit()?;
        }
        Some(value)
    }

    /// Skips a `scaling_list` of `size` entries (H.264 7.3.2.1.1.1).
    fn skip_scaling_list(&mut self, size: usize) -> Option<()> {
        let (mut last, mut next) = (8i64, 8i64);
        for _ in 0..size {
            if next != 0 {
                let delta = self.signed_exp_golomb()?;
                next = (last + delta + 256).rem_euclid(256);
            }
            if next != 0 {
                last = next;
            }
        }
        Some(())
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
    /// Writes an SPS bit by bit, adding emulation-prevention bytes as an encoder does.
    struct SpsWriter {
        bits: Vec<u8>,
    }

    impl SpsWriter {
        fn new() -> Self {
            SpsWriter { bits: Vec::new() }
        }
        fn bits(mut self, value: u32, count: u32) -> Self {
            for shift in (0..count).rev() {
                self.bits.push(((value >> shift) & 1) as u8);
            }
            self
        }
        fn ue(self, value: u32) -> Self {
            let code = value + 1;
            let length = 32 - code.leading_zeros();
            self.bits(0, length - 1).bits(code, length)
        }
        fn se(self, value: i32) -> Self {
            let code = if value > 0 { 2 * value - 1 } else { -2 * value };
            self.ue(code as u32)
        }
        fn finish(mut self, header: [u8; 4]) -> Vec<u8> {
            self.bits.push(1); // rbsp_stop_one_bit
            while !self.bits.len().is_multiple_of(8) {
                self.bits.push(0);
            }
            let mut unit = header.to_vec();
            let mut zeros = 0;
            for chunk in self.bits.chunks(8) {
                let byte = chunk.iter().fold(0u8, |byte, bit| (byte << 1) | bit);
                if zeros >= 2 && byte <= 3 {
                    unit.push(3);
                    zeros = 0;
                }
                zeros = if byte == 0 { zeros + 1 } else { 0 };
                unit.push(byte);
            }
            unit
        }
    }

    /// The VUI that ends an SPS: video signal type with a colour description.
    fn with_colour(writer: SpsWriter, primaries: u32, transfer: u32, matrix: u32) -> SpsWriter {
        writer
            .bits(1, 1) // vui_parameters_present_flag
            .bits(0, 1) // aspect_ratio_info_present_flag
            .bits(0, 1) // overscan_info_present_flag
            .bits(1, 1) // video_signal_type_present_flag
            .bits(5, 3) // video_format: unspecified
            .bits(0, 1) // video_full_range_flag
            .bits(1, 1) // colour_description_present_flag
            .bits(primaries, 8)
            .bits(transfer, 8)
            .bits(matrix, 8)
            .bits(0, 1) // chroma_loc_info_present_flag, and the rest of the VUI absent
    }

    /// A Constrained High SPS for 1280x720 as VideoToolbox writes them, up to its VUI.
    fn high_sps_body() -> SpsWriter {
        SpsWriter::new()
            .ue(0) // seq_parameter_set_id
            .ue(1) // chroma_format_idc
            .ue(0)
            .ue(0) // bit depths
            .bits(0, 1) // qpprime_y_zero_transform_bypass_flag
            .bits(0, 1) // seq_scaling_matrix_present_flag
            .ue(0) // log2_max_frame_num_minus4
            .ue(2) // pic_order_cnt_type
            .ue(1) // max_num_ref_frames
            .bits(0, 1) // gaps_in_frame_num_value_allowed_flag
            .ue(79) // pic_width_in_mbs_minus1
            .ue(44) // pic_height_in_map_units_minus1
            .bits(1, 1) // frame_mbs_only_flag
            .bits(1, 1) // direct_8x8_inference_flag
            .bits(0, 1) // frame_cropping_flag
    }

    #[test]
    fn reads_display_p3_from_the_vui() {
        let sps = with_colour(high_sps_body(), 12, 1, 1).finish([0x67, 0x64, 0x0C, 0x1F]);
        let colour = sps_colour(&sps).unwrap();
        assert_eq!(
            colour,
            VideoColour {
                primaries: 12,
                transfer: 1,
                matrix: 1,
                full_range: false
            }
        );
        assert_eq!(colour.primaries_name(), Some("smpte432"));
        assert_eq!(colour.transfer_name(), Some("bt709"));
        assert_eq!(colour.matrix_name(), Some("bt709"));
        assert_eq!(
            parameter_sets_colour(&[PPS.to_vec(), sps.clone()]),
            Some(colour)
        );
        // The decoder configuration is unchanged by the VUI.
        let (codec, _) = avc_decoder_config(&[sps, PPS.to_vec()]).unwrap();
        assert_eq!(codec, "avc1.640C1F");
    }

    #[test]
    fn skips_scaling_lists_pic_order_cycles_cropping_and_aspect_ratio() {
        let mut writer = SpsWriter::new()
            .ue(0)
            .ue(3) // 4:4:4: twelve scaling lists and a separate-planes flag
            .bits(0, 1)
            .ue(2)
            .ue(2)
            .bits(0, 1)
            .bits(1, 1); // seq_scaling_matrix_present_flag
        for list in 0..12 {
            writer = writer.bits(1, 1);
            let size = if list < 6 { 16 } else { 64 };
            // Deltas that reach zero part way: the rest of the list repeats the last scale.
            writer = writer.se(5).se(-3);
            if size > 2 {
                writer = writer.se(-10); // next scale 0: no more deltas in this list
            }
        }
        writer = writer
            .ue(4)
            .ue(1) // pic_order_cnt_type 1
            .bits(0, 1)
            .se(-2)
            .se(3)
            .ue(2)
            .se(1)
            .se(-1)
            .ue(4)
            .bits(1, 1)
            .ue(119)
            .ue(67)
            .bits(0, 1) // frame_mbs_only_flag 0: an mb_adaptive_frame_field_flag follows
            .bits(1, 1)
            .bits(1, 1)
            .bits(1, 1) // frame_cropping_flag
            .ue(0)
            .ue(0)
            .ue(0)
            .ue(4)
            .bits(1, 1) // vui_parameters_present_flag
            .bits(1, 1) // aspect_ratio_info_present_flag
            .bits(255, 8) // Extended_SAR
            .bits(4, 16)
            .bits(3, 16)
            .bits(1, 1) // overscan_info_present_flag
            .bits(0, 1)
            .bits(1, 1) // video_signal_type_present_flag
            .bits(5, 3)
            .bits(1, 1) // full range
            .bits(1, 1)
            .bits(1, 8)
            .bits(13, 8)
            .bits(1, 8);
        let sps = writer.finish([0x67, 0xF4, 0x00, 0x28]);
        assert_eq!(
            sps_colour(&sps),
            Some(VideoColour {
                primaries: 1,
                transfer: 13,
                matrix: 1,
                full_range: true
            })
        );
    }

    #[test]
    fn reads_a_baseline_sps_with_a_start_code() {
        let body = SpsWriter::new()
            .ue(0)
            .ue(0)
            .ue(0) // pic_order_cnt_type 0
            .ue(0)
            .ue(1)
            .bits(0, 1)
            .ue(39)
            .ue(29)
            .bits(1, 1)
            .bits(1, 1)
            .bits(0, 1);
        let mut sps = vec![0, 0, 0, 1];
        sps.extend(with_colour(body, 1, 1, 1).finish([0x67, 0x42, 0xC0, 0x1E]));
        assert_eq!(sps_colour(&sps).map(|colour| colour.primaries), Some(1));
    }

    #[test]
    fn has_no_colour_without_a_description() {
        // No VUI at all.
        let none = high_sps_body().bits(0, 1).finish([0x67, 0x64, 0x0C, 0x1F]);
        assert_eq!(sps_colour(&none), None);
        // A VUI without a video signal type.
        let bare = high_sps_body()
            .bits(1, 1)
            .bits(0, 1)
            .bits(0, 1)
            .bits(0, 1)
            .finish([0x67, 0x64, 0x0C, 0x1F]);
        assert_eq!(sps_colour(&bare), None);
        // Cut short, a PPS, and nothing.
        let sps = with_colour(high_sps_body(), 12, 1, 1).finish([0x67, 0x64, 0x0C, 0x1F]);
        assert_eq!(sps_colour(&sps[..sps.len() - 4]), None);
        assert_eq!(sps_colour(&PPS), None);
        assert_eq!(sps_colour(&HIGH_SPS), None);
        assert_eq!(parameter_sets_colour(&[]), None);
        // Code points WebCodecs has no name for are left to the browser.
        let odd = VideoColour {
            primaries: 22,
            transfer: 2,
            matrix: 2,
            full_range: false,
        };
        assert_eq!(
            (odd.primaries_name(), odd.transfer_name(), odd.matrix_name()),
            (None, None, None)
        );
    }
}
