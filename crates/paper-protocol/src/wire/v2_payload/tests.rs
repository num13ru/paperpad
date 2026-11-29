use super::super::v2_frame::{GRAY8_FORMAT_VALUE, MONO1_FORMAT_VALUE};
use super::*;
use crate::framebuffer::{Frame, Gray8Frame, Gray8FrameError, Mono1Frame, Mono1FrameError};
use crate::{
    V2_FRAME_PREFIX_LEN, V2_HEADER_LEN, V2DecodeResult, decode_v2_message, encode_v2_frame,
};

fn typed_payload(encoded: &[u8]) -> Result<V2Payload<'_>, V2PayloadError> {
    let V2DecodeResult::Complete { message, consumed } =
        decode_v2_message(encoded).expect("valid framing")
    else {
        panic!("complete message expected");
    };
    assert_eq!(consumed, encoded.len());
    decode_v2_payload(message)
}

#[test]
fn hello_roundtrip_advertises_version_format_and_viewport() {
    let hello = V2Hello::new(1272, 1624);
    let encoded = hello.encode_message().expect("encode Hello");
    assert_eq!(
        &encoded[V2_HEADER_LEN..],
        &[2, 1, 0, 0, 0x04, 0xf8, 0x06, 0x58]
    );
    assert_eq!(typed_payload(&encoded), Ok(V2Payload::Hello(hello)));
    assert_eq!(hello.protocol_version(), 2);
    assert!(hello.supports(V2PixelFormat::Mono1));
    assert!(!hello.supports(V2PixelFormat::Gray8));
}

#[test]
fn hello_roundtrips_gray8_only_and_combined_capabilities() {
    let gray8 = V2Hello::with_pixel_formats(600, 800, V2PixelFormats::GRAY8);
    let encoded = gray8.encode_message().expect("encode Gray8 Hello");
    assert_eq!(
        &encoded[V2_HEADER_LEN..],
        &[2, 2, 0, 0, 0x02, 0x58, 0x03, 0x20]
    );
    assert_eq!(typed_payload(&encoded), Ok(V2Payload::Hello(gray8)));
    assert!(!gray8.supports(V2PixelFormat::Mono1));
    assert!(gray8.supports(V2PixelFormat::Gray8));

    let both =
        V2Hello::with_pixel_formats(1272, 1624, V2PixelFormats::MONO1.with(V2PixelFormat::Gray8));
    let encoded = both.encode_message().expect("encode combined Hello");
    assert_eq!(encoded[V2_HEADER_LEN + 1], 3);
    assert_eq!(typed_payload(&encoded), Ok(V2Payload::Hello(both)));
    assert!(both.supports(V2PixelFormat::Mono1));
    assert!(both.supports(V2PixelFormat::Gray8));
}

#[test]
fn pointer_phase_comes_from_message_type_and_coordinates_are_big_endian() {
    for pointer in [
        V2Pointer::new(V2PointerPhase::Down, 0x1234, 0xabcd),
        V2Pointer::new(V2PointerPhase::Up, u16::MAX, 0),
    ] {
        let encoded = pointer.encode_message().expect("encode pointer");
        assert_eq!(
            &encoded[V2_HEADER_LEN..],
            &[
                (pointer.x() >> 8) as u8,
                pointer.x() as u8,
                (pointer.y() >> 8) as u8,
                pointer.y() as u8,
            ]
        );
        assert_eq!(typed_payload(&encoded), Ok(V2Payload::Pointer(pointer)));
    }
}

#[test]
fn traced_pointer_roundtrip_preserves_correlation_and_legacy_decode() {
    let trace = V2PointerTrace::new(
        0x0102_0304_0506_0708,
        0x1112_1314_1516_1718,
        0x2122_2324_2526_2728,
    );
    let pointer = V2Pointer::new_traced(V2PointerPhase::Down, 0x1234, 0xabcd, trace);
    let encoded = pointer.encode_message().expect("encode traced pointer");

    assert_eq!(encoded.len(), V2_HEADER_LEN + V2_TRACED_POINTER_PAYLOAD_LEN);
    assert_eq!(
        &encoded[V2_HEADER_LEN..V2_HEADER_LEN + 8],
        &trace.session_id().to_be_bytes()
    );
    assert_eq!(
        &encoded[V2_HEADER_LEN + 8..V2_HEADER_LEN + 16],
        &trace.trace_id().to_be_bytes()
    );
    assert_eq!(
        &encoded[V2_HEADER_LEN + 16..V2_HEADER_LEN + 24],
        &trace.origin_mono_us().to_be_bytes()
    );
    assert_eq!(&encoded[V2_HEADER_LEN + 24..], &[0x12, 0x34, 0xab, 0xcd]);
    assert_eq!(typed_payload(&encoded), Ok(V2Payload::Pointer(pointer)));

    let legacy = V2Pointer::new(V2PointerPhase::Up, 7, 8);
    assert_eq!(
        typed_payload(&legacy.encode_message().expect("encode legacy pointer")),
        Ok(V2Payload::Pointer(legacy))
    );
}

