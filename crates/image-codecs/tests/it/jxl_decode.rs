//! JPEG XL decode through craft-jxl: lossless round trips, metadata, and hostile containers.
// The files are made with our JPEG XL encoder.
#![cfg(all(feature = "jxl", feature = "jxl-encode"))]

use craft_image_codecs::{
    ChannelLayout, CodecError, DecodeOptions, EncodeOptions, Format, Image, Limits, SampleType, decode, decode_with, encode, jxl_probe,
    probe_allocation_size, probe_size,
};

fn rgba_8bit() -> Image {
    let data = vec![0, 255, 17, 127, 20, 40, 80, 255, 255, 0, 2, 0, 10, 20, 30, 64, 0, 0, 0, 1, 90, 80, 70, 128];
    Image::from_u8(3, 2, ChannelLayout::Rgba, data).unwrap()
}

fn jxl_box(kind: &[u8; 4], payload: &[u8]) -> Vec<u8> {
    let mut out = u32::try_from(8 + payload.len()).unwrap().to_be_bytes().to_vec();
    out.extend_from_slice(kind);
    out.extend_from_slice(payload);
    out
}

fn jxl_container(boxes: &[Vec<u8>]) -> Vec<u8> {
    let mut out = b"\0\0\0\x0cJXL \r\n\x87\n".to_vec();
    out.extend_from_slice(&jxl_box(b"ftyp", b"jxl \0\0\0\0jxl "));
    for b in boxes {
        out.extend_from_slice(b);
    }
    out
}

#[test]
fn feature_config_an_eight_bit_export_decodes_back_to_the_same_pixels() {
    let input = rgba_8bit();
    let bytes = encode(&input, Format::Jxl, &EncodeOptions::default()).unwrap();
    let out = decode(&bytes).unwrap();
    assert_eq!((out.width(), out.height(), out.layout(), out.sample_type()), (3, 2, ChannelLayout::Rgba, SampleType::U8));
    assert_eq!(out.data(), input.data());
}

#[test]
fn feature_config_a_sixteen_bit_gray_export_decodes_back_to_the_same_samples() {
    let samples: Vec<u16> = (0..12).map(|i| i * 5461).collect();
    let input = Image::from_u16(4, 3, ChannelLayout::Gray, &samples).unwrap();
    let bytes = encode(&input, Format::Jxl, &EncodeOptions::default()).unwrap();
    let out = decode(&bytes).unwrap();
    assert_eq!((out.layout(), out.sample_type()), (ChannelLayout::Gray, SampleType::U16));
    assert_eq!(out.data(), input.data());
}

#[test]
fn feature_config_the_pixel_limit_is_an_error_not_an_allocation() {
    let bytes = encode(&rgba_8bit(), Format::Jxl, &EncodeOptions::default()).unwrap();
    let opts = DecodeOptions { limits: Limits { max_pixels: 4, ..Limits::default() }, ..DecodeOptions::default() };
    let err = decode_with(&bytes, &opts);
    assert!(matches!(err, Err(CodecError::LimitExceeded(_))), "{err:?}");
}

#[test]
fn feature_config_every_prefix_of_a_file_is_an_error_or_an_image_never_a_panic() {
    let bytes = encode(&rgba_8bit(), Format::Jxl, &EncodeOptions::default()).unwrap();
    for end in 0..bytes.len() {
        let _ = decode(&bytes[..end]);
    }
}

#[test]
fn feature_config_probe_size_matches_decode_for_codestream_and_containers() {
    let input = rgba_8bit();
    let raw = encode(&input, Format::Jxl, &EncodeOptions::default()).unwrap();
    let decoded = decode(&raw).unwrap();
    assert_eq!(probe_size(&raw).unwrap(), (decoded.width(), decoded.height()));

    let jxlc = jxl_container(&[jxl_box(b"jxlc", &raw)]);
    assert_eq!(probe_size(&jxlc).unwrap(), (decoded.width(), decoded.height()));

    let split = raw.len() / 2;
    let p0 = [0u32.to_be_bytes().as_slice(), &raw[..split]].concat();
    let p1 = [(1u32 | 0x8000_0000).to_be_bytes().as_slice(), &raw[split..]].concat();
    let jxlp = jxl_container(&[jxl_box(b"jxlp", &p0), jxl_box(b"jxlp", &p1)]);
    assert_eq!(probe_size(&jxlp).unwrap(), (decoded.width(), decoded.height()));
}

#[test]
fn feature_config_probe_size_refuses_oversized_header_while_allocation_probe_reports_it() {
    let mut bits = Vec::new();
    let mut push = |mut v: u32, n: usize| {
        for _ in 0..n {
            bits.push((v & 1) as u8);
            v >>= 1;
        }
    };
    push(0, 1); // div8 = false
    push(2, 2); // 18-bit height selector
    push(50_000 - 1, 18); // raw_h = 50_000
    push(0, 3); // ratio = 0
    push(2, 2); // 18-bit width selector
    push(50_000 - 1, 18); // raw_w = 50_000
    push(1, 1); // all_default = true (orientation 1)
    let mut huge = vec![0xFF, 0x0A];
    for chunk in bits.chunks(8) {
        huge.push(chunk.iter().enumerate().fold(0u8, |acc, (i, &b)| acc | (b << i)));
    }
    assert!(matches!(probe_size(&huge), Err(CodecError::LimitExceeded(_))));
    assert_eq!(probe_allocation_size(&huge).unwrap(), (50_000, 50_000));
    assert_eq!(jxl_probe::header(&huge), Some(jxl_probe::Header { width: 50_000, height: 50_000, orientation: 1 }));
}
