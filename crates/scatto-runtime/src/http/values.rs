use std::mem::size_of;
use std::ptr;

use scatto_abi as abi;
use url::Url;

use super::{
    handle_parts, http_state, session_owned_by_current_task, submit_error, write_http_result,
};

fn string_bytes(handle: i64) -> &'static [u8] {
    crate::validate_text_object(handle as usize, crate::OBJECT_KIND_STRING)
}

fn url_input(handle: i64) -> Result<&'static str, u32> {
    let bytes = string_bytes(handle);
    if bytes.len() > abi::HTTP_MAX_URL_BYTES
        || bytes
            .iter()
            .any(|byte| byte.is_ascii_control() || matches!(byte, b' ' | b'\\'))
    {
        return Err(abi::HTTP_ERROR_INVALID_URL);
    }
    Ok(crate::checked_utf8(bytes))
}

fn https_url(url: &str) -> Result<Url, u32> {
    if !url.starts_with("https://") {
        return Err(abi::HTTP_ERROR_INVALID_URL);
    }
    let url = Url::parse(url).map_err(|_| abi::HTTP_ERROR_INVALID_URL)?;
    validate_https_url(url)
}

fn validate_https_url(mut url: Url) -> Result<Url, u32> {
    if url.scheme() != "https"
        || !url.has_host()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err(abi::HTTP_ERROR_INVALID_URL);
    }
    url.set_fragment(None);
    if url.as_str().len() > abi::HTTP_MAX_URL_BYTES {
        return Err(abi::HTTP_ERROR_INVALID_URL);
    }
    Ok(url)
}

fn resolve_url(base: i64, reference: i64) -> Result<Url, u32> {
    let base = https_url(url_input(base)?)?;
    let reference = url_input(reference)?;
    let url = base
        .join(reference)
        .map_err(|_| abi::HTTP_ERROR_INVALID_URL)?;
    validate_https_url(url)
}

fn append(output: &mut Vec<u8>, bytes: &[u8], limit: usize) -> Result<(), u32> {
    if bytes.len() > limit.saturating_sub(output.len()) {
        return Err(abi::HTTP_ERROR_BODY_LIMIT);
    }
    output.extend_from_slice(bytes);
    Ok(())
}

fn form_encode(fields: i64, limit: usize) -> Result<Vec<u8>, u32> {
    let fields = fields as usize;
    let view = crate::object_view(fields);
    let (header, offset, size, stride) =
        crate::array_header_with_size(fields, view.payload_size, view.descriptor);
    if size != 2 * size_of::<i64>() {
        crate::runtime_failure("scatto runtime: invalid HTTP form field layout\n");
    }
    if header.length > abi::HTTP_MAX_FORM_FIELDS {
        return Err(abi::HTTP_ERROR_BODY_LIMIT);
    }
    let mut output = Vec::new();
    for index in 0..header.length {
        let address = fields + offset + index * stride;
        // SAFETY: the checked Array<(String, String)> layout stores two managed
        // String handles per element. array_header_with_size validated the
        // entire array range. No managed allocation occurs inside this loop.
        let [name, value] = unsafe { ptr::read_unaligned(address as *const [i64; 2]) };
        if index != 0 {
            append(&mut output, b"&", limit)?;
        }
        for (index, handle) in [name, value].into_iter().enumerate() {
            if index != 0 {
                append(&mut output, b"=", limit)?;
            }
            let bytes = string_bytes(handle);
            if bytes.len() > limit.saturating_sub(output.len()) {
                return Err(abi::HTTP_ERROR_BODY_LIMIT);
            }
            for encoded in url::form_urlencoded::byte_serialize(bytes) {
                append(&mut output, encoded.as_bytes(), limit)?;
            }
        }
    }
    Ok(output)
}

fn with_query(base: i64, fields: i64) -> Result<Url, u32> {
    let mut url = https_url(url_input(base)?)?;
    let encoded = form_encode(fields, abi::HTTP_MAX_URL_BYTES)?;
    if !encoded.is_empty() {
        let encoded = crate::checked_utf8(&encoded);
        let mut query = url.query().unwrap_or_default().to_owned();
        if !query.is_empty() {
            query.push('&');
        }
        query.push_str(encoded);
        url.set_query(Some(&query));
    }
    validate_https_url(url)
}

fn response_status(handle: i64) -> Option<i64> {
    let (index, generation) = handle_parts(handle)?;
    let state = http_state();
    let record = state.responses.get(index)?.as_ref()?;
    (record.generation == generation).then_some(i64::from(record.status))
}