#[test]
fn viewport_roundtrip_allows_local_only_and_maximum_dimensions() {
    for viewport in [
        V2Viewport::new(1272, 0),
        V2Viewport::new(u16::MAX, u16::MAX),
    ] {
        let encoded = viewport.encode_message().expect("encode viewport");
        assert_eq!(
            typed_payload(&encoded),
            Ok(V2Payload::ViewportChanged(viewport))
        );
    }
}

#[test]
fn mono1_frame_roundtrip_borrows_validated_pixels() {
    let frame = Mono1Frame::new(9, 2, vec![0xaa, 0x80, 0x55, 0x00]).expect("Mono1 frame");
    let encoded = encode_v2_frame(0x0102_0304_0506_0708, &frame).expect("encode Frame");
    assert_eq!(
        &encoded[V2_HEADER_LEN..V2_HEADER_LEN + V2_FRAME_PREFIX_LEN],
        &[1, 2, 3, 4, 5, 6, 7, 8, 0, 9, 0, 2, 1, 0, 0, 0,]
    );

    let Ok(V2Payload::Frame(decoded)) = typed_payload(&encoded) else {
        panic!("decoded Frame expected");
    };
    assert_eq!(decoded.frame_id(), 0x0102_0304_0506_0708);
    assert_eq!((decoded.width(), decoded.height()), (9, 2));
    assert_eq!(decoded.stride(), 2);
    assert_eq!(decoded.pixel_format(), V2PixelFormat::Mono1);
    assert_eq!(decoded.pixels(), frame.pixels());
    assert_eq!(decoded.to_owned_frame(), Ok(Frame::Mono1(frame)));
}

#[test]
fn gray8_frame_roundtrip_borrows_validated_pixels() {
    let frame = Gray8Frame::new(3, 2, vec![0, 64, 128, 192, 224, 255]).expect("Gray8 frame");
    let encoded = encode_v2_frame(0x1112_1314_1516_1718, &frame).expect("encode Frame");
    assert_eq!(
        &encoded[V2_HEADER_LEN..V2_HEADER_LEN + V2_FRAME_PREFIX_LEN],
        &[17, 18, 19, 20, 21, 22, 23, 24, 0, 3, 0, 2, 2, 0, 0, 0]
    );

    let Ok(V2Payload::Frame(decoded)) = typed_payload(&encoded) else {
        panic!("decoded Frame expected");
    };
    assert_eq!(decoded.frame_id(), 0x1112_1314_1516_1718);
    assert_eq!((decoded.width(), decoded.height()), (3, 2));
    assert_eq!(decoded.stride(), 3);
    assert_eq!(decoded.pixel_format(), V2PixelFormat::Gray8);
    assert_eq!(decoded.pixels(), frame.pixels());
    assert_eq!(decoded.to_owned_frame(), Ok(Frame::Gray8(frame)));
}

#[test]
fn fixed_payloads_require_exact_lengths() {
    for (message_type, payload, expected) in [
        (V2MessageType::Hello, &[][..], V2_HELLO_PAYLOAD_LEN),
        (
            V2MessageType::PointerDown,
            &[0, 1, 0][..],
            V2_POINTER_PAYLOAD_LEN,
        ),
        (
            V2MessageType::PointerUp,
            &[0; 5][..],
            V2_POINTER_PAYLOAD_LEN,
        ),
        (
            V2MessageType::ViewportChanged,
            &[0; 5][..],
            V2_VIEWPORT_PAYLOAD_LEN,
        ),
    ] {
        let encoded = encode_v2_message(message_type, payload).expect("encode malformed body");
        assert_eq!(
            typed_payload(&encoded),
            Err(V2PayloadError::InvalidLength {
                message_type,
                expected,
                actual: payload.len(),
            })
        );
    }
}

