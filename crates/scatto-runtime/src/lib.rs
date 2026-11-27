use std::alloc::{Layout, alloc, dealloc};
use std::collections::HashMap;
use std::io::{self, Write};
use std::panic::{self, AssertUnwindSafe};
use std::process;
use std::ptr;
use std::slice;
use std::str;
use std::sync::{Mutex, MutexGuard};

// These values are mirrored in `scatto-abi`; native trap fixtures verify the
// stable symbol and code contract end to end.
const TRAP_EXIT_CODE: i32 = 70;
const TRAP_INTEGER_OVERFLOW: u32 = 1;
const TRAP_DIVIDE_BY_ZERO: u32 = 2;
const TRAP_MIN_DIV_NEG_ONE: u32 = 3;
const TEST_FAILURE_EXIT_CODE: i32 = 1;

fn format_i64_line(value: i64) -> String {
    format!("{value}\n")
}

fn print_i64(value: i64) -> io::Result<()> {
    let stdout = io::stdout();
    let mut output = stdout.lock();
    output.write_all(format_i64_line(value).as_bytes())
}

/// Writes one decimal integer and a newline using the bootstrap runtime ABI.
///
/// Panics never unwind into generated code. Console failures are fatal traps
/// until the staged fallible writer API exists.
#[unsafe(no_mangle)]
pub extern "C" fn scatto_rt_console_print_i64(value: i64) {
    let result = panic::catch_unwind(AssertUnwindSafe(|| print_i64(value)));
    match result {
        Ok(Ok(())) => {}
        Ok(Err(_)) | Err(_) => std::process::abort(),
    }
}

fn assert_eq_i64(expected: i64, actual: i64) {
    if expected != actual {
        let message =
            format!("scatto test assertion failed: expected {expected}, found {actual}\n");
        let _ = io::stderr().write_all(message.as_bytes());
        process::exit(TEST_FAILURE_EXIT_CODE);
    }
}

fn assert_bool(value: bool) {
    if !value {
        let _ = io::stderr().write_all(b"scatto test assertion failed: condition is false\n");
        process::exit(TEST_FAILURE_EXIT_CODE);
    }
}

/// Fails the current isolated test process when two integers differ.
#[unsafe(no_mangle)]
pub extern "C" fn scatto_rt_test_assert_eq_i64(expected: i64, actual: i64) {
    let result = panic::catch_unwind(AssertUnwindSafe(|| assert_eq_i64(expected, actual)));
    if result.is_err() {
        std::process::abort();
    }
}

/// Fails the current isolated test process when a boolean condition is false.
#[unsafe(no_mangle)]
pub extern "C" fn scatto_rt_test_assert_bool(value: u8) {
    let result = panic::catch_unwind(AssertUnwindSafe(|| assert_bool(value != 0)));
    if result.is_err() {
        std::process::abort();
    }
}

fn trap_message(code: u32) -> &'static str {
    match code {
        TRAP_INTEGER_OVERFLOW | TRAP_MIN_DIV_NEG_ONE => "scatto trap: integer overflow\n",
        TRAP_DIVIDE_BY_ZERO => "scatto trap: integer division by zero\n",
        _ => "scatto trap: internal runtime failure\n",
    }
}

fn trap(code: u32) -> ! {
    let message = trap_message(code);
    let _ = io::stderr().write_all(message.as_bytes());
    process::exit(TRAP_EXIT_CODE);
}

/// Terminates the process with the stable M1 trap code contract.
#[unsafe(no_mangle)]
pub extern "C" fn scatto_rt_trap(code: u32) -> ! {
    trap(code)
}

/// Checked signed integer addition for generated M1 code.
#[unsafe(no_mangle)]
pub extern "C" fn scatto_rt_int_add(left: i64, right: i64) -> i64 {
    left.checked_add(right)
        .unwrap_or_else(|| trap(TRAP_INTEGER_OVERFLOW))
}

/// Checked signed integer subtraction for generated M1 code.
#[unsafe(no_mangle)]
pub extern "C" fn scatto_rt_int_sub(left: i64, right: i64) -> i64 {
    left.checked_sub(right)
        .unwrap_or_else(|| trap(TRAP_INTEGER_OVERFLOW))
}

/// Checked signed integer multiplication for generated M1 code.
#[unsafe(no_mangle)]
pub extern "C" fn scatto_rt_int_mul(left: i64, right: i64) -> i64 {
    left.checked_mul(right)
        .unwrap_or_else(|| trap(TRAP_INTEGER_OVERFLOW))
}

/// Checked signed integer division for generated M1 code.
#[unsafe(no_mangle)]
pub extern "C" fn scatto_rt_int_div(left: i64, right: i64) -> i64 {
    if right == 0 {
        trap(TRAP_DIVIDE_BY_ZERO);
    }
    if left == i64::MIN && right == -1 {
        trap(TRAP_MIN_DIV_NEG_ONE);
    }
    left / right
}

/// Checked signed integer remainder for generated M1 code.
#[unsafe(no_mangle)]
pub extern "C" fn scatto_rt_int_rem(left: i64, right: i64) -> i64 {
    if right == 0 {
        trap(TRAP_DIVIDE_BY_ZERO);
    }
    if left == i64::MIN && right == -1 {
        trap(TRAP_MIN_DIV_NEG_ONE);
    }
    left % right
}

/// Checked signed integer negation for generated M1 code.
#[unsafe(no_mangle)]
pub extern "C" fn scatto_rt_int_neg(value: i64) -> i64 {
    value
        .checked_neg()
        .unwrap_or_else(|| trap(TRAP_INTEGER_OVERFLOW))
}

/// Copies one complete aggregate value between non-overlapping stack objects.
///
/// # Safety
///
/// `destination` must be writable for `length` bytes, `source` must be readable
/// for the same length, and the two ranges must not overlap. Generated code
/// upholds this with distinct frame slots and caller-provided result storage.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn scatto_rt_copy_bytes(
    destination: *mut u8,
    source: *const u8,
    length: usize,
) {
    if length == 0 {
        return;
    }
    unsafe {
        std::ptr::copy_nonoverlapping(source, destination, length);
    }
}

const ROOT_DESCRIPTOR_MAGIC: u32 = 0x5343_5452;
const ROOT_DESCRIPTOR_VERSION: u16 = 1;
const ROOT_HEADER_SIZE: usize = 48;
const ROOT_FIELD_RECORD_SIZE: usize = 16;
const ROOT_VARIANT_RECORD_SIZE: usize = 16;
const ROOT_DESCRIPTOR_MAX_DEPTH: usize = 128;
const ROOT_DESCRIPTOR_MAX_SIZE: usize = 1_048_576;

const ROOT_KIND_POINTER: u16 = 1;
const ROOT_KIND_STRUCT: u16 = 2;
const ROOT_KIND_ENUM: u16 = 3;

