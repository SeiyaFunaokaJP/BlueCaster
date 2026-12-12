//! Developer mode's SBC bitpool above 53 (issue #839): the configuration
//! and the encoder go up to the sink's largest bitpool, at most 250, and a
//! frame still fits the MTU. Its own test binary, as the override is
//! global.

use codec::caps::{ConfigRequest, RemoteCaps, SbcCapabilities};
use codec::dev::{DevOverrides, set_overrides};
use codec::sbc::SbcEncoder;
use codec::{CodecKind, Encoder, EncoderConfig, Pcm, PeerParams, Quality};

fn sink(max_bitpool: u8) -> SbcCapabilities {
    SbcCapabilities {
        sampling_frequency: 0x0F,
        channel_mode: 0x0F,
        block_length: 0x0F,
        subbands: 0x03,
        allocation_method: 0x03,
        min_bitpool: 2,
        max_bitpool,
    }
}

fn configured(kind: CodecKind, max_bitpool: u8) -> (u8, u8) {
    let mut caps = RemoteCaps::default();
    caps.add_sbc_caps(1, sink(max_bitpool));
    let c = caps.configuration(kind, 48000, 2, 16).unwrap();
    let ConfigRequest::Sbc { min_bitpool, max_bitpool, .. } = c.request else { panic!("{:?}", c.request) };
    (min_bitpool, max_bitpool)
}

fn encoder(kind: CodecKind, bitpool: u8, sink_max: u8, mtu: u16) -> SbcEncoder {
    let config = EncoderConfig {
        sample_rate: 48000,
        channels: 2,
        quality: Quality::High,
        mtu,
        bits_per_sample: 16,
        abr: false,
        peer: PeerParams { sbc_bitpool: bitpool, sbc_min_bitpool: 2, sbc_max_bitpool: sink_max, ..Default::default() },
    };
    match kind {
        CodecKind::SbcXq => SbcEncoder::new_xq(&config).unwrap(),
        _ => SbcEncoder::new(&config).unwrap(),
    }
}

#[test]
fn bitpool_above_53_only_with_the_override() {
    // Off: 53 for SBC, SBC XQ's own largest (43 at 48 kHz)
    set_overrides(DevOverrides::default());
    assert_eq!(configured(CodecKind::Sbc, 250), (2, 53));
    assert_eq!(configured(CodecKind::SbcXq, 250), (2, 43));
    assert_eq!(encoder(CodecKind::Sbc, 200, 250, 895).bitpool(), 53);

    set_overrides(DevOverrides { sbc_high_bitpool: true, ..Default::default() });
    // Up to the sink's largest, at most 250
    assert_eq!(configured(CodecKind::Sbc, 250), (2, 250));
    assert_eq!(configured(CodecKind::SbcXq, 250), (2, 250));
    assert_eq!(configured(CodecKind::Sbc, 53), (2, 53));
    assert_eq!(configured(CodecKind::Sbc, 120), (2, 120));
    // The encoder: the profile's bitpool within the sink's range
    let enc = encoder(CodecKind::Sbc, 200, 250, 1011);
    assert_eq!(enc.bitpool(), 200);
    assert_eq!(encoder(CodecKind::Sbc, 200, 120, 1011).bitpool(), 120);
    assert_eq!(encoder(CodecKind::SbcXq, 100, 250, 1011).bitpool(), 100);
    // Auto stays at the quality's bitpool
    assert_eq!(encoder(CodecKind::Sbc, 0, 250, 1011).bitpool(), 53);
    // The frames encode at that length (joint stereo, 16 blocks, 8
    // subbands: 4 + 8 + (8 + 16 * 200) / 8 = 413 bytes)
    let mut enc = enc;
    let pcm = vec![0i16; enc.pcm_frames_per_encode() * 2];
    let mut out = vec![0u8; enc.max_output_bytes()];
    let e = enc.encode(Pcm::I16(&pcm), &mut out).unwrap();
    assert_eq!((e.bytes, e.frames), (413, 1));

    // A frame larger than the MTU's payload: the bitpool is lowered until
    // one fits (671 - 1 media header byte: bitpool 250 = 513 bytes fits,
    // a 300-byte MTU does not)
    assert_eq!(encoder(CodecKind::Sbc, 250, 250, 671).bitpool(), 250);
    let small = encoder(CodecKind::Sbc, 250, 250, 300);
    assert!(small.bitpool() < 250);
    let mut small = small;
    let mut out = vec![0u8; small.max_output_bytes()];
    let e = small.encode(Pcm::I16(&pcm), &mut out).unwrap();
    assert!(e.bytes <= 299, "{} bytes", e.bytes);
    set_overrides(DevOverrides::default());
}
