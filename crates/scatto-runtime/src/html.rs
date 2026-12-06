//! Managed values and FFI for the compiler-recognised `std.html` surface.

use std::mem::size_of;
use std::ptr;
use std::slice;
use std::str;

use scatto_html::{HtmlError, snapshot};

use crate::{
    GC_MAX_ALLOCATION, OBJECT_DESCRIPTOR_MAGIC, OBJECT_DESCRIPTOR_VERSION, OBJECT_KIND_ARRAY,
    OBJECT_KIND_HTML_DOCUMENT, OBJECT_KIND_HTML_NODE, OBJECT_KIND_STRING, ObjectDescriptor,
    ROOT_KIND_ARRAY, ROOT_KIND_POINTER, RootEntry, alloc_raw, alloc_text, array_layout,
    object_header, object_payload_size, runtime_failure, scatto_rt_roots_pop, scatto_rt_roots_push,
    validate_object_descriptor, validate_root_descriptor_header, validate_text_object,
};

const HTML_RESULT_SIZE: usize = 24;
const HTML_OPTION_RESULT_SIZE: usize = 16;
const HTML_DOCUMENT_LENGTH_SIZE: usize = size_of::<usize>();
pub(super) const HTML_NODE_SIZE: usize = 16;
const HTML_RESULT_OK: u32 = 1;
const HTML_RESULT_ERR: u32 = 0;
const HTML_OPTION_SOME: u32 = 1;
const HTML_OPTION_NONE: u32 = 0;

static HTML_DOCUMENT_DESCRIPTOR: ObjectDescriptor = ObjectDescriptor {
    magic: OBJECT_DESCRIPTOR_MAGIC,
    version: OBJECT_DESCRIPTOR_VERSION,
    kind: OBJECT_KIND_HTML_DOCUMENT,
    align: 8,
    payload_align: 8,
    root_blob: 0,
    root_offset: 0,
    reserved: 0,
};

fn checked_output(output: *mut u8, size: usize) -> usize {
    if output.is_null() || (output as usize).checked_add(size).is_none() {
        runtime_failure("scatto runtime: invalid HTML result storage\n");
    }
    output as usize
}

fn error_parts(error: HtmlError) -> (u32, Option<i64>) {
    match error {
        HtmlError::InputLimit => (0, None),
        HtmlError::NodeLimit => (1, None),
        HtmlError::DepthLimit => (2, None),
        HtmlError::SelectorLimit => (3, None),
        HtmlError::InvalidSelector { offset } => (
            4,
            Some(i64::try_from(offset).unwrap_or_else(|_| {
                runtime_failure("scatto runtime: HTML selector offset overflow\n")
            })),
        ),
        HtmlError::MatchLimit => (5, None),
        HtmlError::TextLimit => (6, None),
        HtmlError::SnapshotLimit => (7, None),
        HtmlError::InvalidNode => {
            runtime_failure("scatto runtime: HTML core returned an invalid node\n")
        }
    }
}

fn write_html_result(output: usize, value: Option<usize>, error: Option<HtmlError>) {
    // SAFETY: every caller validates writable result storage before calling.
    unsafe {
        ptr::write_bytes(output as *mut u8, 0, HTML_RESULT_SIZE);
        if let Some(error) = error {
            let (tag, offset) = error_parts(error);
            ptr::write_unaligned(output as *mut u32, HTML_RESULT_ERR);
            ptr::write_unaligned((output + 8) as *mut u32, tag);
            ptr::write_unaligned((output + 16) as *mut i64, offset.unwrap_or(0));
        } else {
            ptr::write_unaligned(output as *mut u32, HTML_RESULT_OK);
            ptr::write_unaligned(
                (output + 8) as *mut usize,
                value.unwrap_or_else(|| runtime_failure("scatto runtime: missing HTML result\n")),
            );
            ptr::write_unaligned((output + 16) as *mut i64, 0);
        }
    }
}

fn write_html_option(output: usize, value: Option<usize>) {
    // SAFETY: the caller validates writable Option<String> result storage.
    unsafe {
        ptr::write_bytes(output as *mut u8, 0, HTML_OPTION_RESULT_SIZE);
        match value {
            Some(value) => {
                ptr::write_unaligned(output as *mut u32, HTML_OPTION_SOME);
                ptr::write_unaligned((output + 8) as *mut usize, value);
            }
            None => {
                ptr::write_unaligned(output as *mut u32, HTML_OPTION_NONE);
                ptr::write_unaligned((output + 8) as *mut usize, 0);
            }
        }
    }
}