const OBJECT_DESCRIPTOR_MAGIC: u32 = 0x5343_4f42;
const OBJECT_DESCRIPTOR_VERSION: u16 = 1;
const OBJECT_KIND_STRING: u16 = 1;
const OBJECT_KIND_BYTES: u16 = 2;

const GC_DEFAULT_THRESHOLD: usize = 4 * 1024 * 1024;
const GC_MAX_ALLOCATION: usize = 64 * 1024 * 1024;
const OBJECT_MAGIC: u64 = 0x5343_4154_544f_424a;
const RUNTIME_FAILURE_EXIT_CODE: i32 = 70;

#[repr(C)]
pub struct ObjectDescriptor {
    magic: u32,
    version: u16,
    kind: u16,
    align: u32,
    payload_align: u32,
    root_blob: usize,
    root_offset: u32,
    reserved: u32,
}

const STRING_DESCRIPTOR: ObjectDescriptor = ObjectDescriptor {
    magic: OBJECT_DESCRIPTOR_MAGIC,
    version: OBJECT_DESCRIPTOR_VERSION,
    kind: OBJECT_KIND_STRING,
    align: 8,
    payload_align: 8,
    root_blob: 0,
    root_offset: 0,
    reserved: 0,
};

const BYTES_DESCRIPTOR: ObjectDescriptor = ObjectDescriptor {
    magic: OBJECT_DESCRIPTOR_MAGIC,
    version: OBJECT_DESCRIPTOR_VERSION,
    kind: OBJECT_KIND_BYTES,
    align: 8,
    payload_align: 8,
    root_blob: 0,
    root_offset: 0,
    reserved: 0,
};

#[repr(C)]
struct ObjectHeader {
    magic: u64,
    descriptor: usize,
    total_size: usize,
    next: usize,
    mark: u32,
    kind: u16,
    reserved: u16,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct RootEntry {
    pub address: usize,
    pub descriptor: usize,
}

#[derive(Clone, Copy)]
struct RootFrame {
    entries: usize,
    count: usize,
}

struct HeapState {
    head: usize,
    objects: HashMap<usize, usize>,
    bytes: usize,
    live_bytes: usize,
    threshold: usize,
    stress: bool,
    frames: Vec<RootFrame>,
    collections: u64,
}

impl HeapState {
    fn new() -> Self {
        Self {
            head: 0,
            objects: HashMap::new(),
            bytes: 0,
            live_bytes: 0,
            threshold: GC_DEFAULT_THRESHOLD,
            stress: std::env::var_os("SCATTO_GC_STRESS").is_some_and(|value| value == "1"),
            frames: Vec::new(),
            collections: 0,
        }
    }
}

static HEAP: Mutex<Option<HeapState>> = Mutex::new(None);

fn with_heap<T>(operation: impl FnOnce(&mut HeapState) -> T) -> T {
    let mut guard: MutexGuard<'static, Option<HeapState>> =
        HEAP.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    operation(guard.get_or_insert_with(HeapState::new))
}

fn runtime_failure(message: &str) -> ! {
    let _ = io::stderr().write_all(message.as_bytes());
    process::exit(RUNTIME_FAILURE_EXIT_CODE)
}

fn validate_object_descriptor(descriptor: usize) -> &'static ObjectDescriptor {
    if descriptor == 0 || !descriptor.is_multiple_of(std::mem::align_of::<ObjectDescriptor>()) {
        runtime_failure("scatto runtime: invalid object descriptor alignment\n");
    }
    let descriptor = unsafe { &*(descriptor as *const ObjectDescriptor) };
    if descriptor.magic != OBJECT_DESCRIPTOR_MAGIC
        || descriptor.version != OBJECT_DESCRIPTOR_VERSION
    {
        runtime_failure("scatto runtime: invalid object descriptor\n");
    }
    if !matches!(descriptor.kind, OBJECT_KIND_STRING | OBJECT_KIND_BYTES) {
        runtime_failure("scatto runtime: invalid object kind\n");
    }
    if !descriptor.align.is_power_of_two()
        || !descriptor.payload_align.is_power_of_two()
        || descriptor.align < 8
        || descriptor.payload_align < 8
        || descriptor.payload_align > descriptor.align
    {
        runtime_failure("scatto runtime: invalid object alignment\n");
    }
    descriptor
}

fn align_up(value: usize, align: usize) -> Option<usize> {
    value
        .checked_add(align.checked_sub(1)?)
        .map(|value| value & !(align - 1))
}

fn object_payload_offset(descriptor: &ObjectDescriptor) -> usize {
    align_up(
        std::mem::size_of::<ObjectHeader>(),
        descriptor.payload_align as usize,
    )
    .unwrap_or_else(|| runtime_failure("scatto runtime: object payload offset overflow\n"))
}

fn object_header(payload: usize) -> (usize, &'static ObjectHeader) {
    let header_address =
        with_heap(|heap| heap.objects.get(&payload).copied()).unwrap_or_else(|| {
            runtime_failure("scatto runtime: managed pointer is not a live object\n")
        });
    let header = unsafe { &*(header_address as *const ObjectHeader) };
    if header.magic != OBJECT_MAGIC {
        runtime_failure("scatto runtime: invalid managed object\n");
    }
    (header_address, header)
}

fn object_payload_size(payload: usize) -> usize {
    let (header_address, header) = object_header(payload);
    let descriptor = validate_object_descriptor(header.descriptor);
    let payload_offset = object_payload_offset(descriptor);
    let expected_payload = header_address
        .checked_add(payload_offset)
        .unwrap_or_else(|| runtime_failure("scatto runtime: managed payload overflow\n"));
    if expected_payload != payload {
        runtime_failure("scatto runtime: invalid managed payload address\n");
    }
    header
        .total_size
        .checked_sub(payload_offset)
        .unwrap_or_else(|| runtime_failure("scatto runtime: invalid managed size\n"))
}

fn object_bytes(payload: usize) -> &'static [u8] {
    let (_, header) = object_header(payload);
    let payload_size = object_payload_size(payload);
    if payload_size < std::mem::size_of::<usize>() {
        runtime_failure("scatto runtime: truncated managed text\n");
    }
    let length = unsafe { ptr::read_unaligned(payload as *const usize) };
    let data_start = payload
        .checked_add(std::mem::size_of::<usize>())
        .unwrap_or_else(|| runtime_failure("scatto runtime: managed text overflow\n"));
    let data_end = data_start
        .checked_add(length)
        .unwrap_or_else(|| runtime_failure("scatto runtime: managed text overflow\n"));
    let payload_end = payload
        .checked_add(payload_size)
        .unwrap_or_else(|| runtime_failure("scatto runtime: managed text overflow\n"));
    if data_end > payload_end {
        runtime_failure("scatto runtime: managed text length exceeds object size\n");
    }
    if header.kind != OBJECT_KIND_STRING && header.kind != OBJECT_KIND_BYTES {
        runtime_failure("scatto runtime: text operation on a non-text object\n");
    }
    unsafe { slice::from_raw_parts(data_start as *const u8, length) }
}

