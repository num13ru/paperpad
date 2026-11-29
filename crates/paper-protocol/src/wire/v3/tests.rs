use super::*;

const HELLO: &[u8] = include_bytes!("../../../tests/fixtures/v3-hello.bin");
const ACK: &[u8] = include_bytes!("../../../tests/fixtures/v3-ack.bin");
const RAW: &[u8] = include_bytes!("../../../tests/fixtures/v3-mono1-raw.bin");
const ZSTD: &[u8] = include_bytes!("../../../tests/fixtures/v3-gray8-zstd.bin");

fn header_and_body(message: &[u8]) -> (Header, &[u8]) {
    let (header, body) = message.split_at(HEADER_LEN);
    (Header::decode(header.try_into().unwrap()).unwrap(), body)
}

#[test]
fn golden_hello_and_ack_enforce_negotiated_encodings() {
    let (header, payload) = header_and_body(HELLO);
    assert_eq!(header.kind, Kind::Hello);
    assert_eq!(header.payload_len, 8);
    let offer = Hello::decode(payload).unwrap();
    assert_eq!((offer.width, offer.height), (1272, 1624));
    assert_eq!(
        offer.formats,
        V2PixelFormats::MONO1.with(PixelFormat::Gray8)
    );
    assert_eq!(offer.encodings, Encodings::RAW_ZSTD);
    assert_eq!(offer.encode().as_slice(), HELLO);
    assert_eq!(encode_ack(Encodings::RAW_ZSTD).as_slice(), ACK);
    let (header, payload) = header_and_body(ACK);
    assert_eq!(header.kind, Kind::HelloAck);
    assert_eq!(
        decode_ack(payload, offer.encodings).unwrap(),
        Encodings::RAW_ZSTD
    );
    assert!(decode_ack(payload, Encodings::RAW).is_err());
    assert!(decode_ack(&[7, 0, 0, 0], offer.encodings).is_err());
    let mut unknown = HELLO[HEADER_LEN..].to_vec();
    unknown[2] = 0x81;
    assert_eq!(Hello::decode(&unknown).unwrap().encodings, Encodings::RAW);
    unknown[2] = 0x82;
    assert!(Hello::decode(&unknown).is_err());
    assert!(matches!(
        crate::decode_v2_message(HELLO),
        Err(crate::V2DecodeError::UnsupportedVersion(3))
    ));
    let legacy = crate::V2Hello::new(1272, 1624).encode_message().unwrap();
    assert!(Header::decode(legacy[..HEADER_LEN].try_into().unwrap()).is_err());
}

#[test]
fn automatic_mode_rejects_partial_and_invalid_acknowledgments() {
    let viewport = Viewport {
        width: 1272,
        height: 1624,
        formats: V2PixelFormats::GRAY8,
    };
    let unknown_ack_bits = encode_ack(Encodings(7));
    for reply in [&ACK[..1], &unknown_ack_bits] {
        // Reserve the write portion before the simulated reply.
        let mut exchange = vec![0; HELLO.len()];
        exchange.extend_from_slice(reply);
        let result: io::Result<_> =
            ClientMode::default().negotiate(io::Cursor::new(exchange), viewport, || {
                panic!("v3 replies must not trigger a v2 retry")
            });
        assert!(result.is_err());
    }
}

#[test]
fn golden_pixels_survive_raw_and_zstandard_decoding() {
    let mut decoder = FrameDecoder::default();
    let mut message = Vec::new();
    for (golden, width, height, format, pixels) in [
        (RAW, 9, 2, PixelFormat::Mono1, vec![0xaa, 0x80, 0x55, 0]),
        (ZSTD, 32, 16, PixelFormat::Gray8, vec![0xa5; 512]),
    ] {
        let (header, mut body) = header_and_body(golden);
        let viewport = Viewport {
            width,
            height,
            formats: V2PixelFormats::new(format),
        };
        let received = decoder
            .read_frame(&mut body, header, viewport, Encodings::RAW_ZSTD)
            .unwrap();
        assert_eq!(received.id, 42);
        assert_eq!(received.frame.pixels(), pixels);
        assert_eq!(received.encoded_len, golden.len());
        assert!(body.is_empty());
        if received.encoding == Encoding::Raw {
            raw_frame(42, &received.frame, &mut message).unwrap();
            assert_eq!(message, RAW);
        } else {
            let mut encoder = ZstdEncoder::new(1).unwrap();
            assert!(
                compressed_frame(
                    42,
                    &received.frame,
                    &mut encoder,
                    &mut Vec::new(),
                    &mut message
                )
                .unwrap()
            );
            let (header, mut body) = header_and_body(&message);
            let roundtrip = decoder
                .read_frame(&mut body, header, viewport, Encodings::RAW_ZSTD)
                .unwrap();
            assert_eq!(roundtrip.frame, received.frame);
        }
    }
}

