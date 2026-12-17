use rust_h264::decoder::{ChromaFormat, Decoder, Frame};
use rust_h264::nal::{NalUnitType, SpsInfo, parse_avcc, parse_avcc_config, parse_sps_info};
use wasm_bindgen::prelude::*;

const BAD_CONFIG: &str = "Invalid H.264 configuration.";
const BAD_PICTURE: &str = "Invalid H.264 picture.";
const UNSUPPORTED: &str = "Unsupported H.264 format or dimensions.";

#[wasm_bindgen]
pub struct SoftwareDecoder {
    decoder: Decoder,
    info: SpsInfo,
    started: bool,
}

#[wasm_bindgen]
impl SoftwareDecoder {
    #[wasm_bindgen(constructor)]
    pub fn new(description: &[u8]) -> Result<SoftwareDecoder, &'static str> {
        if description.len() > 128 * 1024 {
            return Err(BAD_CONFIG);
        }
        let config = parse_avcc_config(description).map_err(|_| BAD_CONFIG)?;
        if config.length_size != 4 || config.sps_nals.len() != 1 || config.pps_nals.len() != 1 {
            return Err(BAD_CONFIG);
        }
        let sps = &config.sps_nals[0];
        let pps = &config.pps_nals[0];
        if pps.nal_unit_type != NalUnitType::Pps {
            return Err(BAD_CONFIG);
        }
        let info = parse_sps_info(sps).map_err(|_| BAD_CONFIG)?;
        check_format(&info)?;
        let mut decoder = Decoder::new();
        decoder.decode_nal(sps).map_err(|_| BAD_CONFIG)?;
        decoder.decode_nal(pps).map_err(|_| BAD_CONFIG)?;
        Ok(Self {
            decoder,
            info,
            started: false,
        })
    }

    #[wasm_bindgen(getter)]
    pub fn width(&self) -> u32 {
        self.info.width
    }

    #[wasm_bindgen(getter)]
    pub fn height(&self) -> u32 {
        self.info.height
    }

    pub fn decode(&mut self, sample: &[u8]) -> Result<Vec<u8>, &'static str> {
        check_sample(sample)?;
        for unit in parse_avcc(sample, 4) {
            match unit.nal_unit_type {
                NalUnitType::SliceIdr => self.started = true,
                NalUnitType::Slice if self.started => {}
                NalUnitType::Slice => return Err(BAD_PICTURE),
                _ => continue,
            }
            if self
                .decoder
                .decode_nal(&unit)
                .map_err(|_| BAD_PICTURE)?
                .is_some()
            {
                return Err(BAD_PICTURE);
            }
        }
        let frame = self.decoder.flush().ok_or(BAD_PICTURE)?;
        if frame.width != self.width()
            || frame.height != self.height()
            || frame.bit_depth != 8
            || frame.chroma_format != ChromaFormat::Yuv420
        {
            return Err(UNSUPPORTED);
        }
        Ok(rgba(&frame, self.info.full_range, self.info.matrix))
    }
}

fn check_format(info: &SpsInfo) -> Result<(), &'static str> {
    if !info.progressive
        || info.bit_depth_luma != 8
        || info.bit_depth_chroma != 8
        || info.chroma_format != 1
        || info.reference_frames > 16
        || info.coded_width > 4096
        || info.coded_height > 4096
        || info.coded_width * info.coded_height > 4096 * 2176
        || info.coded_width * info.coded_height * info.reference_frames > 48 * 1024 * 1024
        || !(2..=info.coded_width).contains(&info.width)
        || !(2..=info.coded_height).contains(&info.height)
        || !info.width.is_multiple_of(2)
        || !info.height.is_multiple_of(2)
    {
        return Err(UNSUPPORTED);
    }
    Ok(())
}

fn check_sample(mut bytes: &[u8]) -> Result<(), &'static str> {
    if bytes.is_empty() || bytes.len() > 16 * 1024 * 1024 {
        return Err(BAD_PICTURE);
    }
    for _ in 0..128 {
        let (header, payload) = bytes.split_first_chunk::<4>().ok_or(BAD_PICTURE)?;
        let length = u32::from_be_bytes(*header) as usize;
        if length == 0 || length > payload.len() || payload[0] & 0x80 != 0 {
            return Err(BAD_PICTURE);
        }
        bytes = &payload[length..];
        if bytes.is_empty() {
            return Ok(());
        }
    }
    Err(BAD_PICTURE)
}