fn validate_text_object(payload: usize, expected_kind: u16) -> &'static [u8] {
    let (_, header) = object_header(payload);
    if header.kind != expected_kind {
        runtime_failure("scatto runtime: managed text kind mismatch\n");
    }
    let bytes = object_bytes(payload);
    if expected_kind == OBJECT_KIND_STRING && str::from_utf8(bytes).is_err() {
        runtime_failure("scatto runtime: corrupted managed String\n");
    }
    bytes
}

fn collect_locked(heap: &mut HeapState) {
    for &header in heap.objects.values() {
        unsafe {
            (*(header as *mut ObjectHeader)).mark = 0;
        }
    }

    let mut worklist = Vec::new();
    for frame in &heap.frames {
        if frame.entries == 0 || frame.count == 0 {
            continue;
        }
        let entries = frame.entries as *const RootEntry;
        for index in 0..frame.count {
            let entry = unsafe { *entries.add(index) };
            if entry.address == 0 || entry.descriptor == 0 {
                continue;
            }
            scan_root(
                entry.address,
                entry.descriptor,
                0,
                0,
                &heap.objects,
                &mut worklist,
            );
        }
    }

    while let Some(payload) = worklist.pop() {
        let Some(&header) = heap.objects.get(&payload) else {
            continue;
        };
        scan_object(header, &heap.objects, &mut worklist);
    }

    let mut previous = 0usize;
    let mut current = heap.head;
    let mut live_bytes = 0usize;
    while current != 0 {
        let header = unsafe { &mut *(current as *mut ObjectHeader) };
        let next_header = header.next;
        if header.mark != 0 {
            live_bytes = live_bytes.saturating_add(header.total_size);
            previous = current;
            current = next_header;
        } else {
            let descriptor = validate_object_descriptor(header.descriptor);
            let payload = current
                .checked_add(object_payload_offset(descriptor))
                .unwrap_or_else(|| runtime_failure("scatto runtime: invalid object address\n"));
            let align = usize::try_from(descriptor.align)
                .unwrap_or_else(|_| runtime_failure("scatto runtime: invalid object alignment\n"));
            heap.objects.remove(&payload);
            heap.bytes = heap.bytes.saturating_sub(header.total_size);
            if previous == 0 {
                heap.head = next_header;
            } else {
                unsafe {
                    (*(previous as *mut ObjectHeader)).next = next_header;
                }
            }
            unsafe {
                dealloc(
                    current as *mut u8,
                    Layout::from_size_align(header.total_size, align)
                        .unwrap_or_else(|_| runtime_failure("scatto runtime: invalid layout\n")),
                );
            }
            current = next_header;
        }
    }
    heap.live_bytes = live_bytes;
    heap.threshold = GC_DEFAULT_THRESHOLD.max(live_bytes.saturating_mul(2));
    heap.collections = heap.collections.saturating_add(1);
}

fn maybe_collect_locked(heap: &mut HeapState, requested: usize) {
    let projected = heap.bytes.saturating_add(requested);
    if heap.stress || projected >= heap.threshold {
        collect_locked(heap);
    }
}

fn scan_object(header_address: usize, objects: &HashMap<usize, usize>, worklist: &mut Vec<usize>) {
    let header = unsafe { &*(header_address as *const ObjectHeader) };
    if header.magic != OBJECT_MAGIC {
        runtime_failure("scatto runtime: corrupt object header during collection\n");
    }
    let descriptor = validate_object_descriptor(header.descriptor);
    let payload_offset = object_payload_offset(descriptor);
    let payload = header_address
        .checked_add(payload_offset)
        .unwrap_or_else(|| runtime_failure("scatto runtime: object address overflow\n"));
    if descriptor.root_blob != 0 {
        let payload_size = header
            .total_size
            .checked_sub(payload_offset)
            .unwrap_or_else(|| runtime_failure("scatto runtime: invalid object payload size\n"));
        if descriptor.root_offset as usize >= ROOT_DESCRIPTOR_MAX_SIZE {
            runtime_failure("scatto runtime: invalid object root offset\n");
        }
        scan_descriptor(
            payload,
            payload_size,
            descriptor.root_blob,
            descriptor.root_offset as usize,
            0,
            objects,
            worklist,
        );
    }
}

fn scan_root(
    address: usize,
    descriptor: usize,
    descriptor_offset: usize,
    depth: usize,
    objects: &HashMap<usize, usize>,
    worklist: &mut Vec<usize>,
) {
    let blob_size = read_descriptor_u32(descriptor, 36) as usize;
    if blob_size == 0 || blob_size > ROOT_DESCRIPTOR_MAX_SIZE {
        runtime_failure("scatto runtime: invalid root descriptor size\n");
    }
    scan_descriptor(
        address,
        usize::MAX,
        descriptor,
        descriptor_offset,
        depth,
        objects,
        worklist,
    );
}

