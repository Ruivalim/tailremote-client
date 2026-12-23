//! Annex B (start code framed) to AVCC/HVCC (length prefixed) conversion,
//! and extraction of the parameter sets a decoder needs up front.
//!
//! The host sends each access unit as Annex B. Apple's decoders want the
//! parameter sets separately (to build the format description) and the
//! slices with 4 byte big endian length prefixes.

use tr_core::Codec;

/// Split an Annex B buffer into NAL units (without start codes). Accepts both
/// 3 and 4 byte start codes. Trailing zero bytes of a NAL unit belong to the
/// next start code and are dropped, as the spec says.
pub fn split_nals(data: &[u8]) -> Vec<&[u8]> {
    let mut starts = Vec::new();
    let mut i = 0;
    while i + 3 <= data.len() {
        if data[i] == 0 && data[i + 1] == 0 && data[i + 2] == 1 {
            starts.push(i + 3);
            i += 3;
        } else {
            i += 1;
        }
    }
    let mut out = Vec::with_capacity(starts.len());
    for (k, &s) in starts.iter().enumerate() {
        // End is the next start code (minus its 3 bytes), or the buffer end.
        let mut e = starts.get(k + 1).map_or(data.len(), |&n| n - 3);
        while e > s && data[e - 1] == 0 {
            e -= 1;
        }
        if e > s {
            out.push(&data[s..e]);
        }
    }
    out
}

/// NAL unit type for the codec, or `None` for an empty unit.
pub fn nal_type(codec: Codec, nal: &[u8]) -> Option<u8> {
    let h = *nal.first()?;
    Some(match codec {
        Codec::H264 => h & 0x1f,
        Codec::H265 => (h >> 1) & 0x3f,
    })
}

/// An access unit, split into what the decoder setup needs and what goes
/// into the sample.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct AccessUnit<'a> {
    /// Parameter sets in the order the format description wants them:
    /// H.264 SPS then PPS; H.265 VPS, SPS, PPS. Empty when the unit has none.
    pub parameter_sets: Vec<&'a [u8]>,
    /// Everything else, length prefixed (4 byte big endian).
    pub avcc: Vec<u8>,
}

impl AccessUnit<'_> {
    /// True when the parameter sets are complete enough to build a format
    /// description.
    pub fn has_complete_parameter_sets(&self, codec: Codec) -> bool {
        let n = match codec {
            Codec::H264 => 2,
            Codec::H265 => 3,
        };
        self.parameter_sets.len() >= n
    }
}