fn with_document<T>(
    payload: usize,
    operation: impl for<'a> FnOnce(&snapshot::DocumentView<'a>) -> T,
) -> T {
    let (_, header) = object_header(payload);
    if header.kind != OBJECT_KIND_HTML_DOCUMENT
        || header.descriptor != &HTML_DOCUMENT_DESCRIPTOR as *const _ as usize
    {
        runtime_failure("scatto runtime: HTML document has the wrong object kind\n");
    }
    let payload_size = object_payload_size(payload);
    if payload_size < HTML_DOCUMENT_LENGTH_SIZE {
        runtime_failure("scatto runtime: truncated HTML document\n");
    }
    // SAFETY: the managed allocation contains the validated length prefix.
    let raw_length = unsafe { ptr::read_unaligned(payload as *const usize) };
    if raw_length > snapshot::MAX_SNAPSHOT_BYTES {
        runtime_failure("scatto runtime: HTML snapshot exceeds the limit\n");
    }
    let expected_size = HTML_DOCUMENT_LENGTH_SIZE
        .checked_add(raw_length)
        .unwrap_or_else(|| runtime_failure("scatto runtime: HTML document size overflow\n"));
    if expected_size != payload_size {
        runtime_failure("scatto runtime: invalid HTML document size\n");
    }
    // SAFETY: `payload` is a live managed object; checked allocation size and
    // serialized length bound this view, and callers keep the document rooted.
    let bytes = unsafe {
        slice::from_raw_parts(
            (payload + HTML_DOCUMENT_LENGTH_SIZE) as *const u8,
            raw_length,
        )
    };
    let document = snapshot::DocumentView::from_bytes(bytes)
        .unwrap_or_else(|| runtime_failure("scatto runtime: corrupt HTML snapshot\n"));
    operation(&document)
}

fn html_node(payload: usize) -> (usize, u32) {
    let (_, header) = object_header(payload);
    if header.kind != OBJECT_KIND_HTML_NODE {
        runtime_failure("scatto runtime: expected an HTML node handle\n");
    }
    let descriptor = validate_object_descriptor(header.descriptor);
    if !is_html_node_descriptor(descriptor) {
        runtime_failure("scatto runtime: HTML node descriptor mismatch\n");
    }
    let payload_size = object_payload_size(payload);
    if payload_size != HTML_NODE_SIZE {
        runtime_failure("scatto runtime: invalid HTML node handle size\n");
    }
    // SAFETY: this live managed object has the fixed node layout checked above.
    let document = unsafe { ptr::read_unaligned(payload as *const usize) };
    // SAFETY: the fixed-size node allocation contains the index field.
    let index = unsafe { ptr::read_unaligned((payload + 8) as *const u32) };
    if document == 0 {
        runtime_failure("scatto runtime: HTML node has no document\n");
    }
    (document, index)
}

#[unsafe(no_mangle)]
/// Parses an HTML string into an immutable managed document snapshot.
///
/// # Safety
/// `input` must be a live, rooted managed String and `output` writable storage
/// for a 24-byte `Result<HtmlDocument, HtmlError>`.
pub unsafe extern "C" fn scatto_rt_html_parse(input: *const u8, output: *mut u8) {
    let output = checked_output(output, HTML_RESULT_SIZE);
    if input.is_null() {
        runtime_failure("scatto runtime: missing HTML input\n");
    }
    let input = validate_text_object(input as usize, OBJECT_KIND_STRING);
    let source = str::from_utf8(input)
        .unwrap_or_else(|_| runtime_failure("scatto runtime: corrupted HTML input String\n"));
    let prepared = match snapshot::prepare(source) {
        Ok(prepared) => prepared,
        Err(error) => {
            write_html_result(output, None, Some(error));
            return;
        }
    };
    let payload_size = HTML_DOCUMENT_LENGTH_SIZE
        .checked_add(prepared.encoded_len())
        .unwrap_or_else(|| runtime_failure("scatto runtime: HTML document size overflow\n"));
    if payload_size > GC_MAX_ALLOCATION {
        write_html_result(output, None, Some(HtmlError::SnapshotLimit));
        return;
    }
    let document = alloc_raw(
        &HTML_DOCUMENT_DESCRIPTOR as *const ObjectDescriptor as usize,
        payload_size,
    );
    // SAFETY: the freshly allocated payload has room for the length prefix
    // and exactly prepared.encoded_len() bytes. Initialize the bytes before forming
    // the mutable slice. The serializer makes no managed allocations or
    // safepoint calls, and the handle is published only after initialization.
    unsafe {
        ptr::write_unaligned(document as *mut usize, prepared.encoded_len());
        let target = (document + HTML_DOCUMENT_LENGTH_SIZE) as *mut u8;
        ptr::write_bytes(target, 0, prepared.encoded_len());
        prepared.write(std::slice::from_raw_parts_mut(
            target,
            prepared.encoded_len(),
        ));
    }
    write_html_result(output, Some(document), None);
}