fn scan_descriptor(
    address: usize,
    storage_size: usize,
    blob: usize,
    descriptor_offset: usize,
    depth: usize,
    objects: &HashMap<usize, usize>,
    worklist: &mut Vec<usize>,
) {
    if depth >= ROOT_DESCRIPTOR_MAX_DEPTH {
        runtime_failure("scatto runtime: root descriptor depth exceeded\n");
    }
    let blob_size = read_descriptor_u32(blob, 36) as usize;
    if descriptor_offset > blob_size || ROOT_HEADER_SIZE > blob_size - descriptor_offset {
        runtime_failure("scatto runtime: root descriptor offset outside blob\n");
    }
    let base = blob
        .checked_add(descriptor_offset)
        .unwrap_or_else(|| runtime_failure("scatto runtime: root descriptor overflow\n"));
    if read_descriptor_u32(base, 0) != ROOT_DESCRIPTOR_MAGIC {
        runtime_failure("scatto runtime: invalid root descriptor magic\n");
    }
    if read_descriptor_u16(base, 4) != ROOT_DESCRIPTOR_VERSION {
        runtime_failure("scatto runtime: unsupported root descriptor version\n");
    }
    let kind = read_descriptor_u16(base, 6);
    let size = read_descriptor_u32(base, 8) as usize;
    let align = read_descriptor_u32(base, 12) as usize;
    if (storage_size != usize::MAX && size > storage_size) || !align.is_power_of_two() || align == 0
    {
        runtime_failure("scatto runtime: root descriptor exceeds stack storage\n");
    }
    let field_count = read_descriptor_u32(base, 20) as usize;
    let fields_offset = read_descriptor_u32(base, 24) as usize;
    let variant_count = read_descriptor_u32(base, 28) as usize;
    let variants_offset = read_descriptor_u32(base, 32) as usize;

    match kind {
        ROOT_KIND_POINTER => {
            if size < std::mem::size_of::<usize>() {
                runtime_failure("scatto runtime: pointer descriptor is too small\n");
            }
            if field_count != 0 || variant_count != 0 {
                runtime_failure("scatto runtime: pointer descriptor has field tables\n");
            }
            let pointer = read_descriptor_usize(address, 0);
            mark_pointer(pointer, objects, worklist);
        }
        ROOT_KIND_STRUCT => {
            scan_fields(
                address,
                size,
                blob,
                blob_size,
                fields_offset,
                field_count,
                depth,
                objects,
                worklist,
            );
            if variant_count != 0 {
                runtime_failure("scatto runtime: struct descriptor has variants\n");
            }
        }
        ROOT_KIND_ENUM => {
            if field_count != 0 {
                runtime_failure("scatto runtime: enum descriptor has direct fields\n");
            }
            let tag_offset = read_descriptor_u32(base, 16) as usize;
            if tag_offset + 4 > size {
                runtime_failure("scatto runtime: enum tag is outside the value\n");
            }
            let tag = read_descriptor_u32(address, tag_offset);
            let variants_start = blob
                .checked_add(variants_offset)
                .unwrap_or_else(|| runtime_failure("scatto runtime: variant offset overflow\n"));
            if variants_offset > blob_size
                || variant_count.saturating_mul(ROOT_VARIANT_RECORD_SIZE)
                    > blob_size.saturating_sub(variants_offset)
            {
                runtime_failure("scatto runtime: variant table outside descriptor blob\n");
            }
            let mut found = None;
            for index in 0..variant_count {
                let variant = variants_start + index * ROOT_VARIANT_RECORD_SIZE;
                if read_descriptor_u32(variant, 0) == tag {
                    found = Some(variant);
                    break;
                }
            }
            let Some(variant) = found else {
                runtime_failure("scatto runtime: invalid tag in managed value\n");
            };
            let variant_count = read_descriptor_u32(variant, 4) as usize;
            let fields_offset = read_descriptor_u32(variant, 8) as usize;
            scan_fields(
                address,
                size,
                blob,
                blob_size,
                fields_offset,
                variant_count,
                depth,
                objects,
                worklist,
            );
        }
        _ => runtime_failure("scatto runtime: unknown root descriptor kind\n"),
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "descriptor walking keeps validated ABI fields explicit"
)]
fn scan_fields(
    address: usize,
    storage_size: usize,
    blob: usize,
    blob_size: usize,
    fields_offset: usize,
    field_count: usize,
    depth: usize,
    objects: &HashMap<usize, usize>,
    worklist: &mut Vec<usize>,
) {
    if field_count == 0 {
        return;
    }
    if fields_offset > blob_size
        || field_count.saturating_mul(ROOT_FIELD_RECORD_SIZE)
            > blob_size.saturating_sub(fields_offset)
    {
        runtime_failure("scatto runtime: field table outside descriptor blob\n");
    }
    let fields_start = blob
        .checked_add(fields_offset)
        .unwrap_or_else(|| runtime_failure("scatto runtime: field table overflow\n"));
    for index in 0..field_count {
        let field = fields_start + index * ROOT_FIELD_RECORD_SIZE;
        let offset = read_descriptor_u32(field, 0) as usize;
        let nested_offset = read_descriptor_u32(field, 8) as usize;
        let nested_base = blob
            .checked_add(nested_offset)
            .unwrap_or_else(|| runtime_failure("scatto runtime: nested descriptor overflow\n"));
        if nested_offset + ROOT_HEADER_SIZE > blob_size {
            runtime_failure("scatto runtime: nested descriptor outside blob\n");
        }
        let nested_size = read_descriptor_u32(nested_base, 8) as usize;
        if offset
            .checked_add(nested_size)
            .is_none_or(|end| end > storage_size)
        {
            runtime_failure("scatto runtime: nested field outside storage\n");
        }
        let field_address = address
            .checked_add(offset)
            .unwrap_or_else(|| runtime_failure("scatto runtime: nested field address overflow\n"));
        scan_descriptor(
            field_address,
            storage_size - offset,
            blob,
            nested_offset,
            depth + 1,
            objects,
            worklist,
        );
    }
}

fn mark_pointer(pointer: usize, objects: &HashMap<usize, usize>, worklist: &mut Vec<usize>) {
    if pointer == 0 {
        return;
    }
    let Some(&header) = objects.get(&pointer) else {
        runtime_failure("scatto runtime: root contains a non-object pointer\n");
    };
    let object = unsafe { &mut *(header as *mut ObjectHeader) };
    if object.mark == 0 {
        object.mark = 1;
        worklist.push(pointer);
    }
}

fn read_descriptor_u16(base: usize, offset: usize) -> u16 {
    unsafe { ptr::read_unaligned((base + offset) as *const u16) }
}

fn read_descriptor_u32(base: usize, offset: usize) -> u32 {
    unsafe { ptr::read_unaligned((base + offset) as *const u32) }
}

fn read_descriptor_usize(base: usize, offset: usize) -> usize {
    unsafe { ptr::read_unaligned((base + offset) as *const usize) }
}

fn alloc_raw(descriptor: usize, payload_size: usize) -> usize {
    let descriptor = validate_object_descriptor(descriptor);
    if payload_size > GC_MAX_ALLOCATION {
        runtime_failure("scatto runtime: allocation exceeds the limit\n");
    }
    let payload_offset = object_payload_offset(descriptor);
    let total_size = payload_offset
        .checked_add(payload_size)
        .unwrap_or_else(|| runtime_failure("scatto runtime: allocation size overflow\n"));
    let align = usize::try_from(descriptor.align)
        .unwrap_or_else(|_| runtime_failure("scatto runtime: invalid object alignment\n"));
    let layout = Layout::from_size_align(total_size, align)
        .unwrap_or_else(|_| runtime_failure("scatto runtime: invalid allocation layout\n"));
    with_heap(|heap| {
        maybe_collect_locked(heap, total_size);
        let raw = unsafe { alloc(layout) };
        if raw.is_null() {
            runtime_failure("scatto runtime: allocation failed\n");
        }
        let header = raw as *mut ObjectHeader;
        unsafe {
            ptr::write(
                header,
                ObjectHeader {
                    magic: OBJECT_MAGIC,
                    descriptor: descriptor as *const ObjectDescriptor as usize,
                    total_size,
                    next: heap.head,
                    mark: 0,
                    kind: descriptor.kind,
                    reserved: 0,
                },
            );
        }
        let payload = unsafe { raw.add(payload_offset) } as usize;
        heap.head = raw as usize;
        heap.objects.insert(payload, raw as usize);
        heap.bytes = heap.bytes.saturating_add(total_size);
        payload
    })
}

