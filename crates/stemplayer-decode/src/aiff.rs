use std::sync::atomic::AtomicBool;
use stemplayer_domain::{ErrorCode, PlayerError};
use stemplayer_format::BoundedReader;

const MAX_CHUNKS: usize = 4096;
const MAX_METADATA: u64 = 1024 * 1024;

// Bound auxiliary chunks before the RIFF reader allocates tags and attachments.
// The decoder handles the sample rate and PCM; do not read the sound payload here.
pub(crate) fn check_layout(
    reader: &mut BoundedReader,
    header: &[u8; 8],
    cancelled: &AtomicBool,
) -> Result<(), PlayerError> {
    let len = reader.identity().len();
    let malformed = || PlayerError::new(ErrorCode::ContainerMalformed, "Invalid AIFF chunk layout");
    let mut form = [0; 4];
    reader.read_exact_at(8, &mut form, cancelled)?;
    if &form != b"AIFF" || 8 + u64::from(u32::from_be_bytes(header[4..].try_into().unwrap())) != len
    {
        return Err(malformed());
    }

    let mut offset = 12_u64;
    let mut metadata = 0;
    let mut expected = None;
    let mut sound = None;
    for _ in 0..MAX_CHUNKS {
        if offset == len {
            break;
        }
        let mut chunk = [0; 8];
        reader.read_exact_at(offset, &mut chunk, cancelled)?;
        let size = u64::from(u32::from_be_bytes(chunk[4..].try_into().unwrap()));
        offset += 8;
        // All sizes are unsigned 32-bit and the enclosing FORM is bounded.
        let next = offset + size + (size & 1);
        if next > len {
            return Err(malformed());
        }
        match &chunk[..4] {
            b"COMM" if size == 18 && expected.is_none() => {
                let mut fields = [0; 8];
                reader.read_exact_at(offset, &mut fields, cancelled)?;
                let channels = u16::from_be_bytes([fields[0], fields[1]]);
                let frames = u32::from_be_bytes(fields[2..6].try_into().unwrap());
                let bits = u16::from_be_bytes([fields[6], fields[7]]);
                if !matches!(channels, 1 | 2) || !matches!(bits, 8 | 16 | 24 | 32) || frames == 0 {
                    return Err(PlayerError::new(
                        ErrorCode::CodecUnsupported,
                        "AIFF requires mono or stereo integer PCM",
                    ));
                }
                expected = Some(u64::from(frames) * u64::from(channels * (bits / 8)));
            }
            b"SSND" if size > 8 && sound.is_none() => {
                let mut alignment = [0; 8];
                reader.read_exact_at(offset, &mut alignment, cancelled)?;
                if alignment != [0; 8] {
                    return Err(malformed());
                }
                sound = Some(size - 8);
            }
            b"COMM" | b"SSND" => return Err(malformed()),
            _ => {
                metadata += size;
                if metadata > MAX_METADATA {
                    return Err(PlayerError::new(
                        ErrorCode::MetadataTooLarge,
                        "AIFF metadata exceeds its limit",
                    ));
                }
            }
        }
        offset = next;
    }
    if offset != len || sound.is_none() || sound != expected {
        return Err(malformed());
    }
    Ok(())
}