fn response_url(handle: i64, stream: bool) -> Option<String> {
    let (index, generation) = handle_parts(handle)?;
    let state = http_state();
    if stream {
        let record = state.streams.get(index)?.as_ref()?;
        (record.generation == generation
            && record.status.is_some()
            && Some(record.owner_task) == crate::worker::current_task())
        .then(|| record.metadata.url.clone())
    } else {
        let record = state.responses.get(index)?.as_ref()?;
        (record.generation == generation).then(|| record.metadata.url.clone())
    }
}

fn cookie_state(op: u32, session: i64, data: i64, adapter: usize) -> Result<i64, u32> {
    if !session_owned_by_current_task(session) || adapter == 0 {
        return Err(abi::HTTP_ERROR_PROTOCOL);
    }
    // SAFETY: the compiler supplies the cookie-state import with this signature.
    let state: abi::HttpCookieStateCallback = unsafe { std::mem::transmute(adapter) };
    if op == abi::HTTP_VALUE_COOKIE_SNAPSHOT {
        let mut bytes = vec![0; abi::HTTP_MAX_COOKIE_SNAPSHOT_BYTES];
        // SAFETY: the writable buffer is exclusively owned for the call.
        let count = unsafe {
            state(
                session as u64,
                ptr::null(),
                0,
                bytes.as_mut_ptr(),
                bytes.len(),
            )
        };
        if count < 0 {
            return Err(submit_error(count.saturating_neg()));
        }
        let bytes = bytes
            .get(..count as usize)
            .ok_or(abi::HTTP_ERROR_PROTOCOL)?;
        return Ok(crate::alloc_text(crate::OBJECT_KIND_BYTES, bytes) as i64);
    }
    let bytes = crate::validate_text_object(data as usize, crate::OBJECT_KIND_BYTES);
    if bytes.len() > abi::HTTP_MAX_COOKIE_SNAPSHOT_BYTES {
        return Err(abi::HTTP_ERROR_BODY_LIMIT);
    }
    let bytes = bytes.to_vec();
    // SAFETY: the native copy stays readable for the synchronous callback.
    let result = unsafe {
        state(
            session as u64,
            bytes.as_ptr(),
            bytes.len(),
            ptr::null_mut(),
            0,
        )
    };
    match result {
        0 => Ok(0),
        value if value < 0 => Err(submit_error(value.saturating_neg())),
        _ => Err(abi::HTTP_ERROR_PROTOCOL),
    }
}

#[unsafe(no_mangle)]
/// Builds HTTP form and URL values or reads metadata from an affine response.
///
/// # Safety
///
/// The compiler supplies operands of the types specified by the operation.
/// Result-valued operations require a writable 16-byte result slot. Cookie
/// operations require the ABI-6 cookie-state callback.
pub unsafe extern "C" fn scatto_rt_http_value(
    op: u32,
    a: i64,
    b: i64,
    adapter: usize,
    output: *mut u8,
) -> i64 {
    crate::worker::claim_managed_thread();
    match op {
        abi::HTTP_VALUE_RESPONSE_STATUS => response_status(a)
            .unwrap_or_else(|| crate::runtime_failure("scatto runtime: invalid HTTP response\n")),
        abi::HTTP_VALUE_RESPONSE_URL | abi::HTTP_VALUE_STREAM_URL => {
            let url = response_url(a, op == abi::HTTP_VALUE_STREAM_URL).unwrap_or_else(|| {
                crate::runtime_failure("scatto runtime: invalid HTTP response\n")
            });
            crate::alloc_text(crate::OBJECT_KIND_STRING, url.as_bytes()) as i64
        }
        abi::HTTP_VALUE_RESOLVE_URL | abi::HTTP_VALUE_WITH_QUERY => {
            let url = if op == abi::HTTP_VALUE_RESOLVE_URL {
                resolve_url(a, b)
            } else {
                with_query(a, b)
            };
            write_http_result(
                output,
                url.map(|url| {
                    crate::alloc_text(crate::OBJECT_KIND_STRING, url.as_str().as_bytes()) as i64
                }),
            );
            0
        }
        abi::HTTP_VALUE_FORM_ENCODE => {
            let encoded = form_encode(a, abi::HTTP_MAX_UPLOAD_BYTES)
                .map(|form| crate::alloc_text(crate::OBJECT_KIND_BYTES, &form) as i64);
            write_http_result(output, encoded);
            0
        }
        abi::HTTP_VALUE_COOKIE_SNAPSHOT | abi::HTTP_VALUE_RESTORE_COOKIES => {
            write_http_result(output, cookie_state(op, a, b, adapter));
            0
        }
        _ => crate::runtime_failure("scatto runtime: invalid HTTP value operation\n"),
    }
}
