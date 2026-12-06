//! Fast ASCII validation for text byte slices.

/// Returns whether every byte is ASCII.
///
/// On AArch64 with NEON, combines eight vectors before reducing each
/// full 128-byte tile. The standard library checks the tail and other targets.
#[inline]
pub(super) fn is_ascii(bytes: &[u8]) -> bool {
    #[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
    {
        // Use the tile loop only when at least one full tile is available.
        if bytes.len() >= 128 {
            // SAFETY: this branch is compiled only for targets with NEON.
            return unsafe { is_ascii_neon(bytes) };
        }
    }

    bytes.is_ascii()
}

#[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
#[inline]
#[target_feature(enable = "neon")]
unsafe fn is_ascii_neon(bytes: &[u8]) -> bool {
    use core::arch::aarch64::{vld1q_u8, vmaxvq_u8, vorrq_u8};

    let mut offset = 0;
    while bytes.len() - offset >= 128 {
        // SAFETY: the loop guard proves that all eight 16-byte loads fit within
        // the slice. vld1q_u8 supports unaligned byte pointers.
        let (first, second, third, fourth) = unsafe {
            let ptr = bytes.as_ptr().add(offset);
            (
                vorrq_u8(vld1q_u8(ptr), vld1q_u8(ptr.add(16))),
                vorrq_u8(vld1q_u8(ptr.add(32)), vld1q_u8(ptr.add(48))),
                vorrq_u8(vld1q_u8(ptr.add(64)), vld1q_u8(ptr.add(80))),
                vorrq_u8(vld1q_u8(ptr.add(96)), vld1q_u8(ptr.add(112))),
            )
        };
        // OR preserves any high bit in each lane. The maximum then tests all
        // 16 lanes at once, detecting non-ASCII anywhere within the tile.
        let combined = vorrq_u8(vorrq_u8(first, second), vorrq_u8(third, fourth));
        if vmaxvq_u8(combined) >= 0x80 {
            return false;
        }
        offset += 128;
    }

    while bytes.len() - offset >= 16 {
        // SAFETY: at least 16 readable bytes remain and unaligned loads are valid.
        let block = unsafe { vld1q_u8(bytes.as_ptr().add(offset)) };
        if vmaxvq_u8(block) >= 0x80 {
            return false;
        }
        offset += 16;
    }

    bytes[offset..].is_ascii()
}

#[cfg(test)]
mod tests {
    use super::is_ascii;

    #[test]
    fn matches_std_for_lengths_offsets_and_non_ascii_positions() {
        let lengths = [
            0, 1, 7, 15, 16, 17, 31, 32, 33, 63, 64, 65, 127, 128, 129, 255, 256, 257, 1024, 4097,
        ];
        for offset in 0..16 {
            for len in lengths {
                let mut storage = vec![b'a'; offset + len + 16];
                let bytes = &mut storage[offset..offset + len];
                assert_eq!(
                    is_ascii(bytes),
                    bytes.is_ascii(),
                    "offset={offset}, len={len}"
                );

                for position in 0..len {
                    bytes[position] = 0x80;
                    assert_eq!(
                        is_ascii(bytes),
                        bytes.is_ascii(),
                        "offset={offset}, len={len}, high-bit-position={position}"
                    );
                    bytes[position] = b'a';
                }
            }
        }
    }
}
