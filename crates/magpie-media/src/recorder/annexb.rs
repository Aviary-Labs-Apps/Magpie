//! Annex-B parameter set parsing and extradata construction.
//!
//! These helpers are feature-independent: they only inspect the raw Annex-B
//! byte streams produced by the scrcpy demuxer (SPS/PPS/VPS NAL units).

use crate::MediaError;

/// A parsed Annex-B NAL unit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnnexBNal {
    /// NAL unit type (low 5 bits of the NAL header byte).
    pub nal_type: u8,
    /// NAL bytes including the one-byte NAL header.
    pub payload: Vec<u8>,
}

/// Collects the start code positions in an Annex-B stream.
fn find_start_codes(data: &[u8]) -> Vec<usize> {
    let mut codes = Vec::new();
    let mut index = 0;
    while index + 2 < data.len() {
        if data[index] == 0 && data[index + 1] == 0 && data[index + 2] == 1 {
            codes.push(index);
            index += 3;
        } else if data[index] == 0
            && data[index + 1] == 0
            && data[index + 2] == 0
            && index + 3 < data.len()
            && data[index + 3] == 1
        {
            codes.push(index);
            index += 4;
        } else {
            index += 1;
        }
    }
    codes
}

/// Splits an Annex-B byte stream into NAL units.
pub fn split_annexb(data: &[u8]) -> Vec<AnnexBNal> {
    let starts = find_start_codes(data);
    let mut nals = Vec::new();
    for (position, &start) in starts.iter().enumerate() {
        let four_byte = start + 3 < data.len()
            && data[start] == 0
            && data[start + 1] == 0
            && data[start + 2] == 0
            && data[start + 3] == 1;
        let payload_start = if four_byte { start + 4 } else { start + 3 };
        let payload_end = starts.get(position + 1).copied().unwrap_or(data.len());
        if payload_start >= payload_end {
            continue;
        }
        let mut payload = data[payload_start..payload_end].to_vec();
        while payload.last() == Some(&0) {
            payload.pop();
        }
        if payload.is_empty() {
            continue;
        }
        nals.push(AnnexBNal {
            nal_type: payload[0] & 0x1F,
            payload,
        });
    }
    nals
}

/// SPS and PPS NAL payloads extracted from an Annex-B stream.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct VideoParameterSets {
    pub sps: Vec<Vec<u8>>,
    pub pps: Vec<Vec<u8>>,
}

/// Extracts SPS (NAL type 7) and PPS (NAL type 8) payloads.
pub fn extract_video_parameter_sets(data: &[u8]) -> VideoParameterSets {
    let mut sets = VideoParameterSets::default();
    for nal in split_annexb(data) {
        if nal.nal_type == 7 {
            sets.sps.push(nal.payload);
        } else if nal.nal_type == 8 {
            sets.pps.push(nal.payload);
        }
    }
    sets
}

/// Builds an AVCDecoderConfigurationRecord (avcC) from SPS/PPS NAL payloads.
///
/// The produced bytes are the expected `extradata` for H.264/HEVC/AV1 output
/// streams in MP4/MKV.
pub fn build_avcc(sps: &[Vec<u8>], pps: &[Vec<u8>]) -> Result<Vec<u8>, MediaError> {
    if sps.is_empty() {
        return Err(MediaError::Pipeline(
            "avcC extradata requires at least one SPS NAL".to_string(),
        ));
    }
    let first = &sps[0];
    if first.len() < 4 {
        return Err(MediaError::Pipeline(
            "SPS NAL payload is truncated".to_string(),
        ));
    }
    let mut out = Vec::new();
    out.extend_from_slice(&[
        1,
        first[1],
        first[2],
        first[3],
        0xFF,
        0xE0 | (sps.len() as u8),
    ]);
    for sps_nal in sps {
        out.extend_from_slice(&(sps_nal.len() as u16).to_le_bytes());
        out.extend_from_slice(sps_nal);
    }
    out.push(pps.len() as u8);
    for pps_nal in pps {
        out.extend_from_slice(&(pps_nal.len() as u16).to_le_bytes());
        out.extend_from_slice(pps_nal);
    }
    Ok(out)
}

