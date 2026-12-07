use std::ptr;

use scatto_abi::compress as abi;

unsafe extern "C" {
    fn scatto_compress_adapter_abi_v1() -> u64;
    fn scatto_compress_v1(
        operation: u32,
        input: *const u8,
        input_len: usize,
        output: *mut u8,
        output_cap: usize,
        output_len: *mut usize,
    ) -> u32;
}

const RESULT_TAG_OFFSET: usize = 0;
const RESULT_PAYLOAD_OFFSET: usize = 8;
const RESULT_OK: u32 = 1;
const RESULT_ERR: u32 = 0;
const ERROR_INVALID_DATA: u32 = 0;
const ERROR_LIMIT: u32 = 1;

const _: () = assert!(abi::MAX_OUTPUT_BYTES + size_of::<usize>() <= super::GC_MAX_ALLOCATION);

/// Performs one bounded gzip/zlib operation on a managed Bytes value.
///
/// The returned layout is Result<Bytes, CompressError>: a u32 discriminant at
/// offset 0, and a pointer to Bytes (success) or an error enum tag at offset 8.
///
/// # Safety
/// input must be a live managed Bytes pointer. output must reference at least
/// 16 writable bytes. The compiler-generated call keeps both live through the
/// call, and input is copied before managed allocation can run the GC.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn scatto_rt_compress_call(
    operation: u32,
    input: *const u8,
    max_output: i64,
    output: *mut u8,
) {
    if output.is_null() {
        super::runtime_failure("scatto runtime: null compression result storage\n");
    }

    let error = |variant: u32| {
        // SAFETY: output validity is part of the call contract.
        unsafe {
            ptr::write_unaligned(output.add(RESULT_TAG_OFFSET) as *mut u32, RESULT_ERR);
            ptr::write_unaligned(output.add(RESULT_PAYLOAD_OFFSET) as *mut u32, variant);
        }
    };

    let output_limit = match usize::try_from(max_output) {
        Ok(limit) if (1..=abi::MAX_OUTPUT_BYTES).contains(&limit) => limit,
        _ => {
            error(ERROR_LIMIT);
            return;
        }
    };
    if !matches!(
        operation,
        abi::COMPRESS_GZIP | abi::DECOMPRESS_GZIP | abi::COMPRESS_ZLIB | abi::DECOMPRESS_ZLIB
    ) {
        error(ERROR_INVALID_DATA);
        return;
    }
    if input.is_null() {
        super::runtime_failure("scatto runtime: null compression input\n");
    }
    // SAFETY: this marker is an adapter-owned no-argument ABI function.
    if unsafe { scatto_compress_adapter_abi_v1() } != abi::COMPRESS_ADAPTER_ABI_VERSION {
        super::runtime_failure("scatto runtime: compression adapter ABI mismatch\n");
    }

    // Validate the managed Bytes object and take an owned copy before the
    // native adapter boundary. This bounds the input and prevents a GC move
    // while the adapter is working.
    let source = super::validate_text_object(input as usize, super::OBJECT_KIND_BYTES);
    if source.len() > abi::MAX_INPUT_BYTES {
        error(ERROR_LIMIT);
        return;
    }
    let source = source.to_vec();

    let mut result = Vec::<u8>::new();
    if result.try_reserve_exact(output_limit).is_err() {
        error(ERROR_LIMIT);
        return;
    }
    let mut output_len = 0usize;
    let status = {
        let _native = super::worker::NativeBoundary::enter();
        // SAFETY: input and output are separate owned allocations. The
        // output's spare capacity covers output_limit bytes, and the adapter
        // writes the initialized byte count to the live output length slot.
        unsafe {
            scatto_compress_v1(
                operation,
                source.as_ptr(),
                source.len(),
                result.spare_capacity_mut().as_mut_ptr().cast::<u8>(),
                output_limit,
                &mut output_len,
            )
        }
    };
    drop(source);

    match status {
        abi::STATUS_OK => {}
        abi::STATUS_INVALID_DATA => {
            error(ERROR_INVALID_DATA);
            return;
        }
        abi::STATUS_OUTPUT_LIMIT | abi::STATUS_INPUT_LIMIT => {
            error(ERROR_LIMIT);
            return;
        }
        _ => super::runtime_failure(
            "scatto runtime: compression adapter returned an invalid status\n",
        ),
    }
    if output_len > output_limit {
        super::runtime_failure(
            "scatto runtime: compression adapter returned an invalid output length\n",
        );
    }
    // SAFETY: successful status guarantees the initialized prefix of this
    // exact length, which was checked against the buffer capacity above.
    unsafe { result.set_len(output_len) };
    let managed = super::alloc_text(super::OBJECT_KIND_BYTES, &result);
    // SAFETY: output validity is part of the call contract.
    unsafe {
        ptr::write_unaligned(output.add(RESULT_TAG_OFFSET) as *mut u32, RESULT_OK);
        ptr::write_unaligned(output.add(RESULT_PAYLOAD_OFFSET) as *mut usize, managed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_invalid_limits_and_data_to_closed_error_variants() {
        let _guard = crate::tests::test_lock();
        let _adapter_link_anchor =
            scatto_compress_adapter::compress(scatto_compress_adapter::Format::Gzip, b"", 64)
                .unwrap();
        let input = super::super::alloc_text(super::super::OBJECT_KIND_BYTES, b"not compressed");
        let mut output = [0u8; 16];
        // SAFETY: input is a managed Bytes payload and output is writable.
        unsafe {
            scatto_rt_compress_call(
                abi::DECOMPRESS_GZIP,
                input as *const u8,
                1024,
                output.as_mut_ptr(),
            )
        };
        assert_eq!(
            u32::from_ne_bytes(output[0..4].try_into().unwrap()),
            RESULT_ERR
        );
        assert_eq!(
            u32::from_ne_bytes(output[8..12].try_into().unwrap()),
            ERROR_INVALID_DATA
        );

        output.fill(0);
        // SAFETY: same valid managed input and output storage.
        unsafe {
            scatto_rt_compress_call(
                abi::DECOMPRESS_GZIP,
                input as *const u8,
                0,
                output.as_mut_ptr(),
            )
        };
        assert_eq!(
            u32::from_ne_bytes(output[0..4].try_into().unwrap()),
            RESULT_ERR
        );
        assert_eq!(
            u32::from_ne_bytes(output[8..12].try_into().unwrap()),
            ERROR_LIMIT
        );
    }

    #[test]
    fn allocates_successful_result_as_managed_bytes() {
        let _guard = crate::tests::test_lock();
        let original = b"managed compression test payload";
        let input = super::super::alloc_text(super::super::OBJECT_KIND_BYTES, original);
        let mut compressed = [0u8; 16];
        // SAFETY: input is a live managed Bytes payload and the result storage is writable.
        unsafe {
            scatto_rt_compress_call(
                abi::COMPRESS_GZIP,
                input as *const u8,
                1024,
                compressed.as_mut_ptr(),
            )
        };
        assert_eq!(
            u32::from_ne_bytes(compressed[0..4].try_into().unwrap()),
            RESULT_OK
        );
        let compressed = usize::from_ne_bytes(compressed[8..16].try_into().unwrap());
        let mut decompressed = [0u8; 16];
        // SAFETY: compressed is a live managed Bytes payload returned above.
        unsafe {
            scatto_rt_compress_call(
                abi::DECOMPRESS_GZIP,
                compressed as *const u8,
                1024,
                decompressed.as_mut_ptr(),
            )
        };
        assert_eq!(
            u32::from_ne_bytes(decompressed[0..4].try_into().unwrap()),
            RESULT_OK
        );
        let decompressed = usize::from_ne_bytes(decompressed[8..16].try_into().unwrap());
        assert_eq!(
            super::super::validate_text_object(decompressed, super::super::OBJECT_KIND_BYTES),
            original
        );
    }
}