#[test]
fn rejects_bad_metadata_before_reading_encoded_body() {
    let mut decoder = FrameDecoder::default();
    let viewport = Viewport {
        width: 32,
        height: 16,
        formats: V2PixelFormats::GRAY8,
    };
    let (header, body) = header_and_body(ZSTD);
    let mut unnegotiated = body;
    assert!(
        decoder
            .read_frame(&mut unnegotiated, header, viewport, Encodings::RAW)
            .is_err()
    );
    assert_eq!(unnegotiated.len(), body.len() - RAW_PREFIX_LEN);
    let mut wrong_length = body.to_vec();
    wrong_length[RAW_PREFIX_LEN] = 1;
    let mut stream = wrong_length.as_slice();
    assert!(
        decoder
            .read_frame(&mut stream, header, viewport, Encodings::RAW_ZSTD)
            .is_err()
    );
    assert_eq!(stream.len(), body.len() - ZSTD_PREFIX_LEN);
    let mut too_large = ZSTD[..HEADER_LEN].try_into().unwrap();
    let bytes: &mut [u8; HEADER_LEN] = &mut too_large;
    bytes[8..12].copy_from_slice(&((MAX_PAYLOAD_LEN + 1) as u32).to_be_bytes());
    assert!(Header::decode(too_large).is_err());
    let (header, body) = header_and_body(RAW);
    let mut invalid_padding = body.to_vec();
    invalid_padding[RAW_PREFIX_LEN + 1] |= 1;
    let viewport = Viewport {
        width: 9,
        height: 2,
        formats: V2PixelFormats::MONO1,
    };
    assert!(
        decoder
            .read_frame(
                &mut invalid_padding.as_slice(),
                header,
                viewport,
                Encodings::RAW
            )
            .is_err()
    );
}

#[test]
fn rejects_unknown_frame_encoding_before_reading_the_body() {
    let (header, body) = header_and_body(ZSTD);
    let mut invalid_encoding = body.to_vec();
    invalid_encoding[13] = u8::MAX;
    let mut stream = invalid_encoding.as_slice();
    let viewport = Viewport {
        width: 32,
        height: 16,
        formats: V2PixelFormats::GRAY8,
    };

    let error = FrameDecoder::default()
        .read_frame(&mut stream, header, viewport, Encodings::RAW_ZSTD)
        .expect_err("unknown frame encoding is rejected");
    assert_eq!(error.kind(), ErrorKind::InvalidData);
    assert_eq!(stream, &invalid_encoding[RAW_PREFIX_LEN..]);
}

#[test]
fn rejects_invalid_frame_dimensions_before_reading_the_body() {
    let (header, body) = header_and_body(ZSTD);
    let mut decoder = FrameDecoder::default();
    for (width, height, viewport_width, viewport_height) in [
        (0, 16, 0, 16),
        (32, 0, 32, 0),
        (31, 16, 32, 16),
        (u16::MAX, u16::MAX, u16::MAX, u16::MAX),
    ] {
        let mut invalid_dimensions = body.to_vec();
        invalid_dimensions[8..10].copy_from_slice(&width.to_be_bytes());
        invalid_dimensions[10..12].copy_from_slice(&height.to_be_bytes());
        let mut stream = invalid_dimensions.as_slice();
        let viewport = Viewport {
            width: viewport_width,
            height: viewport_height,
            formats: V2PixelFormats::GRAY8,
        };

        let error = decoder
            .read_frame(&mut stream, header, viewport, Encodings::RAW_ZSTD)
            .expect_err("invalid frame dimensions are rejected");
        assert_eq!(error.kind(), ErrorKind::InvalidData);
        assert_eq!(stream, &invalid_dimensions[RAW_PREFIX_LEN..]);
    }
}

#[test]
fn v3_controls_keep_existing_payload_fields() {
    let trace = crate::V2PointerTrace::new(8, 9, 10);
    let pointer = crate::V2Pointer::new_traced(crate::V2PointerPhase::Up, 14, 7, trace);
    let mut message = pointer.encode_message().unwrap();
    encode_control(&mut message).unwrap();
    assert_eq!(
        Header::decode(message[..HEADER_LEN].try_into().unwrap())
            .unwrap()
            .kind,
        Kind::PointerUp
    );
    assert_eq!(
        decode_control(&mut message).unwrap(),
        crate::V2Payload::Pointer(pointer)
    );
}