fn alloc_text(kind: u16, bytes: &[u8]) -> usize {
    let descriptor = match kind {
        OBJECT_KIND_STRING => &STRING_DESCRIPTOR,
        OBJECT_KIND_BYTES => &BYTES_DESCRIPTOR,
        _ => runtime_failure("scatto runtime: invalid text kind\n"),
    };
    if kind == OBJECT_KIND_STRING && str::from_utf8(bytes).is_err() {
        runtime_failure("scatto runtime: String source is not valid UTF-8\n");
    }
    let payload_size = std::mem::size_of::<usize>()
        .checked_add(bytes.len())
        .unwrap_or_else(|| runtime_failure("scatto runtime: text size overflow\n"));
    let payload = alloc_raw(descriptor as *const ObjectDescriptor as usize, payload_size);
    unsafe {
        ptr::write_unaligned(payload as *mut usize, bytes.len());
        if !bytes.is_empty() {
            ptr::copy_nonoverlapping(
                bytes.as_ptr(),
                (payload + std::mem::size_of::<usize>()) as *mut u8,
                bytes.len(),
            );
        }
    }
    payload
}

fn write_text_result(output: usize, value: Option<usize>, error: Option<u32>) {
    if output == 0 {
        runtime_failure("scatto runtime: missing text result storage\n");
    }
    unsafe {
        if let Some(error) = error {
            ptr::write_unaligned(output as *mut u32, 0);
            ptr::write_unaligned((output + 8) as *mut u32, error);
        } else {
            ptr::write_unaligned(output as *mut u32, 1);
            ptr::write_unaligned(
                (output + 8) as *mut usize,
                value.unwrap_or_else(|| runtime_failure("scatto runtime: missing text result\n")),
            );
        }
    }
}

#[unsafe(no_mangle)]
/// Allocates a managed object from a runtime-validated descriptor.
///
/// # Safety
///
/// `descriptor` must point to a readable descriptor for the duration of the call.
pub unsafe extern "C" fn scatto_rt_alloc(
    descriptor: *const ObjectDescriptor,
    payload_size: usize,
) -> *mut u8 {
    alloc_raw(descriptor as usize, payload_size) as *mut u8
}

#[unsafe(no_mangle)]
/// Registers a compiler-owned root frame with the runtime.
///
/// # Safety
///
/// `entries` must point to `count` initialized, writable root entries that stay
/// alive until the matching pop.
pub unsafe extern "C" fn scatto_rt_roots_push(entries: *mut RootEntry, count: usize) {
    if count == 0 {
        return;
    }
    if entries.is_null() {
        runtime_failure("scatto runtime: null root frame\n");
    }
    with_heap(|heap| {
        heap.frames.push(RootFrame {
            entries: entries as usize,
            count,
        });
    });
}

#[unsafe(no_mangle)]
pub extern "C" fn scatto_rt_roots_pop() {
    with_heap(|heap| {
        if heap.frames.pop().is_none() {
            runtime_failure("scatto runtime: root frame underflow\n");
        }
    });
}

#[unsafe(no_mangle)]
/// Copies UTF-8 bytes into a new managed String.
///
/// # Safety
///
/// For a non-zero `length`, `data` must point to that many readable bytes.
pub unsafe extern "C" fn scatto_rt_string_new(data: *const u8, length: usize) -> *mut u8 {
    let bytes = if length == 0 {
        &[]
    } else {
        if data.is_null() {
            runtime_failure("scatto runtime: null string source\n");
        }
        unsafe { slice::from_raw_parts(data, length) }
    };
    alloc_text(OBJECT_KIND_STRING, bytes) as *mut u8
}

#[unsafe(no_mangle)]
/// Copies bytes into a new managed Bytes value.
///
/// # Safety
///
/// For a non-zero `length`, `data` must point to that many readable bytes.
pub unsafe extern "C" fn scatto_rt_bytes_new(data: *const u8, length: usize) -> *mut u8 {
    let bytes = if length == 0 {
        &[]
    } else {
        if data.is_null() {
            runtime_failure("scatto runtime: null bytes source\n");
        }
        unsafe { slice::from_raw_parts(data, length) }
    };
    alloc_text(OBJECT_KIND_BYTES, bytes) as *mut u8
}

#[unsafe(no_mangle)]
/// Returns the byte length of a managed String.
///
/// # Safety
///
/// `value` must be a live managed String pointer.
pub unsafe extern "C" fn scatto_rt_string_len(value: *const u8) -> usize {
    validate_text_object(value as usize, OBJECT_KIND_STRING).len()
}

#[unsafe(no_mangle)]
/// Compares two managed text values by content.
///
/// # Safety
///
/// `left` and `right` must be live managed text pointers with matching kinds.
pub unsafe extern "C" fn scatto_rt_text_equal(left: *const u8, right: *const u8) -> u8 {
    let left = object_bytes(left as usize);
    let right = object_bytes(right as usize);
    u8::from(left == right)
}

#[unsafe(no_mangle)]
/// Counts Unicode scalar values in a managed String.
///
/// # Safety
///
/// `value` must be a live managed String pointer.
pub unsafe extern "C" fn scatto_rt_text_char_count(value: *const u8) -> i64 {
    let bytes = validate_text_object(value as usize, OBJECT_KIND_STRING);
    let text = str::from_utf8(bytes)
        .unwrap_or_else(|_| runtime_failure("scatto runtime: corrupted managed String\n"));
    i64::try_from(text.chars().count())
        .unwrap_or_else(|_| runtime_failure("scatto runtime: character count overflow\n"))
}

#[unsafe(no_mangle)]
/// Converts managed Bytes to managed String storage.
///
/// # Safety
///
/// `value` must be live managed Bytes and `output` must point to two aligned
/// result words.
pub unsafe extern "C" fn scatto_rt_text_from_utf8(value: *const u8, output: *mut u8) {
    let bytes = validate_text_object(value as usize, OBJECT_KIND_BYTES);
    match str::from_utf8(bytes) {
        Ok(text) => {
            let string = alloc_text(OBJECT_KIND_STRING, text.as_bytes());
            write_text_result(output as usize, Some(string), None);
        }
        Err(_) => write_text_result(output as usize, None, Some(0)),
    }
}

#[unsafe(no_mangle)]
/// Copies a managed String into managed Bytes.
///
/// # Safety
///
/// `value` must be a live managed String pointer.
pub unsafe extern "C" fn scatto_rt_text_to_utf8(value: *const u8) -> *mut u8 {
    let bytes = validate_text_object(value as usize, OBJECT_KIND_STRING);
    alloc_text(OBJECT_KIND_BYTES, bytes) as *mut u8
}

#[unsafe(no_mangle)]
/// Slices a managed String on validated UTF-8 byte boundaries.
///
/// # Safety
///
/// `value` must be a live managed String and `output` must point to two aligned
/// result words.
pub unsafe extern "C" fn scatto_rt_text_slice(
    value: *const u8,
    start: i64,
    end: i64,
    output: *mut u8,
) {
    let bytes = validate_text_object(value as usize, OBJECT_KIND_STRING);
    let text = str::from_utf8(bytes)
        .unwrap_or_else(|_| runtime_failure("scatto runtime: corrupted managed String\n"));
    let Ok(start) = usize::try_from(start) else {
        write_text_result(output as usize, None, Some(2));
        return;
    };
    let Ok(end) = usize::try_from(end) else {
        write_text_result(output as usize, None, Some(2));
        return;
    };
    if start > end || end > bytes.len() {
        write_text_result(output as usize, None, Some(2));
        return;
    }
    if !text.is_char_boundary(start) || !text.is_char_boundary(end) {
        write_text_result(output as usize, None, Some(1));
        return;
    }
    let string = alloc_text(OBJECT_KIND_STRING, &bytes[start..end]);
    write_text_result(output as usize, Some(string), None);
}