#[unsafe(no_mangle)]
/// Selects HTML elements and returns an array of managed node handles.
///
/// # Safety
/// `document` and `selector` must be live, rooted managed HtmlDocument/String values;
/// `array_descriptor` must be the compiler descriptor for `Array<HtmlNode>`;
/// `output` must be writable 24-byte `Result<Array<HtmlNode>, HtmlError>` storage.
pub unsafe extern "C" fn scatto_rt_html_select(
    document: *const u8,
    selector: *const u8,
    array_descriptor: *const ObjectDescriptor,
    output: *mut u8,
) {
    let output = checked_output(output, HTML_RESULT_SIZE);
    if document.is_null() || selector.is_null() || array_descriptor.is_null() {
        runtime_failure("scatto runtime: missing HTML selector argument\n");
    }
    let document = document as usize;
    let selector_bytes = validate_text_object(selector as usize, OBJECT_KIND_STRING);
    let selector = str::from_utf8(selector_bytes)
        .unwrap_or_else(|_| runtime_failure("scatto runtime: corrupted HTML selector String\n"));
    if selector.len() > 512 {
        write_html_result(output, None, Some(HtmlError::SelectorLimit));
        return;
    }
    let descriptor = validate_object_descriptor(array_descriptor as usize);
    if descriptor.kind != OBJECT_KIND_ARRAY {
        runtime_failure("scatto runtime: HTML selection requires an array descriptor\n");
    }
    let (data_offset, element_size, element_align, stride) = array_layout(descriptor);
    let (_, _, child_offset) =
        validate_root_descriptor_header(descriptor.root_blob, ROOT_KIND_ARRAY);
    if crate::read_descriptor_u16(descriptor.root_blob, child_offset + 6) != ROOT_KIND_POINTER
        || element_size != size_of::<usize>()
        || element_align != align_of::<usize>()
        || stride != size_of::<usize>()
    {
        runtime_failure("scatto runtime: HTML selection requires an HtmlNode pointer array\n");
    }
    let indexes = match with_document(document, |view| view.select(selector)) {
        Ok(indexes) => indexes,
        Err(error) => {
            write_html_result(output, None, Some(error));
            return;
        }
    };

    let mut document_root = document;
    let mut document_entry = RootEntry {
        address: ptr::addr_of_mut!(document_root) as usize,
        descriptor: &crate::POINTER_ROOT_DESCRIPTOR as *const _ as usize,
    };
    // SAFETY: root entry and slot remain live until the matching pop below.
    unsafe { scatto_rt_roots_push(&mut document_entry, 1) };
    let array = crate::allocate_array(descriptor, indexes.len());
    let mut array_root = array;
    let mut array_entry = RootEntry {
        address: ptr::addr_of_mut!(array_root) as usize,
        descriptor: &crate::POINTER_ROOT_DESCRIPTOR as *const _ as usize,
    };
    // SAFETY: array storage is zeroed and the entry remains live until popped.
    unsafe { scatto_rt_roots_push(&mut array_entry, 1) };
    for (position, index) in indexes.into_iter().enumerate() {
        let node = alloc_raw(
            &HTML_NODE_DESCRIPTOR as *const ObjectDescriptor as usize,
            HTML_NODE_SIZE,
        );
        // SAFETY: the node was allocated with 16 bytes, and the rooted array
        // has a zeroed pointer slot at this checked array index.
        unsafe {
            ptr::write_unaligned(node as *mut usize, document_root);
            ptr::write_unaligned((node + 8) as *mut u32, index);
            ptr::write_unaligned((node + 12) as *mut u32, 0);
            ptr::write_unaligned(
                (array_root + data_offset + position * stride) as *mut usize,
                node,
            );
        }
    }
    write_html_result(output, Some(array_root), None);
    scatto_rt_roots_pop();
    scatto_rt_roots_pop();
}

static HTML_NODE_DESCRIPTOR: ObjectDescriptor = ObjectDescriptor {
    magic: OBJECT_DESCRIPTOR_MAGIC,
    version: OBJECT_DESCRIPTOR_VERSION,
    kind: OBJECT_KIND_HTML_NODE,
    align: 8,
    payload_align: 8,
    root_blob: 0,
    root_offset: 0,
    reserved: 0,
};