fn rgba(frame: &Frame, full_range: bool, matrix: u8) -> Vec<u8> {
    let (red_cr, green_cb, green_cr, blue_cb) = match (full_range, matrix) {
        (true, 5 | 6) => (359, 88, 183, 454),
        (false, 5 | 6) => (409, 100, 208, 516),
        (true, _) => (403, 48, 120, 475),
        (false, _) => (459, 55, 136, 541),
    };
    let (offset, scale) = if full_range { (0, 256) } else { (16, 298) };
    let width = frame.width as usize;
    let mut pixels = vec![0; frame.y.len() * 4];
    for (row, (luma, output)) in frame
        .y
        .chunks_exact(width)
        .zip(pixels.chunks_exact_mut(width * 4))
        .enumerate()
    {
        let chroma = row / 2 * (width / 2);
        for (column, (pair, dest)) in luma
            .as_chunks::<2>()
            .0
            .iter()
            .zip(output.as_chunks_mut::<8>().0)
            .enumerate()
        {
            let cb = i32::from(frame.u[chroma + column]) - 128;
            let cr = i32::from(frame.v[chroma + column]) - 128;
            let red = red_cr * cr;
            let green = -green_cb * cb - green_cr * cr;
            let blue = blue_cb * cb;
            for (sample, pixel) in pair.iter().zip(dest.as_chunks_mut::<4>().0) {
                let brightness = scale * (i32::from(*sample) - offset) + 128;
                pixel[0] = ((brightness + red) >> 8).clamp(0, 255) as u8;
                pixel[1] = ((brightness + green) >> 8).clamp(0, 255) as u8;
                pixel[2] = ((brightness + blue) >> 8).clamp(0, 255) as u8;
                pixel[3] = 255;
            }
        }
    }
    pixels
}

#[cfg(test)]
mod tests {
    use super::*;

    const CONFIG: &str =
        "0164000affe1001b6764000aacb44bf11350202064000003000400000300f23c489a8001000568ee0f2c8b";
    const RED: &str = "0000001a65888404bffee8c9fccb2b2fe3d437b34629b349a71bb0702fe1";
    const BLUE: &str = "0000001d419a22087fd1dbfe49d9fff884b874de6595eec1dccfa58fcc0608f7c0";

    fn bytes(hex: &str) -> Vec<u8> {
        (0..hex.len())
            .step_by(2)
            .map(|pos| u8::from_str_radix(&hex[pos..pos + 2], 16).unwrap())
            .collect()
    }

    #[test]
    fn high_profile_outputs_each_cropped_picture_without_waiting_for_the_next() {
        let mut decoder = SoftwareDecoder::new(&bytes(CONFIG)).unwrap();
        assert_eq!((decoder.width(), decoder.height()), (32, 18));
        for (fixture, channel) in [(RED, 0), (BLUE, 2), (RED, 0)] {
            let pixels = decoder.decode(&bytes(fixture)).unwrap();
            assert_eq!(pixels.len(), 32 * 18 * 4);
            for pixel in pixels.as_chunks::<4>().0 {
                assert!(pixel[channel] > 245 && pixel[1] < 10 && pixel[2 - channel] < 10);
                assert_eq!(pixel[3], 255);
            }
        }
    }

    #[test]
    fn rejects_truncation_extra_pictures_and_a_missing_reference() {
        let config = bytes(CONFIG);
        for end in 0..config.len() {
            assert!(SoftwareDecoder::new(&config[..end]).is_err());
        }
        let mut decoder = SoftwareDecoder::new(&config).unwrap();
        let red = bytes(RED);
        for end in 0..red.len() {
            assert!(decoder.decode(&red[..end]).is_err());
        }
        assert!(decoder.decode(&bytes(BLUE)).is_err());
        assert!(decoder.decode(&red.repeat(2)).is_err());
        for bad in ["00000000", "ffffffff01", "0000000190", "0000000109"] {
            assert!(check_sample(&bytes(bad).repeat(129)).is_err());
        }
    }

    #[test]
    fn accepts_video_toolbox_constrained_high_with_sixteen_references() {
        let config = bytes(
            "01640c1effe1001527640c1eac1314110e0f79249a80808083c201084601000428ee3cb0fdf8f800",
        );
        let decoder = SoftwareDecoder::new(&config).unwrap();
        assert_eq!(decoder.info.reference_frames, 16);
        assert_eq!((decoder.width(), decoder.height()), (218, 474));
    }

    #[test]
    fn bounds_coded_size_before_allocating_cropped_frames() {
        let mut info = SoftwareDecoder::new(&bytes(CONFIG)).unwrap().info;
        info.coded_width = u32::MAX;
        assert!(check_format(&info).is_err());
        info.coded_width = 4096;
        info.coded_height = 4096;
        assert!(check_format(&info).is_err());
        info.coded_height = 2160;
        assert!(check_format(&info).is_ok());
        info.reference_frames = 16;
        assert!(check_format(&info).is_err());
        info.coded_width = 512;
        info.reference_frames = 17;
        assert!(check_format(&info).is_err());
    }
}