#[unsafe(no_mangle)]
/// Writes a managed String followed by a newline.
///
/// # Safety
///
/// `value` must be a live managed String pointer.
pub unsafe extern "C" fn scatto_rt_console_print_string(value: *const u8) {
    let bytes = validate_text_object(value as usize, OBJECT_KIND_STRING);
    let result = panic::catch_unwind(AssertUnwindSafe(|| {
        let stdout = io::stdout();
        let mut output = stdout.lock();
        output.write_all(bytes)?;
        output.write_all(b"\n")
    }));
    match result {
        Ok(Ok(())) => {}
        Ok(Err(_)) | Err(_) => std::process::abort(),
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn scatto_rt_gc_collect() {
    with_heap(collect_locked);
}

#[unsafe(no_mangle)]
pub extern "C" fn scatto_rt_gc_stress(enabled: u8) {
    with_heap(|heap| heap.stress = enabled != 0);
}

#[unsafe(no_mangle)]
pub extern "C" fn scatto_rt_gc_live_bytes() -> u64 {
    with_heap(|heap| u64::try_from(heap.live_bytes).unwrap_or(u64::MAX))
}

#[cfg(test)]
fn test_heap_metrics() -> (usize, usize, u64) {
    with_heap(|heap| (heap.bytes, heap.threshold, heap.collections))
}

#[cfg(test)]
fn test_root_depth() -> usize {
    with_heap(|heap| heap.frames.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    static TEST_LOCK: Mutex<()> = Mutex::new(());

    #[repr(C)]
    struct TestRootDescriptor {
        magic: u32,
        version: u16,
        kind: u16,
        size: u32,
        align: u32,
        tag_offset: u32,
        field_count: u32,
        fields_offset: u32,
        variant_count: u32,
        variants_offset: u32,
        blob_size: u32,
        reserved: [u8; 8],
    }

    #[repr(C)]
    struct TestFieldRecord {
        offset: u32,
        reserved: u32,
        nested_offset: u32,
        reserved2: u32,
    }

    #[repr(C)]
    struct CycleDescriptorBlob {
        header: TestRootDescriptor,
        field: TestFieldRecord,
        child: TestRootDescriptor,
    }

    #[repr(C)]
    struct TestObjectDescriptor {
        magic: u32,
        version: u16,
        kind: u16,
        align: u32,
        payload_align: u32,
        root_blob: usize,
        root_offset: u32,
        reserved: u32,
    }

    static POINTER_DESCRIPTOR: TestRootDescriptor = TestRootDescriptor {
        magic: ROOT_DESCRIPTOR_MAGIC,
        version: ROOT_DESCRIPTOR_VERSION,
        kind: ROOT_KIND_POINTER,
        size: 8,
        align: 8,
        tag_offset: 0,
        field_count: 0,
        fields_offset: 0,
        variant_count: 0,
        variants_offset: 0,
        blob_size: ROOT_HEADER_SIZE as u32,
        reserved: [0; 8],
    };

    static CYCLE_DESCRIPTOR: CycleDescriptorBlob = CycleDescriptorBlob {
        header: TestRootDescriptor {
            magic: ROOT_DESCRIPTOR_MAGIC,
            version: ROOT_DESCRIPTOR_VERSION,
            kind: ROOT_KIND_STRUCT,
            size: 8,
            align: 8,
            tag_offset: 0,
            field_count: 1,
            fields_offset: 48,
            variant_count: 0,
            variants_offset: 0,
            blob_size: 112,
            reserved: [0; 8],
        },
        field: TestFieldRecord {
            offset: 0,
            reserved: 0,
            nested_offset: 64,
            reserved2: 0,
        },
        child: TestRootDescriptor {
            magic: ROOT_DESCRIPTOR_MAGIC,
            version: ROOT_DESCRIPTOR_VERSION,
            kind: ROOT_KIND_POINTER,
            size: 8,
            align: 8,
            tag_offset: 0,
            field_count: 0,
            fields_offset: 0,
            variant_count: 0,
            variants_offset: 0,
            blob_size: 112,
            reserved: [0; 8],
        },
    };

    #[test]
    fn integer_line_has_decimal_text_and_one_newline() {
        assert_eq!(format_i64_line(0), "0\n");
        assert_eq!(format_i64_line(-42), "-42\n");
        assert_eq!(format_i64_line(i64::MIN), "-9223372036854775808\n");
        assert_eq!(format_i64_line(i64::MAX), "9223372036854775807\n");
    }

    #[test]
    fn checked_helpers_return_valid_values() {
        assert_eq!(scatto_rt_int_add(20, 22), 42);
        assert_eq!(scatto_rt_int_sub(20, 22), -2);
        assert_eq!(scatto_rt_int_mul(-6, 7), -42);
        assert_eq!(scatto_rt_int_div(-7, 2), -3);
        assert_eq!(scatto_rt_int_rem(-7, 2), -1);
        assert_eq!(scatto_rt_int_neg(41), -41);
        assert_eq!(scatto_rt_int_add(i64::MAX - 1, 1), i64::MAX);
        assert_eq!(scatto_rt_int_sub(i64::MIN + 1, 1), i64::MIN);
    }

    #[test]
    fn passing_test_assertions_return_normally() {
        scatto_rt_test_assert_eq_i64(42, 42);
        scatto_rt_test_assert_bool(1);
    }

    #[test]
    fn aggregate_copy_preserves_all_bytes() {
        let source = [0_u8, 1, 2, 3, 4, 5, 6, 7];
        let mut destination = [0xff_u8; 8];
        unsafe {
            scatto_rt_copy_bytes(destination.as_mut_ptr(), source.as_ptr(), source.len());
        }
        assert_eq!(destination, source);
    }

    #[test]
    fn zero_sized_text_and_bytes_need_no_source_pointer() {
        let _guard = TEST_LOCK.lock().unwrap();
        let text = unsafe { scatto_rt_string_new(ptr::null(), 0) };
        let bytes = unsafe { scatto_rt_bytes_new(ptr::null(), 0) };

        assert_eq!(unsafe { scatto_rt_string_len(text) }, 0);
        assert_eq!(unsafe { scatto_rt_text_char_count(text) }, 0);
        assert_eq!(unsafe { scatto_rt_text_equal(text, text) }, 1);
        assert!(object_bytes(bytes as usize).is_empty());
    }

    #[test]
    fn stress_mode_collects_before_each_allocation() {
        let _guard = TEST_LOCK.lock().unwrap();
        scatto_rt_gc_stress(1);
        let before = test_heap_metrics().2;
        let text = unsafe { scatto_rt_string_new(b"stress".as_ptr(), 6) };
        assert!(!text.is_null());
        assert!(test_heap_metrics().2 > before);

        scatto_rt_gc_stress(0);
        scatto_rt_gc_collect();
        assert_eq!(scatto_rt_gc_live_bytes(), 0);
    }

    #[test]
    fn live_set_grows_the_collection_threshold_and_reset_restores_it() {
        let _guard = TEST_LOCK.lock().unwrap();
        scatto_rt_gc_stress(0);
        scatto_rt_gc_collect();
        let source = vec![b'a'; 3 * 1024 * 1024];
        let text = unsafe { scatto_rt_string_new(source.as_ptr(), source.len()) };
        let mut root_value = text as usize;
        let mut entry = RootEntry {
            address: &mut root_value as *mut usize as usize,
            descriptor: &POINTER_DESCRIPTOR as *const TestRootDescriptor as usize,
        };
        unsafe { scatto_rt_roots_push(&mut entry, 1) };

        scatto_rt_gc_collect();
        let live = scatto_rt_gc_live_bytes();
        let threshold = test_heap_metrics().1;
        assert!(live >= source.len() as u64);
        assert!(threshold > GC_DEFAULT_THRESHOLD);
        assert!(threshold >= (live as usize).saturating_mul(2));

        scatto_rt_roots_pop();
        scatto_rt_gc_collect();
        assert_eq!(scatto_rt_gc_live_bytes(), 0);
        assert_eq!(test_heap_metrics().1, GC_DEFAULT_THRESHOLD);
    }

    #[test]
    fn root_frame_push_and_pop_are_balanced() {
        let _guard = TEST_LOCK.lock().unwrap();
        let before = test_root_depth();
        let mut root_value = 0usize;
        let mut entry = RootEntry {
            address: &mut root_value as *mut usize as usize,
            descriptor: &POINTER_DESCRIPTOR as *const TestRootDescriptor as usize,
        };

        unsafe { scatto_rt_roots_push(&mut entry, 1) };
        assert_eq!(test_root_depth(), before + 1);
        scatto_rt_roots_pop();
        assert_eq!(test_root_depth(), before);
    }

    #[test]
    fn object_payload_alignment_and_deallocation_follow_the_descriptor() {
        let _guard = TEST_LOCK.lock().unwrap();
        let descriptor = TestObjectDescriptor {
            magic: OBJECT_DESCRIPTOR_MAGIC,
            version: OBJECT_DESCRIPTOR_VERSION,
            kind: OBJECT_KIND_STRING,
            align: 16,
            payload_align: 16,
            root_blob: 0,
            root_offset: 0,
            reserved: 0,
        };
        scatto_rt_gc_collect();
        let payload = unsafe {
            scatto_rt_alloc(
                &descriptor as *const TestObjectDescriptor as *const ObjectDescriptor,
                8,
            )
        };

        assert_eq!(payload as usize % 16, 0);
        scatto_rt_gc_collect();
        assert_eq!(scatto_rt_gc_live_bytes(), 0);
    }

    #[test]
    fn text_operations_validate_utf8_boundaries_and_ranges() {
        let _guard = TEST_LOCK.lock().unwrap();
        let source = b"h\xc3\xa9llo";
        let text = unsafe { scatto_rt_string_new(source.as_ptr(), source.len()) };
        assert!(!text.is_null());
        assert_eq!(unsafe { scatto_rt_string_len(text) }, 6);
        assert_eq!(unsafe { scatto_rt_text_char_count(text) }, 5);

        let bytes = unsafe { scatto_rt_text_to_utf8(text) };
        assert_eq!(object_bytes(bytes as usize), source);
        assert_eq!(unsafe { scatto_rt_text_equal(text, text) }, 1);

        let mut result = [0u64; 2];
        let result_ptr = result.as_mut_ptr() as *mut u8;
        unsafe { scatto_rt_text_slice(text, 0, 1, result_ptr) };
        assert_eq!(
            unsafe { ptr::read_unaligned(result.as_ptr() as *const u32) },
            1
        );
        let slice = unsafe { ptr::read_unaligned(result.as_ptr().add(1) as *const usize) };
        assert_eq!(object_bytes(slice), b"h");

        unsafe { scatto_rt_text_slice(text, 0, 2, result_ptr) };
        assert_eq!(
            unsafe { ptr::read_unaligned(result.as_ptr() as *const u32) },
            0
        );
        assert_eq!(
            unsafe { ptr::read_unaligned(result.as_ptr().add(1) as *const u32) },
            1
        );

        unsafe { scatto_rt_text_slice(text, -1, 1, result_ptr) };
        assert_eq!(
            unsafe { ptr::read_unaligned(result.as_ptr() as *const u32) },
            0
        );
        assert_eq!(
            unsafe { ptr::read_unaligned(result.as_ptr().add(1) as *const u32) },
            2
        );

        unsafe { scatto_rt_text_from_utf8(bytes, result_ptr) };
        assert_eq!(
            unsafe { ptr::read_unaligned(result.as_ptr() as *const u32) },
            1
        );
        let converted = unsafe { ptr::read_unaligned(result.as_ptr().add(1) as *const usize) };
        assert_eq!(object_bytes(converted), source);

        let invalid_bytes = unsafe { scatto_rt_bytes_new([0xff, 0xfe].as_ptr(), 2) };
        unsafe { scatto_rt_text_from_utf8(invalid_bytes, result_ptr) };
        assert_eq!(
            unsafe { ptr::read_unaligned(result.as_ptr() as *const u32) },
            0
        );
        assert_eq!(
            unsafe { ptr::read_unaligned(result.as_ptr().add(1) as *const u32) },
            0
        );
    }

    #[test]
    fn precise_roots_keep_text_alive_during_stress_collection() {
        let _guard = TEST_LOCK.lock().unwrap();
        let source = b"rooted";
        let text = unsafe { scatto_rt_string_new(source.as_ptr(), source.len()) };
        let mut root_value = text as usize;
        let mut entry = RootEntry {
            address: &mut root_value as *mut usize as usize,
            descriptor: &POINTER_DESCRIPTOR as *const TestRootDescriptor as usize,
        };
        unsafe { scatto_rt_roots_push(&mut entry, 1) };
        scatto_rt_gc_stress(1);
        let other = unsafe { scatto_rt_string_new(b"other".as_ptr(), 5) };
        assert_eq!(object_bytes(text as usize), source);
        assert_eq!(object_bytes(other as usize), b"other");
        scatto_rt_gc_stress(0);
        scatto_rt_roots_pop();
        scatto_rt_gc_collect();
        assert_eq!(scatto_rt_gc_live_bytes(), 0);
    }

    #[test]
    fn heap_cycles_are_marked_through_descriptors_and_reclaimed() {
        let _guard = TEST_LOCK.lock().unwrap();
        let descriptor = TestObjectDescriptor {
            magic: OBJECT_DESCRIPTOR_MAGIC,
            version: OBJECT_DESCRIPTOR_VERSION,
            kind: OBJECT_KIND_STRING,
            align: 8,
            payload_align: 8,
            root_blob: &CYCLE_DESCRIPTOR.header as *const TestRootDescriptor as usize,
            root_offset: 0,
            reserved: 0,
        };
        scatto_rt_gc_stress(1);
        let first = unsafe {
            scatto_rt_alloc(
                &descriptor as *const TestObjectDescriptor as *const ObjectDescriptor,
                8,
            )
        };
        let mut root = first as usize;
        let mut entry = RootEntry {
            address: &mut root as *mut usize as usize,
            descriptor: &POINTER_DESCRIPTOR as *const TestRootDescriptor as usize,
        };
        unsafe { scatto_rt_roots_push(&mut entry, 1) };
        let second = unsafe {
            scatto_rt_alloc(
                &descriptor as *const TestObjectDescriptor as *const ObjectDescriptor,
                8,
            )
        };
        unsafe {
            ptr::write_unaligned(first as *mut usize, second as usize);
            ptr::write_unaligned(second as *mut usize, first as usize);
        }
        scatto_rt_gc_collect();
        assert!(scatto_rt_gc_live_bytes() >= 2 * std::mem::size_of::<ObjectHeader>() as u64);
        scatto_rt_gc_stress(0);
        scatto_rt_roots_pop();
        scatto_rt_gc_collect();
        assert_eq!(scatto_rt_gc_live_bytes(), 0);
    }

    fn run_fatal_child(test: &str) -> std::process::Output {
        let executable = std::env::current_exe().expect("test executable path");
        std::process::Command::new(executable)
            .args(["--exact", test, "--ignored", "--nocapture"])
            .output()
            .expect("fatal child process")
    }

    #[test]
    fn malformed_root_descriptor_fails_with_exit_70() {
        let output = run_fatal_child("tests::malformed_root_descriptor_child");
        assert_eq!(output.status.code(), Some(RUNTIME_FAILURE_EXIT_CODE));
        assert!(
            String::from_utf8_lossy(&output.stderr)
                .contains("scatto runtime: invalid root descriptor")
        );
    }

    #[test]
    fn malformed_object_descriptor_fails_with_exit_70() {
        let output = run_fatal_child("tests::malformed_object_descriptor_child");
        assert_eq!(output.status.code(), Some(RUNTIME_FAILURE_EXIT_CODE));
        assert!(
            String::from_utf8_lossy(&output.stderr)
                .contains("scatto runtime: invalid object descriptor")
        );
    }

    #[test]
    fn malformed_utf8_fails_with_exit_70() {
        let output = run_fatal_child("tests::malformed_utf8_child");
        assert_eq!(output.status.code(), Some(RUNTIME_FAILURE_EXIT_CODE));
        assert!(
            String::from_utf8_lossy(&output.stderr)
                .contains("scatto runtime: String source is not valid UTF-8")
        );
    }

    #[test]
    fn allocation_limit_fails_with_exit_70() {
        let output = run_fatal_child("tests::allocation_limit_child");
        assert_eq!(output.status.code(), Some(RUNTIME_FAILURE_EXIT_CODE));
        assert!(
            String::from_utf8_lossy(&output.stderr)
                .contains("scatto runtime: allocation exceeds the limit")
        );
    }

    #[test]
    fn root_frame_underflow_fails_with_exit_70() {
        let output = run_fatal_child("tests::root_pop_underflow_child");
        assert_eq!(output.status.code(), Some(RUNTIME_FAILURE_EXIT_CODE));
        assert!(
            String::from_utf8_lossy(&output.stderr)
                .contains("scatto runtime: root frame underflow")
        );
    }

    #[test]
    fn non_object_text_pointer_fails_with_exit_70() {
        let output = run_fatal_child("tests::non_object_text_pointer_child");
        assert_eq!(output.status.code(), Some(RUNTIME_FAILURE_EXIT_CODE));
        assert!(
            String::from_utf8_lossy(&output.stderr)
                .contains("scatto runtime: managed pointer is not a live object")
        );
    }

    #[test]
    #[ignore = "spawned by the allocation-limit regression test"]
    fn allocation_limit_child() {
        unsafe {
            scatto_rt_alloc(
                &STRING_DESCRIPTOR as *const ObjectDescriptor,
                GC_MAX_ALLOCATION + 1,
            );
        }
    }

    #[test]
    #[ignore = "spawned by the root-underflow regression test"]
    fn root_pop_underflow_child() {
        scatto_rt_roots_pop();
    }

    #[test]
    #[ignore = "spawned by the non-object-pointer regression test"]
    fn non_object_text_pointer_child() {
        let not_an_object = [0_u8; 8];
        unsafe {
            scatto_rt_string_len(not_an_object.as_ptr());
        }
    }

    #[test]
    #[ignore = "spawned by the malformed-root regression test"]
    fn malformed_root_descriptor_child() {
        let mut bad = TestRootDescriptor {
            magic: 0,
            version: ROOT_DESCRIPTOR_VERSION,
            kind: ROOT_KIND_POINTER,
            size: 8,
            align: 8,
            tag_offset: 0,
            field_count: 0,
            fields_offset: 0,
            variant_count: 0,
            variants_offset: 0,
            blob_size: ROOT_HEADER_SIZE as u32,
            reserved: [0; 8],
        };
        let mut root = 0usize;
        let mut entry = RootEntry {
            address: &mut root as *mut usize as usize,
            descriptor: &mut bad as *mut TestRootDescriptor as usize,
        };
        unsafe { scatto_rt_roots_push(&mut entry, 1) };
        scatto_rt_gc_collect();
    }

    #[test]
    #[ignore = "spawned by the malformed-object regression test"]
    fn malformed_object_descriptor_child() {
        let bad = TestObjectDescriptor {
            magic: 0,
            version: OBJECT_DESCRIPTOR_VERSION,
            kind: 99,
            align: 8,
            payload_align: 8,
            root_blob: 0,
            root_offset: 0,
            reserved: 0,
        };
        unsafe {
            scatto_rt_alloc(
                &bad as *const TestObjectDescriptor as *const ObjectDescriptor,
                8,
            );
        }
    }

    #[test]
    #[ignore = "spawned by the malformed-UTF-8 regression test"]
    fn malformed_utf8_child() {
        unsafe { scatto_rt_string_new([0xff].as_ptr(), 1) };
    }

    #[test]
    fn trap_codes_have_stable_bounded_messages() {
        assert_eq!(
            trap_message(TRAP_INTEGER_OVERFLOW),
            "scatto trap: integer overflow\n"
        );
        assert_eq!(
            trap_message(TRAP_DIVIDE_BY_ZERO),
            "scatto trap: integer division by zero\n"
        );
        assert_eq!(
            trap_message(TRAP_MIN_DIV_NEG_ONE),
            "scatto trap: integer overflow\n"
        );
        assert_eq!(
            trap_message(u32::MAX),
            "scatto trap: internal runtime failure\n"
        );
    }
}