pub(crate) fn is_html_node_descriptor(descriptor: &ObjectDescriptor) -> bool {
    std::ptr::eq(descriptor, &HTML_NODE_DESCRIPTOR)
}

#[unsafe(no_mangle)]
/// Extracts and allocates an element's descendant text.
///
/// # Safety
/// `node` must be a live, rooted HTML node and `output` writable result storage.
pub unsafe extern "C" fn scatto_rt_html_text(node: *const u8, output: *mut u8) {
    let output = checked_output(output, HTML_RESULT_SIZE);
    if node.is_null() {
        runtime_failure("scatto runtime: missing HTML node\n");
    }
    let (document, index) = html_node(node as usize);
    let text = match with_document(document, |view| {
        if !view.contains_element(index) {
            runtime_failure("scatto runtime: HTML node index is invalid\n");
        }
        view.text(index)
    }) {
        Ok(text) => text,
        Err(error) => {
            write_html_result(output, None, Some(error));
            return;
        }
    };
    let value = alloc_text(OBJECT_KIND_STRING, text.as_bytes());
    write_html_result(output, Some(value), None);
}

#[unsafe(no_mangle)]
/// Reads an optional element attribute and copies it into a managed String.
///
/// # Safety
/// `node` must be a live, rooted HTML node, `name` a live rooted String, and
/// `output` writable storage for 16-byte `Option<String>`.
pub unsafe extern "C" fn scatto_rt_html_attribute(
    node: *const u8,
    name: *const u8,
    output: *mut u8,
) {
    let output = checked_output(output, HTML_OPTION_RESULT_SIZE);
    if node.is_null() || name.is_null() {
        runtime_failure("scatto runtime: missing HTML attribute argument\n");
    }
    let (document, index) = html_node(node as usize);
    let name = validate_text_object(name as usize, OBJECT_KIND_STRING);
    let name = str::from_utf8(name)
        .unwrap_or_else(|_| runtime_failure("scatto runtime: corrupted HTML attribute name\n"));
    let attribute = with_document(document, |view| {
        if !view.contains_element(index) {
            runtime_failure("scatto runtime: HTML node index is invalid\n");
        }
        view.attribute(index, name).map(str::to_owned)
    });
    let value = attribute.map(|value| alloc_text(OBJECT_KIND_STRING, value.as_bytes()));
    write_html_option(output, value);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run_fatal_child(test: &str) -> std::process::Output {
        let executable = std::env::current_exe().expect("test executable path");
        std::process::Command::new(executable)
            .args(["--exact", test, "--ignored", "--nocapture"])
            .output()
            .expect("fatal child process")
    }

    #[test]
    fn html_kind_tags_are_stable() {
        assert_eq!(OBJECT_KIND_HTML_DOCUMENT, 6);
        assert_eq!(OBJECT_KIND_HTML_NODE, 7);
        assert_eq!(
            error_parts(HtmlError::InvalidSelector { offset: 5 }),
            (4, Some(5))
        );
    }

    #[test]
    fn html_node_rejects_same_kind_descriptor_with_different_identity() {
        let output = run_fatal_child(
            "html::tests::html_node_same_kind_descriptor_with_different_identity_child",
        );
        assert_eq!(output.status.code(), Some(crate::RUNTIME_FAILURE_EXIT_CODE));
        assert!(
            String::from_utf8_lossy(&output.stderr)
                .contains("scatto runtime: HTML node descriptor mismatch")
        );
    }

    #[test]
    #[ignore = "spawned by the HTML node descriptor identity regression test"]
    fn html_node_same_kind_descriptor_with_different_identity_child() {
        let _guard = crate::tests::test_lock();
        crate::scatto_rt_gc_stress(0);
        let descriptor = ObjectDescriptor {
            magic: OBJECT_DESCRIPTOR_MAGIC,
            version: OBJECT_DESCRIPTOR_VERSION,
            kind: OBJECT_KIND_HTML_NODE,
            align: 8,
            payload_align: 8,
            root_blob: 0,
            root_offset: 0,
            reserved: 0,
        };
        let payload = alloc_raw(
            &descriptor as *const ObjectDescriptor as usize,
            HTML_NODE_SIZE,
        );
        // SAFETY: `payload` is the writable 16-byte allocation just created
        // with an eight-byte aligned descriptor; these three fields fit it.
        unsafe {
            ptr::write_unaligned(payload as *mut usize, 0);
            ptr::write_unaligned((payload + 8) as *mut u32, 0);
            ptr::write_unaligned((payload + 12) as *mut u32, 0);
        }
        let _ = html_node(payload);
    }
}
