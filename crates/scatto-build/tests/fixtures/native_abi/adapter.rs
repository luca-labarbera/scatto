#![no_std]

use core::mem::{align_of, offset_of, size_of};

#[repr(C)]
pub struct ProbeRequest {
    #[cfg(scatto_probe_wrong_layout)]
    handle: u64,
    tag: u8,
    bytes: [u8; 3],
    #[cfg(not(scatto_probe_wrong_layout))]
    handle: u64,
    reading: f64,
    count: i32,
}

#[repr(C)]
pub struct ProbeReply {
    status: i32,
    bytes: [u8; 3],
    tag: u8,
    total: i64,
    handle: u64,
    reading: f64,
}

#[cfg(not(scatto_probe_wrong_signature))]
type ProbeSignature = extern "C" fn(ProbeRequest, i16, u64, f32) -> ProbeReply;
#[cfg(scatto_probe_wrong_signature)]
type ProbeSignature = extern "C" fn(ProbeRequest, i64, u64, f32) -> ProbeReply;
const _: ProbeSignature = scatto_probe_exchange;

// SAFETY: Each probe executable links exactly one fixture defining these symbols.
#[unsafe(no_mangle)]
pub extern "C" fn scatto_probe_layout(index: u32) -> u64 {
    let value = match index {
        0 => size_of::<ProbeRequest>(),
        1 => align_of::<ProbeRequest>(),
        2 => offset_of!(ProbeRequest, tag),
        3 => offset_of!(ProbeRequest, bytes),
        4 => offset_of!(ProbeRequest, handle),
        5 => offset_of!(ProbeRequest, reading),
        6 => offset_of!(ProbeRequest, count),
        7 => size_of::<ProbeReply>(),
        8 => align_of::<ProbeReply>(),
        9 => offset_of!(ProbeReply, status),
        10 => offset_of!(ProbeReply, bytes),
        11 => offset_of!(ProbeReply, tag),
        12 => offset_of!(ProbeReply, total),
        13 => offset_of!(ProbeReply, handle),
        14 => offset_of!(ProbeReply, reading),
        _ => return u64::MAX,
    };
    value as u64
}

// SAFETY: Each probe executable links exactly one fixture defining these symbols.
#[unsafe(no_mangle)]
pub extern "C" fn scatto_probe_exchange(
    request: ProbeRequest,
    bias: i16,
    handle: u64,
    delta: f32,
) -> ProbeReply {
    let status = if request.tag != 3 {
        1
    } else if request.handle != handle {
        2
    } else {
        0
    };
    ProbeReply {
        status,
        bytes: [request.bytes[2], request.bytes[0], request.bytes[1]],
        tag: request.tag,
        total: i64::from(request.count) + i64::from(bias),
        handle: request.handle,
        reading: request.reading + f64::from(delta),
    }
}