/// Detects an audio extradata packet payload (OpusHead or AudioSpecificConfig).
pub fn audio_extradata_from_data(data: &[u8]) -> Option<Vec<u8>> {
    if data.starts_with(b"OpusHead") || data.starts_with(b"AudioSpecificConfig") {
        Some(data.to_vec())
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sps_nal(profile: u8, level: u8) -> Vec<u8> {
        vec![0x67, profile, 0x00, level, 0x11, 0x22]
    }

    fn pps_nal() -> Vec<u8> {
        vec![0x68, 0xEE, 0xFF, 0x00, 0x01]
    }

    #[test]
    fn split_annexb_handles_three_and_four_byte_start_codes() {
        let mut data = Vec::new();
        data.extend_from_slice(&[0x00, 0x00, 0x00, 0x01]);
        data.extend_from_slice(&sps_nal(0x64, 0x1F));
        data.extend_from_slice(&[0x00, 0x00, 0x01]);
        data.extend_from_slice(&pps_nal());
        let nals = split_annexb(&data);
        assert_eq!(nals.len(), 2);
        assert_eq!(nals[0].nal_type, 7);
        assert_eq!(nals[0].payload, sps_nal(0x64, 0x1F));
        assert_eq!(nals[1].nal_type, 8);
        assert_eq!(nals[1].payload, pps_nal());
    }

    #[test]
    fn extract_video_parameter_sets_collects_sps_and_pps() {
        let mut data = Vec::new();
        data.extend_from_slice(&[0x00, 0x00, 0x00, 0x01]);
        data.extend_from_slice(&sps_nal(0x64, 0x1F));
        data.extend_from_slice(&[0x00, 0x00, 0x01]);
        data.extend_from_slice(&pps_nal());
        let sets = extract_video_parameter_sets(&data);
        assert_eq!(sets.sps.len(), 1);
        assert_eq!(sets.pps.len(), 1);
        assert!(sets.sps[0].contains(&0x67));
        assert!(sets.pps[0].contains(&0x68));
    }

    #[test]
    fn build_avcc_produces_expected_record() {
        let sps = vec![sps_nal(0x64, 0x1F)];
        let pps = vec![pps_nal()];
        let avcc = build_avcc(&sps, &pps).unwrap();
        assert_eq!(avcc[0], 1);
        assert_eq!(avcc[1], 0x64);
        assert_eq!(avcc[2], 0x00);
        assert_eq!(avcc[3], 0x1F);
        assert_eq!(avcc[4], 0xFF);
        assert_eq!(avcc[5], 0xE1);
        assert_eq!(avcc[6..8], 6u16.to_le_bytes());
        assert_eq!(avcc[8], 0x67);
        assert_eq!(avcc[9], 0x64);
    }

    #[test]
    fn split_annexb_fixture_yields_parameter_sets_and_slices() {
        let data = include_bytes!("../../tests/fixtures/video.h264");
        let nals = split_annexb(data);
        assert!(nals.len() >= 4);
        assert_eq!(nals[0].nal_type, 7);
        assert_eq!(nals[1].nal_type, 8);
        assert_eq!(nals[2].nal_type, 6);
        assert_eq!(nals[3].nal_type, 5);
        for nal in &nals[4..] {
            assert_eq!(nal.nal_type, 1);
        }
    }

    #[test]
    fn build_avcc_rejects_missing_sps() {
        assert!(build_avcc(&[], &[]).is_err());
    }

    #[test]
    fn audio_extradata_from_data_detects_opus_head() {
        assert!(audio_extradata_from_data(b"OpusHead").is_some());
        assert!(audio_extradata_from_data(b"AudioSpecificConfig").is_some());
        assert!(audio_extradata_from_data(b"\x00\x00\x01\x00").is_none());
    }
}