/// Parse one Annex B access unit. Access unit delimiters are dropped (they
/// mean nothing inside a sample buffer); parameter sets are pulled out, the
/// rest is length prefixed. If the unit repeats a parameter set type, the
/// last one wins.
pub fn parse_access_unit(codec: Codec, data: &[u8]) -> AccessUnit<'_> {
    let order: &[u8] = match codec {
        Codec::H264 => &[7, 8],
        Codec::H265 => &[32, 33, 34],
    };
    let aud = match codec {
        Codec::H264 => 9,
        Codec::H265 => 35,
    };
    let mut sets: [Option<&[u8]>; 3] = [None; 3];
    let mut avcc = Vec::with_capacity(data.len() + 16);
    for nal in split_nals(data) {
        let Some(t) = nal_type(codec, nal) else {
            continue;
        };
        if let Some(slot) = order.iter().position(|&o| o == t) {
            sets[slot] = Some(nal);
        } else if t != aud {
            avcc.extend_from_slice(&(nal.len() as u32).to_be_bytes());
            avcc.extend_from_slice(nal);
        }
    }
    let parameter_sets = if sets[..order.len()].iter().all(Option::is_some) {
        sets[..order.len()].iter().flatten().copied().collect()
    } else {
        // A partial set is useless for building a format description.
        Vec::new()
    };
    AccessUnit {
        parameter_sets,
        avcc,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SPS: &[u8] = &[0x67, 0x64, 0x00, 0x34, 0xac];
    const PPS: &[u8] = &[0x68, 0xee, 0x3c, 0x80];
    const IDR: &[u8] = &[0x65, 0x88, 0x84, 0x00, 0x10];
    const AUD: &[u8] = &[0x09, 0xf0];

    fn annexb(nals: &[&[u8]], four: bool) -> Vec<u8> {
        let mut v = Vec::new();
        for n in nals {
            if four {
                v.push(0);
            }
            v.extend_from_slice(&[0, 0, 1]);
            v.extend_from_slice(n);
        }
        v
    }

    #[test]
    fn splits_three_and_four_byte_start_codes() {
        let mut data = annexb(&[SPS], true);
        data.extend(annexb(&[PPS, IDR], false));
        assert_eq!(split_nals(&data), vec![SPS, PPS, IDR]);
    }

    #[test]
    fn nal_ending_in_zero_is_trimmed_only_at_the_boundary() {
        // IDR ends in 0x10; one ending in 0x00 before the next 4 byte start
        // code loses that zero (trailing_zero_8bits), never inner zeros.
        let nal: &[u8] = &[0x65, 0x00, 0x00, 0x03, 0x01, 0x00];
        let data = annexb(&[nal, PPS], true);
        let got = split_nals(&data);
        assert_eq!(got[0], &nal[..5]);
        assert_eq!(got[1], PPS);
    }

    #[test]
    fn garbage_and_empty_input_yield_nothing() {
        assert!(split_nals(&[]).is_empty());
        assert!(split_nals(&[1, 2, 3, 4]).is_empty());
        assert!(split_nals(&[0, 0, 1]).is_empty());
        assert!(split_nals(&[0, 0, 1, 0, 0, 1]).is_empty());
    }

    #[test]
    fn keyframe_yields_sps_pps_and_length_prefixed_slice() {
        let data = annexb(&[AUD, SPS, PPS, IDR], true);
        let au = parse_access_unit(Codec::H264, &data);
        assert_eq!(au.parameter_sets, vec![SPS, PPS]);
        assert!(au.has_complete_parameter_sets(Codec::H264));
        let mut want = (IDR.len() as u32).to_be_bytes().to_vec();
        want.extend_from_slice(IDR);
        assert_eq!(au.avcc, want, "AUD dropped, IDR length prefixed");
    }

    #[test]
    fn delta_frame_has_no_parameter_sets() {
        let p: &[u8] = &[0x41, 0x9a, 0x00, 0x22];
        let data = annexb(&[p], false);
        let au = parse_access_unit(Codec::H264, &data);
        assert!(au.parameter_sets.is_empty());
        assert_eq!(&au.avcc[..4], &[0, 0, 0, 4]);
        assert_eq!(&au.avcc[4..], p);
    }

    #[test]
    fn sps_without_pps_is_not_a_usable_set() {
        let data = annexb(&[SPS, IDR], true);
        let au = parse_access_unit(Codec::H264, &data);
        assert!(au.parameter_sets.is_empty());
        assert!(!au.has_complete_parameter_sets(Codec::H264));
        // The IDR still goes through.
        assert_eq!(au.avcc.len(), 4 + IDR.len());
    }

    #[test]
    fn multiple_slices_each_get_a_prefix() {
        let s1: &[u8] = &[0x65, 1, 2];
        let s2: &[u8] = &[0x65, 3, 4, 5, 6];
        let data = annexb(&[SPS, PPS, s1, s2], true);
        let au = parse_access_unit(Codec::H264, &data);
        assert_eq!(au.avcc, [&[0, 0, 0, 3][..], s1, &[0, 0, 0, 5], s2].concat());
    }

    #[test]
    fn hevc_types_and_order() {
        // VPS 32, SPS 33, PPS 34, IDR_W_RADL 19, AUD 35; two byte headers.
        let vps: &[u8] = &[0x40, 0x01, 0xaa];
        let sps: &[u8] = &[0x42, 0x01, 0xbb];
        let pps: &[u8] = &[0x44, 0x01, 0xcc];
        let idr: &[u8] = &[0x26, 0x01, 0xdd];
        let aud: &[u8] = &[0x46, 0x01, 0x50];
        // Out of order on purpose: the description wants VPS, SPS, PPS.
        let data = annexb(&[aud, pps, vps, sps, idr], true);
        let au = parse_access_unit(Codec::H265, &data);
        assert_eq!(au.parameter_sets, vec![vps, sps, pps]);
        assert!(au.has_complete_parameter_sets(Codec::H265));
        assert_eq!(&au.avcc[4..], idr);
    }
}
