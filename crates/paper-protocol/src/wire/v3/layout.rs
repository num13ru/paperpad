use super::{Encoding, Encodings, MAX_PIXELS_LEN, RAW_PREFIX_LEN, invalid};
use crate::{PixelFormat, gray8_payload_len, mono1_payload_len};
use std::io;

pub(super) fn decode_encoding(
    prefix: [u8; RAW_PREFIX_LEN],
    encodings: Encodings,
) -> io::Result<Encoding> {
    let encoding = match prefix[13] {
        0 => Encoding::Raw,
        1 => Encoding::Zstd,
        value => return Err(invalid(format!("unknown frame encoding {value}"))),
    };
    if prefix[14..] != [0, 0] || !encodings.supports(encoding) {
        return Err(invalid(
            "invalid frame reserved field or unnegotiated encoding",
        ));
    }
    Ok(encoding)
}

pub(super) fn checked_layout(width: u16, height: u16, format: PixelFormat) -> io::Result<usize> {
    let len = match format {
        PixelFormat::Mono1 => mono1_payload_len(width, height),
        PixelFormat::Gray8 => gray8_payload_len(width, height),
    };
    len.filter(|&len| (1..=MAX_PIXELS_LEN).contains(&len))
        .ok_or_else(|| invalid("frame dimensions have zero or oversized pixel payload"))
}