#[test]
fn hello_rejects_version_format_and_reserved_mismatches() {
    for (index, value, expected) in [
        (0, 3, V2PayloadError::HelloVersion(3)),
        (1, 0, V2PayloadError::UnsupportedPixelFormatMask(0)),
        (1, 4, V2PayloadError::UnsupportedPixelFormatMask(4)),
        (1, 5, V2PayloadError::UnsupportedPixelFormatMask(5)),
        (
            2,
            1,
            V2PayloadError::NonZeroReserved {
                message_type: V2MessageType::Hello,
                value: 0x0100,
            },
        ),
        (
            3,
            1,
            V2PayloadError::NonZeroReserved {
                message_type: V2MessageType::Hello,
                value: 1,
            },
        ),
    ] {
        let mut payload = [2, 1, 0, 0, 0, 1, 0, 1];
        payload[index] = value;
        let encoded = encode_v2_message(V2MessageType::Hello, &payload).expect("encode");
        assert_eq!(typed_payload(&encoded), Err(expected));
    }
}

#[test]
fn frame_rejects_bad_metadata_and_mono1_payload() {
    let truncated = encode_v2_message(V2MessageType::Frame, &[0; 15]).expect("encode");
    assert_eq!(
        typed_payload(&truncated),
        Err(V2PayloadError::TruncatedFrameMetadata {
            minimum: V2_FRAME_PREFIX_LEN,
            actual: 15,
        })
    );

    let mut payload = [0; V2_FRAME_PREFIX_LEN + 1];
    payload[8..10].copy_from_slice(&1_u16.to_be_bytes());
    payload[10..12].copy_from_slice(&1_u16.to_be_bytes());
    payload[12] = MONO1_FORMAT_VALUE;

    payload[12] = 3;
    let encoded = encode_v2_message(V2MessageType::Frame, &payload).expect("encode");
    assert_eq!(
        typed_payload(&encoded),
        Err(V2PayloadError::UnsupportedPixelFormat(3))
    );

    payload[12] = MONO1_FORMAT_VALUE;
    payload[15] = 1;
    let encoded = encode_v2_message(V2MessageType::Frame, &payload).expect("encode");
    assert_eq!(
        typed_payload(&encoded),
        Err(V2PayloadError::NonZeroReserved {
            message_type: V2MessageType::Frame,
            value: 1,
        })
    );

    payload[15] = 0;
    payload[8..10].copy_from_slice(&9_u16.to_be_bytes());
    let encoded = encode_v2_message(V2MessageType::Frame, &payload).expect("encode");
    assert_eq!(
        typed_payload(&encoded),
        Err(V2PayloadError::Mono1(Mono1FrameError::PayloadLength {
            expected: 2,
            actual: 1,
        }))
    );

    payload[8..10].copy_from_slice(&1_u16.to_be_bytes());
    payload[V2_FRAME_PREFIX_LEN] = 1;
    let encoded = encode_v2_message(V2MessageType::Frame, &payload).expect("encode");
    assert_eq!(
        typed_payload(&encoded),
        Err(V2PayloadError::Mono1(Mono1FrameError::NonWhitePadding {
            row: 0,
            byte: 1,
        }))
    );
}

#[test]
fn gray8_frame_rejects_zero_dimensions_and_inexact_payload_lengths() {
    for (width, height, pixel_count, expected) in [
        (
            0_u16,
            1_u16,
            0,
            Gray8FrameError::ZeroDimension {
                width: 0,
                height: 1,
            },
        ),
        (
            1_u16,
            0_u16,
            0,
            Gray8FrameError::ZeroDimension {
                width: 1,
                height: 0,
            },
        ),
        (
            2_u16,
            2_u16,
            3,
            Gray8FrameError::PayloadLength {
                expected: 4,
                actual: 3,
            },
        ),
        (
            2_u16,
            2_u16,
            5,
            Gray8FrameError::PayloadLength {
                expected: 4,
                actual: 5,
            },
        ),
    ] {
        let mut payload = vec![0; V2_FRAME_PREFIX_LEN + pixel_count];
        payload[8..10].copy_from_slice(&width.to_be_bytes());
        payload[10..12].copy_from_slice(&height.to_be_bytes());
        payload[12] = GRAY8_FORMAT_VALUE;

        let encoded = encode_v2_message(V2MessageType::Frame, &payload).expect("encode");
        assert_eq!(
            typed_payload(&encoded),
            Err(V2PayloadError::Gray8(expected))
        );
    }
}
