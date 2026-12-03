//! Runtime bridge for the optional, separately linked SQLite adapter.
//!
//! The filesystem checks here are policy checks, not an OS sandbox. A path can
//! still be swapped between preflight and SQLite opening; `NOFOLLOW` protects
//! the final database path, while sidecar checks remain susceptible to TOCTOU.
//! Even read-only WAL connections may create `-wal`/`-shm` sidecars, so every
//! open requires directory roots in both the read and write policies.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::ptr;
use std::slice;
use std::str;
use std::sync::Mutex;

use scatto_abi::sqlite as abi;

use crate::{
    GC_MAX_ALLOCATION, OBJECT_KIND_BYTES, OBJECT_KIND_STRING, ObjectDescriptor, RootEntry,
    alloc_text, array_header, configured_read_roots, configured_write_roots, object_header,
    validate_text_object, worker,
};

const DB_ERROR_DENIED: u64 = 0;
const DB_ERROR_NOT_FOUND: u64 = 1;
const DB_ERROR_INVALID_PATH: u64 = 2;
const DB_ERROR_LIMIT: u64 = 3;
const DB_ERROR_SQLITE: u64 = 4;
const DB_ERROR_TYPE_MISMATCH: u64 = 5;
const DB_ERROR_INVALID_UTF8: u64 = 6;
const DB_ERROR_INVALID_HANDLE: u64 = 7;
const DB_ERROR_CLOSED: u64 = 8;
const BUSY_TIMEOUT_MS: u64 = 5_000;
const SQL_VALUE_HEADER_SIZE: usize = abi::SQLITE_VALUE_RECORD_HEADER_SIZE;
// Bytes and String payload allocations have an additional usize length prefix;
// SqlValue adds its own wire header inside that managed payload.
const SQLITE_VALUE_MAX_PAYLOAD: usize =
    GC_MAX_ALLOCATION - std::mem::size_of::<usize>() - SQL_VALUE_HEADER_SIZE;

#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SqliteResultWords {
    /// `1` for Ok, `0` for Err. Constructors and `is_null` use `1`.
    pub tag: u64,
    /// On Ok, the return value's scalar/pointer bits; on Err, a `DbError` tag.
    pub payload: u64,
}

/// Internal output shape for `Result<Option<T>, DbError>` SQL codecs. The
/// optional payload is inline: `[result_tag, option_tag, value_bits]`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct SqliteOptionalResultWords {
    result_tag: u64,
    option_tag: u64,
    value_bits: u64,
}

#[repr(C)]
struct AdapterHandle(u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ConnectionOwnership {
    Task(i64),
    Closing,
}

#[derive(Default)]
struct ConnectionOwnershipRegistry {
    owners: BTreeMap<u64, ConnectionOwnership>,
}

impl ConnectionOwnershipRegistry {
    fn register(&mut self, handle: u64, owner: i64) -> bool {
        if handle == 0 || owner <= 0 {
            return false;
        }
        if self.owners.contains_key(&handle) {
            return false;
        }
        self.owners.insert(handle, ConnectionOwnership::Task(owner));
        true
    }

    fn ownership(&self, handle: u64) -> Option<ConnectionOwnership> {
        self.owners.get(&handle).copied()
    }

    fn access_allowed(&self, handle: u64, current_task: Option<i64>) -> bool {
        match self.ownership(handle) {
            Some(ConnectionOwnership::Task(owner)) => current_task == Some(owner),
            Some(ConnectionOwnership::Closing) => false,
            None => current_task.is_none(),
        }
    }

    fn claim_close(&mut self, handle: u64, owner: i64) -> bool {
        let Some(ownership) = self.owners.get_mut(&handle) else {
            return false;
        };
        if *ownership != ConnectionOwnership::Task(owner) {
            return false;
        }
        *ownership = ConnectionOwnership::Closing;
        true
    }

    fn claim_task_cleanup(&mut self, handle: u64) -> bool {
        let Some(ownership) = self.owners.get_mut(&handle) else {
            return false;
        };
        if !matches!(ownership, ConnectionOwnership::Task(_)) {
            return false;
        }
        *ownership = ConnectionOwnership::Closing;
        true
    }

    fn unregister_unclaimed(&mut self, handle: u64, owner: i64) {
        if self.ownership(handle) == Some(ConnectionOwnership::Task(owner)) {
            self.owners.remove(&handle);
        }
    }

    fn finish_close(&mut self, handle: u64) {
        if self.ownership(handle) == Some(ConnectionOwnership::Closing) {
            self.owners.remove(&handle);
        }
    }
}

static CONNECTION_OWNERS: Mutex<ConnectionOwnershipRegistry> =
    Mutex::new(ConnectionOwnershipRegistry {
        owners: BTreeMap::new(),
    });

fn with_connection_owners<T>(operation: impl FnOnce(&mut ConnectionOwnershipRegistry) -> T) -> T {
    let mut owners = CONNECTION_OWNERS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    operation(&mut owners)
}

fn connection_access_allowed(handle: u64) -> bool {
    let current_task = worker::current_task();
    with_connection_owners(|owners| owners.access_allowed(handle, current_task))
}

fn register_task_connection(owner: i64, handle: u64) -> bool {
    if !with_connection_owners(|owners| owners.register(handle, owner)) {
        return false;
    }
    if crate::task::register_sqlite_connection(owner, handle, cleanup_owned_connection) {
        true
    } else {
        with_connection_owners(|owners| owners.unregister_unclaimed(handle, owner));
        false
    }
}

fn close_adapter_connection(handle: u64) -> u32 {
    let _native = worker::NativeBoundary::enter();
    // SAFETY: this opaque generation-checked handle is copied from the SQLite
    // adapter and is never dereferenced by the runtime.
    unsafe { scatto_sqlite_adapter_close(AdapterHandle(handle)) }
}

pub(crate) fn cleanup_owned_connection(handle: u64) {
    let claimed = with_connection_owners(|owners| owners.claim_task_cleanup(handle));
    if !claimed {
        return;
    }
    let status = close_adapter_connection(handle);
    if status != abi::SQLITE_STATUS_OK {
        crate::runtime_failure("scatto runtime: failed to close task-owned SQLite connection\n");
    }
    with_connection_owners(|owners| owners.finish_close(handle));
}

#[cfg(test)]
mod connection_ownership_tests {
    use super::{ConnectionOwnership, ConnectionOwnershipRegistry};

    #[test]
    fn task_owned_connection_is_exclusive_and_cleanup_is_claimed_once() {
        let mut registry = ConnectionOwnershipRegistry::default();
        assert!(registry.register(19, 7));
        assert!(!registry.register(19, 7));
        assert!(registry.access_allowed(19, Some(7)));
        assert!(!registry.access_allowed(19, Some(8)));
        assert!(!registry.access_allowed(19, None));

        assert!(registry.claim_task_cleanup(19));
        assert!(!registry.claim_task_cleanup(19));
        assert!(!registry.access_allowed(19, Some(7)));
        registry.finish_close(19);
        assert!(registry.access_allowed(19, None));
        assert!(!registry.access_allowed(19, Some(8)));
    }

    #[test]
    fn explicit_close_requires_the_owner_and_excludes_task_cleanup() {
        let mut registry = ConnectionOwnershipRegistry::default();
        assert!(registry.register(23, 11));
        assert!(!registry.claim_close(23, 12));
        assert_eq!(registry.ownership(23), Some(ConnectionOwnership::Task(11)));

        assert!(registry.claim_close(23, 11));
        assert!(!registry.claim_task_cleanup(23));
        assert!(!registry.access_allowed(23, Some(11)));
        registry.finish_close(23);
        assert_eq!(registry.ownership(23), None);
    }
}

unsafe extern "C" {
    fn scatto_sqlite_adapter_abi() -> u64;
    fn scatto_sqlite_adapter_open(
        path: *const u8,
        path_len: usize,
        mode: u32,
        busy_timeout_ms: u64,
        output: *mut AdapterHandle,
    ) -> u32;
    fn scatto_sqlite_adapter_close(handle: AdapterHandle) -> u32;
    fn scatto_sqlite_adapter_prepare(
        handle: AdapterHandle,
        sql: *const u8,
        sql_len: usize,
        output: *mut abi::SqliteStatementHandle,
    ) -> u32;
    fn scatto_sqlite_adapter_statement_close(handle: abi::SqliteStatementHandle) -> u32;
    fn scatto_sqlite_adapter_statement_execute(
        handle: abi::SqliteStatementHandle,
        parameters: *const u8,
        parameters_len: usize,
        changes_out: *mut u64,
    ) -> u32;
    fn scatto_sqlite_adapter_statement_query(
        handle: abi::SqliteStatementHandle,
        parameters: *const u8,
        parameters_len: usize,
        buffer_out: *mut *mut u8,
        length_out: *mut usize,
    ) -> u32;
    fn scatto_sqlite_adapter_statement_query_int2(
        handle: abi::SqliteStatementHandle,
        first: i64,
        second: i64,
        value_out: *mut i64,
    ) -> u32;
    fn scatto_sqlite_adapter_transaction_begin(
        handle: abi::SqliteHandle,
        output: *mut abi::SqliteTransactionHandle,
    ) -> u32;
    fn scatto_sqlite_adapter_transaction_commit(handle: abi::SqliteTransactionHandle) -> u32;
    fn scatto_sqlite_adapter_transaction_rollback(handle: abi::SqliteTransactionHandle) -> u32;
    fn scatto_sqlite_adapter_execute(
        handle: AdapterHandle,
        sql: *const u8,
        sql_len: usize,
        parameters: *const u8,
        parameters_len: usize,
        changes_out: *mut u64,
    ) -> u32;
    fn scatto_sqlite_adapter_query(
        handle: AdapterHandle,
        sql: *const u8,
        sql_len: usize,
        parameters: *const u8,
        parameters_len: usize,
        buffer_out: *mut *mut u8,
        length_out: *mut usize,
    ) -> u32;
    fn scatto_sqlite_adapter_query_int(
        handle: AdapterHandle,
        sql: *const u8,
        sql_len: usize,
        parameters: *const u8,
        parameters_len: usize,
        value_out: *mut i64,
    ) -> u32;
    fn scatto_sqlite_adapter_query_int2(
        handle: AdapterHandle,
        sql: *const u8,
        sql_len: usize,
        first: i64,
        second: i64,
        value_out: *mut i64,
    ) -> u32;
    fn scatto_sqlite_adapter_free_buffer(buffer: *mut u8, length: usize);
}

/// Dispatches typed `std.sqlite` builtins. All machine words are passed by
/// value in `args`; managed String and Array values are GC-rooted by the caller.
/// `array_descriptor` is Array<SqlValue> for query and row-validation calls.
/// `rows_descriptor` is Array<Array<SqlValue>> for query calls and
/// Array<SqlKind> for row-validation calls. `output` receives two
/// native-endian u64s matching the compiler's internal Result ABI.
///
/// # Safety
///
/// For nonzero `argc`, `args` must point to `argc` readable u64 words. The
/// descriptors must be valid array descriptors for their documented types.
/// `output` must point to two writable u64 words, or three writable words for
/// the five `VALUE_AS_OPTIONAL_*` operations. Managed pointers in `args` must
/// remain live for the duration of this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn scatto_rt_sqlite_call(
    op: i32,
    args: *const u64,
    argc: usize,
    array_descriptor: *const ObjectDescriptor,
    rows_descriptor: *const ObjectDescriptor,
    output: *mut SqliteResultWords,
) -> i32 {
    if output.is_null() || (argc > 0 && args.is_null()) {
        return 1;
    }
    let adapter_abi = unsafe { scatto_sqlite_adapter_abi() };
    if !adapter_abi_matches(adapter_abi) {
        if is_optional_value_operation(op) {
            // SAFETY: the generated caller reserves three writable words for
            // every optional-value codec operation.
            unsafe { write_optional_result(output.cast(), optional_err(DB_ERROR_SQLITE)) };
        } else {
            // SAFETY: output is the ordinary two-word dispatcher result slot.
            unsafe { write_result(output, err(DB_ERROR_SQLITE)) };
        }
        return 0;
    }
    // SAFETY: validated non-null and caller guarantees `argc` readable words.
    let args = if argc == 0 {
        &[]
    } else {
        unsafe { slice::from_raw_parts(args, argc) }
    };
    if is_optional_value_operation(op) {
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            dispatch_optional_value(op, args)
        }))
        .unwrap_or_else(|_| optional_err(DB_ERROR_SQLITE));
        // SAFETY: the generated caller reserves three writable words for
        // optional-value codec results; all data is copied scalar bits.
        unsafe { write_optional_result(output.cast(), result) };
    } else {
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            dispatch(op, args, array_descriptor, rows_descriptor)
        }))
        .unwrap_or_else(|_| err(DB_ERROR_SQLITE));
        // SAFETY: output is the ordinary two-word dispatcher result slot.
        unsafe { write_result(output, result) };
    }
    0
}

fn is_optional_value_operation(op: i32) -> bool {
    matches!(
        op,
        abi::SQLITE_OP_VALUE_AS_OPTIONAL_INT
            | abi::SQLITE_OP_VALUE_AS_OPTIONAL_FLOAT
            | abi::SQLITE_OP_VALUE_AS_OPTIONAL_TEXT
            | abi::SQLITE_OP_VALUE_AS_OPTIONAL_BLOB
            | abi::SQLITE_OP_VALUE_AS_OPTIONAL_BOOL
    )
}

fn dispatch_optional_value(op: i32, args: &[u64]) -> SqliteOptionalResultWords {
    let (tag, text_kind) = match op {
        abi::SQLITE_OP_VALUE_AS_OPTIONAL_INT => (abi::SQLITE_VALUE_INT, None),
        abi::SQLITE_OP_VALUE_AS_OPTIONAL_FLOAT => (abi::SQLITE_VALUE_FLOAT, None),
        abi::SQLITE_OP_VALUE_AS_OPTIONAL_TEXT => (abi::SQLITE_VALUE_TEXT, Some(OBJECT_KIND_STRING)),
        abi::SQLITE_OP_VALUE_AS_OPTIONAL_BLOB => (abi::SQLITE_VALUE_BLOB, Some(OBJECT_KIND_BYTES)),
        abi::SQLITE_OP_VALUE_AS_OPTIONAL_BOOL => (abi::SQLITE_VALUE_BOOL, None),
        _ => return optional_err(DB_ERROR_TYPE_MISMATCH),
    };
    if args.len() != 1 {
        return optional_err(DB_ERROR_TYPE_MISMATCH);
    }
    let Ok((actual_tag, _)) = value_record(args[0]) else {
        return optional_err(DB_ERROR_TYPE_MISMATCH);
    };
    if actual_tag == abi::SQLITE_VALUE_NULL {
        return optional_none();
    }
    if actual_tag != tag {
        return optional_err(DB_ERROR_TYPE_MISMATCH);
    }
    let decoded = if let Some(output_kind) = text_kind {
        as_text(args, tag, output_kind)
    } else {
        as_scalar(args, tag, DB_ERROR_TYPE_MISMATCH)
    };
    optional_from_result(decoded)
}

fn adapter_abi_matches(version: u64) -> bool {
    version == abi::SQLITE_ADAPTER_ABI_VERSION
}

fn dispatch(
    op: i32,
    args: &[u64],
    array_descriptor: *const ObjectDescriptor,
    rows_descriptor: *const ObjectDescriptor,
) -> SqliteResultWords {
    match op {
        abi::SQLITE_OP_OPEN_READ_ONLY => open(args, false),
        abi::SQLITE_OP_OPEN_READ_WRITE => open(args, true),
        abi::SQLITE_OP_QUERY => query(args, array_descriptor, rows_descriptor),
        abi::SQLITE_OP_QUERY_INT => query_int(args),
        abi::SQLITE_OP_QUERY_INT2 => query_int2(args),
        abi::SQLITE_OP_PREPARE => prepare(args),
        abi::SQLITE_OP_TRANSACTION_BEGIN => transaction_begin(args),
        abi::SQLITE_OP_TRANSACTION_COMMIT => transaction_commit(args),
        abi::SQLITE_OP_TRANSACTION_ROLLBACK => transaction_rollback(args),
        abi::SQLITE_OP_STATEMENT_QUERY => statement_query(args, array_descriptor, rows_descriptor),
        abi::SQLITE_OP_STATEMENT_QUERY_INT2 => statement_query_int2(args),
        abi::SQLITE_OP_STATEMENT_EXECUTE => statement_execute(args, array_descriptor),
        abi::SQLITE_OP_STATEMENT_CLOSE => statement_close(args),
        abi::SQLITE_OP_KIND_NULL => kind_value(args, abi::SQLITE_VALUE_NULL),
        abi::SQLITE_OP_KIND_INT => kind_value(args, abi::SQLITE_VALUE_INT),
        abi::SQLITE_OP_KIND_FLOAT => kind_value(args, abi::SQLITE_VALUE_FLOAT),
        abi::SQLITE_OP_KIND_TEXT => kind_value(args, abi::SQLITE_VALUE_TEXT),
        abi::SQLITE_OP_KIND_BLOB => kind_value(args, abi::SQLITE_VALUE_BLOB),
        abi::SQLITE_OP_KIND_BOOL => kind_value(args, abi::SQLITE_VALUE_BOOL),
        abi::SQLITE_OP_KIND_NULLABLE => nullable_kind(args),
        abi::SQLITE_OP_VALIDATE_ROW => validate_row(args, array_descriptor, rows_descriptor),
        abi::SQLITE_OP_EXECUTE => execute(args),
        abi::SQLITE_OP_CLOSE => close(args),
        abi::SQLITE_OP_VALUE_NULL => make_value(args, abi::SQLITE_VALUE_NULL, &[]),
        abi::SQLITE_OP_VALUE_INT => make_scalar_value(args, abi::SQLITE_VALUE_INT, true),
        abi::SQLITE_OP_VALUE_FLOAT => make_scalar_value(args, abi::SQLITE_VALUE_FLOAT, true),
        abi::SQLITE_OP_VALUE_TEXT => {
            make_text_value(args, abi::SQLITE_VALUE_TEXT, OBJECT_KIND_STRING)
        }
        abi::SQLITE_OP_VALUE_BLOB => {
            make_text_value(args, abi::SQLITE_VALUE_BLOB, OBJECT_KIND_BYTES)
        }
        abi::SQLITE_OP_VALUE_BOOL => make_scalar_value(args, abi::SQLITE_VALUE_BOOL, false),
        abi::SQLITE_OP_VALUE_AS_INT => {
            as_scalar(args, abi::SQLITE_VALUE_INT, DB_ERROR_TYPE_MISMATCH)
        }
        abi::SQLITE_OP_VALUE_AS_FLOAT => {
            as_scalar(args, abi::SQLITE_VALUE_FLOAT, DB_ERROR_TYPE_MISMATCH)
        }
        abi::SQLITE_OP_VALUE_AS_TEXT => as_text(args, abi::SQLITE_VALUE_TEXT, OBJECT_KIND_STRING),
        abi::SQLITE_OP_VALUE_AS_BLOB => as_text(args, abi::SQLITE_VALUE_BLOB, OBJECT_KIND_BYTES),
        abi::SQLITE_OP_VALUE_AS_BOOL => {
            as_scalar(args, abi::SQLITE_VALUE_BOOL, DB_ERROR_TYPE_MISMATCH)
        }
        abi::SQLITE_OP_VALUE_IS_NULL => is_null(args),
        _ => err(DB_ERROR_TYPE_MISMATCH),
    }
}

fn open(args: &[u64], read_write: bool) -> SqliteResultWords {
    let Some(&path_pointer) = args.first() else {
        return err(DB_ERROR_TYPE_MISMATCH);
    };
    if args.len() != 1 || path_pointer == 0 {
        return err(DB_ERROR_INVALID_PATH);
    }
    let path_bytes = validate_text_object(path_pointer as usize, OBJECT_KIND_STRING);
    let Ok(path_text) = str::from_utf8(path_bytes) else {
        return err(DB_ERROR_INVALID_UTF8);
    };
    if path_text.as_bytes().contains(&0) || path_text.len() > abi::SQLITE_MAX_PATH_BYTES {
        return err(DB_ERROR_INVALID_PATH);
    }
    let path = {
        let _native = worker::NativeBoundary::enter();
        match resolve_database_path(path_text, read_write) {
            Ok(path) => path,
            Err(error) => return err(error),
        }
    };
    let Some(path_text) = path.to_str() else {
        return err(DB_ERROR_INVALID_UTF8);
    };
    let mut handle = AdapterHandle(0);
    let mode = if read_write {
        abi::SQLITE_OPEN_CREATE
    } else {
        abi::SQLITE_OPEN_READ_ONLY
    };
    let status = {
        let _native = worker::NativeBoundary::enter();
        // SAFETY: canonicalized path bytes remain alive; output is writable.
        unsafe {
            scatto_sqlite_adapter_open(
                path_text.as_bytes().as_ptr(),
                path_text.len(),
                mode,
                BUSY_TIMEOUT_MS,
                &mut handle,
            )
        }
    };
    if status != abi::SQLITE_STATUS_OK {
        return status_result(status, handle.0);
    }
    if let Some(owner) = worker::current_task()
        && !register_task_connection(owner, handle.0)
    {
        let close_status = close_adapter_connection(handle.0);
        if close_status != abi::SQLITE_STATUS_OK {
            crate::runtime_failure(
                "scatto runtime: failed to close unregistered SQLite connection\n",
            );
        }
        return err(DB_ERROR_CLOSED);
    }
    status_result(status, handle.0)
}

fn resolve_database_path(path: &str, read_write: bool) -> Result<PathBuf, u64> {
    let requested = Path::new(path);
    if requested.as_os_str().is_empty() || path == ":memory:" || path.starts_with("file:") {
        return Err(DB_ERROR_INVALID_PATH);
    }
    let absolute = if requested.is_absolute() {
        requested.to_path_buf()
    } else {
        std::env::current_dir()
            .map_err(|_| DB_ERROR_INVALID_PATH)?
            .join(requested)
    };
    let name = absolute
        .file_name()
        .filter(|name| *name != "." && *name != "..")
        .ok_or(DB_ERROR_INVALID_PATH)?;
    let parent = absolute
        .parent()
        .ok_or(DB_ERROR_INVALID_PATH)?
        .canonicalize()
        .map_err(|error| match error.kind() {
            io::ErrorKind::NotFound => DB_ERROR_NOT_FOUND,
            io::ErrorKind::PermissionDenied => DB_ERROR_DENIED,
            _ => DB_ERROR_INVALID_PATH,
        })?;
    if !parent.is_dir() {
        return Err(DB_ERROR_INVALID_PATH);
    }
    let read_roots = configured_read_roots().map_err(|_| DB_ERROR_DENIED)?;
    if !read_roots
        .iter()
        .any(|root| root.is_dir() && parent.starts_with(root))
    {
        return Err(DB_ERROR_DENIED);
    }
    let write_roots = configured_write_roots().map_err(|_| DB_ERROR_DENIED)?;
    if !write_roots
        .iter()
        .any(|root| root.is_dir() && parent.starts_with(root))
    {
        return Err(DB_ERROR_DENIED);
    }
    let database = parent.join(name);
    match fs::symlink_metadata(&database) {
        Ok(metadata) if metadata.file_type().is_symlink() => return Err(DB_ERROR_DENIED),
        Ok(metadata) if !metadata.is_file() => return Err(DB_ERROR_INVALID_PATH),
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound && read_write => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Err(DB_ERROR_NOT_FOUND),
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
            return Err(DB_ERROR_DENIED);
        }
        Err(_) => return Err(DB_ERROR_INVALID_PATH),
    }
    for suffix in ["-journal", "-wal", "-shm"] {
        let mut sidecar_name = name.to_os_string();
        sidecar_name.push(suffix);
        match fs::symlink_metadata(parent.join(sidecar_name)) {
            Ok(metadata) if metadata.file_type().is_symlink() => return Err(DB_ERROR_DENIED),
            Ok(metadata) if !metadata.is_file() => return Err(DB_ERROR_INVALID_PATH),
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
                return Err(DB_ERROR_DENIED);
            }
            Err(_) => return Err(DB_ERROR_INVALID_PATH),
        }
    }
    Ok(database)
}

fn execute(args: &[u64]) -> SqliteResultWords {
    if args.len() != 3 || args[0] == 0 || args[1] == 0 || args[2] == 0 {
        return err(DB_ERROR_TYPE_MISMATCH);
    }
    if !connection_access_allowed(args[0]) {
        return err(DB_ERROR_CLOSED);
    }
    let handle = AdapterHandle(args[0]);
    let sql = validate_text_object(args[1] as usize, OBJECT_KIND_STRING);
    let Ok(sql) = str::from_utf8(sql) else {
        return err(DB_ERROR_INVALID_UTF8);
    };
    if sql.is_empty() || sql.len() > abi::SQLITE_MAX_SQL_BYTES {
        return err(DB_ERROR_LIMIT);
    }
    let parameters = match encode_parameters(args[2] as usize) {
        Ok(parameters) => parameters,
        Err(error) => return err(error),
    };
    let mut changes = 0_u64;
    let status = {
        let _native = worker::NativeBoundary::enter();
        // SAFETY: SQL and parameter buffers remain alive through this call.
        unsafe {
            scatto_sqlite_adapter_execute(
                handle,
                sql.as_ptr(),
                sql.len(),
                parameters.as_ptr(),
                parameters.len(),
                &mut changes,
            )
        }
    };
    status_result(status, changes)
}

fn query(
    args: &[u64],
    array_descriptor: *const ObjectDescriptor,
    rows_descriptor: *const ObjectDescriptor,
) -> SqliteResultWords {
    if args.len() != 3 || args.contains(&0) {
        return err(DB_ERROR_TYPE_MISMATCH);
    }
    if array_descriptor.is_null() || rows_descriptor.is_null() {
        return err(DB_ERROR_TYPE_MISMATCH);
    }
    if !connection_access_allowed(args[0]) {
        return err(DB_ERROR_CLOSED);
    }
    let handle = AdapterHandle(args[0]);
    let sql = validate_text_object(args[1] as usize, OBJECT_KIND_STRING);
    let Ok(sql) = str::from_utf8(sql) else {
        return err(DB_ERROR_INVALID_UTF8);
    };
    if sql.is_empty() || sql.len() > abi::SQLITE_MAX_SQL_BYTES {
        return err(DB_ERROR_LIMIT);
    }
    let parameters = match encode_parameters(args[2] as usize) {
        Ok(parameters) => parameters,
        Err(error) => return err(error),
    };
    let mut buffer = ptr::null_mut();
    let mut length = 0_usize;
    let status = {
        let _native = worker::NativeBoundary::enter();
        // SAFETY: arguments and output slots satisfy the adapter C contract.
        unsafe {
            scatto_sqlite_adapter_query(
                handle,
                sql.as_ptr(),
                sql.len(),
                parameters.as_ptr(),
                parameters.len(),
                &mut buffer,
                &mut length,
            )
        }
    };
    if status != abi::SQLITE_STATUS_OK {
        return err(error_from_adapter_status(status));
    }
    let owned = QueryBuffer {
        pointer: buffer,
        length,
    };
    if owned.pointer.is_null() || owned.length == 0 || owned.length > abi::SQLITE_MAX_TRANSFER_BYTES
    {
        return err(DB_ERROR_LIMIT);
    }
    // SAFETY: this exact adapter-owned buffer is valid until `owned` drops.
    let bytes = unsafe { slice::from_raw_parts(owned.pointer, owned.length) };
    match materialize_query(bytes, array_descriptor, rows_descriptor) {
        Ok(rows) => ok(rows as u64),
        Err(error) => err(error),
    }
}

fn prepare(args: &[u64]) -> SqliteResultWords {
    if args.len() != 2 || args.contains(&0) {
        return err(DB_ERROR_TYPE_MISMATCH);
    }
    if !connection_access_allowed(args[0]) {
        return err(DB_ERROR_CLOSED);
    }
    let sql = validate_text_object(args[1] as usize, OBJECT_KIND_STRING);
    let Ok(sql) = str::from_utf8(sql) else {
        return err(DB_ERROR_INVALID_UTF8);
    };
    if sql.is_empty() || sql.len() > abi::SQLITE_MAX_SQL_BYTES {
        return err(DB_ERROR_LIMIT);
    }
    let mut statement = abi::SqliteStatementHandle::default();
    let status = {
        let _native = worker::NativeBoundary::enter();
        // SAFETY: the managed SQL remains rooted through the call and the
        // adapter copies it before returning. `statement` is writable output.
        unsafe {
            scatto_sqlite_adapter_prepare(
                AdapterHandle(args[0]),
                sql.as_ptr(),
                sql.len(),
                &mut statement,
            )
        }
    };
    status_result(status, statement.0)
}

fn transaction_begin(args: &[u64]) -> SqliteResultWords {
    if args.len() != 1 || args[0] == 0 {
        return err(DB_ERROR_TYPE_MISMATCH);
    }
    if !connection_access_allowed(args[0]) {
        return err(DB_ERROR_CLOSED);
    }
    let mut transaction = abi::SqliteTransactionHandle::default();
    let status = {
        let _native = worker::NativeBoundary::enter();
        // SAFETY: the connection is an opaque adapter handle and the output
        // slot is writable for this synchronous adapter call.
        unsafe {
            scatto_sqlite_adapter_transaction_begin(abi::SqliteHandle(args[0]), &mut transaction)
        }
    };
    status_result(status, transaction.0)
}

fn transaction_commit(args: &[u64]) -> SqliteResultWords {
    transaction_finish(args, scatto_sqlite_adapter_transaction_commit)
}

fn transaction_rollback(args: &[u64]) -> SqliteResultWords {
    transaction_finish(args, scatto_sqlite_adapter_transaction_rollback)
}

fn transaction_finish(
    args: &[u64],
    finish: unsafe extern "C" fn(abi::SqliteTransactionHandle) -> u32,
) -> SqliteResultWords {
    if args.len() != 1 || args[0] == 0 {
        return err(DB_ERROR_TYPE_MISMATCH);
    }
    let status = {
        let _native = worker::NativeBoundary::enter();
        // SAFETY: the token is a scalar copied value; the adapter validates
        // its generation before accessing transaction state.
        unsafe { finish(abi::SqliteTransactionHandle(args[0])) }
    };
    status_result(status, 0)
}

fn statement_query(
    args: &[u64],
    array_descriptor: *const ObjectDescriptor,
    rows_descriptor: *const ObjectDescriptor,
) -> SqliteResultWords {
    if args.len() != 2 || args.contains(&0) {
        return err(DB_ERROR_TYPE_MISMATCH);
    }
    if array_descriptor.is_null() || rows_descriptor.is_null() {
        return err(DB_ERROR_TYPE_MISMATCH);
    }
    let parameters = match encode_parameters(args[1] as usize) {
        Ok(parameters) => parameters,
        Err(error) => return err(error),
    };
    let mut buffer = ptr::null_mut();
    let mut length = 0_usize;
    let status = {
        let _native = worker::NativeBoundary::enter();
        // SAFETY: encoded parameters remain live for the complete adapter call
        // and both output slots are writable.
        unsafe {
            scatto_sqlite_adapter_statement_query(
                abi::SqliteStatementHandle(args[0]),
                parameters.as_ptr(),
                parameters.len(),
                &mut buffer,
                &mut length,
            )
        }
    };
    if status != abi::SQLITE_STATUS_OK {
        return err(error_from_adapter_status(status));
    }
    let owned = QueryBuffer {
        pointer: buffer,
        length,
    };
    if owned.pointer.is_null() || owned.length == 0 || owned.length > abi::SQLITE_MAX_TRANSFER_BYTES
    {
        return err(DB_ERROR_LIMIT);
    }
    // SAFETY: this exact adapter-owned buffer is valid until `owned` drops.
    let bytes = unsafe { slice::from_raw_parts(owned.pointer, owned.length) };
    match materialize_query(bytes, array_descriptor, rows_descriptor) {
        Ok(rows) => ok(rows as u64),
        Err(error) => err(error),
    }
}

fn statement_query_int2(args: &[u64]) -> SqliteResultWords {
    if args.len() != 3 || args[0] == 0 {
        return err(DB_ERROR_TYPE_MISMATCH);
    }
    let mut value = 0_i64;
    let status = {
        let _native = worker::NativeBoundary::enter();
        // SAFETY: arguments are copied scalar words and output is local; the
        // adapter validates the statement generation and parent connection.
        unsafe {
            scatto_sqlite_adapter_statement_query_int2(
                abi::SqliteStatementHandle(args[0]),
                args[1] as i64,
                args[2] as i64,
                &mut value,
            )
        }
    };
    status_result(status, value as u64)
}

fn statement_execute(args: &[u64], array_descriptor: *const ObjectDescriptor) -> SqliteResultWords {
    if args.len() != 2 || args.contains(&0) || array_descriptor.is_null() {
        return err(DB_ERROR_TYPE_MISMATCH);
    }
    let parameters = match encode_parameters(args[1] as usize) {
        Ok(parameters) => parameters,
        Err(error) => return err(error),
    };
    let mut changes = 0_u64;
    let status = {
        let _native = worker::NativeBoundary::enter();
        // SAFETY: encoded parameters remain live for the complete adapter call
        // and `changes` is writable output.
        unsafe {
            scatto_sqlite_adapter_statement_execute(
                abi::SqliteStatementHandle(args[0]),
                parameters.as_ptr(),
                parameters.len(),
                &mut changes,
            )
        }
    };
    status_result(status, changes)
}

fn statement_close(args: &[u64]) -> SqliteResultWords {
    if args.len() != 1 || args[0] == 0 {
        return err(DB_ERROR_INVALID_HANDLE);
    }
    let status = {
        let _native = worker::NativeBoundary::enter();
        // SAFETY: this is an opaque token value and is never dereferenced.
        unsafe { scatto_sqlite_adapter_statement_close(abi::SqliteStatementHandle(args[0])) }
    };
    status_result(status, 0)
}

fn query_int(args: &[u64]) -> SqliteResultWords {
    if args.len() != 3 || args.contains(&0) {
        return err(DB_ERROR_TYPE_MISMATCH);
    }
    if !connection_access_allowed(args[0]) {
        return err(DB_ERROR_CLOSED);
    }
    let handle = AdapterHandle(args[0]);
    let sql = validate_text_object(args[1] as usize, OBJECT_KIND_STRING);
    let Ok(sql) = str::from_utf8(sql) else {
        return err(DB_ERROR_INVALID_UTF8);
    };
    if sql.is_empty() || sql.len() > abi::SQLITE_MAX_SQL_BYTES {
        return err(DB_ERROR_LIMIT);
    }
    let parameters = match encode_parameters(args[2] as usize) {
        Ok(parameters) => parameters,
        Err(error) => return err(error),
    };
    let mut value = 0_i64;
    let status = {
        let _native = worker::NativeBoundary::enter();
        // SAFETY: the managed inputs remain rooted by the caller; encoded
        // parameters and output slot stay live for the complete adapter call.
        unsafe {
            scatto_sqlite_adapter_query_int(
                handle,
                sql.as_ptr(),
                sql.len(),
                parameters.as_ptr(),
                parameters.len(),
                &mut value,
            )
        }
    };
    status_result(status, value as u64)
}

fn query_int2(args: &[u64]) -> SqliteResultWords {
    if args.len() != 4 || args[0] == 0 || args[1] == 0 {
        return err(DB_ERROR_TYPE_MISMATCH);
    }
    if !connection_access_allowed(args[0]) {
        return err(DB_ERROR_CLOSED);
    }
    let handle = AdapterHandle(args[0]);
    let sql = validate_text_object(args[1] as usize, OBJECT_KIND_STRING);
    let Ok(sql) = str::from_utf8(sql) else {
        return err(DB_ERROR_INVALID_UTF8);
    };
    if sql.is_empty() || sql.len() > abi::SQLITE_MAX_SQL_BYTES {
        return err(DB_ERROR_LIMIT);
    }
    let mut value = 0_i64;
    let status = {
        let _native = worker::NativeBoundary::enter();
        // SAFETY: the managed SQL remains rooted by the caller and output is local.
        unsafe {
            scatto_sqlite_adapter_query_int2(
                handle,
                sql.as_ptr(),
                sql.len(),
                args[2] as i64,
                args[3] as i64,
                &mut value,
            )
        }
    };
    status_result(status, value as u64)
}

struct QueryBuffer {
    pointer: *mut u8,
    length: usize,
}

impl Drop for QueryBuffer {
    fn drop(&mut self) {
        if !self.pointer.is_null() {
            // SAFETY: pointer and exact length came from adapter query success.
            unsafe { scatto_sqlite_adapter_free_buffer(self.pointer, self.length) };
        }
    }
}

fn materialize_query(
    bytes: &[u8],
    array_descriptor: *const ObjectDescriptor,
    rows_descriptor: *const ObjectDescriptor,
) -> Result<usize, u64> {
    if bytes.len() < abi::SQLITE_QUERY_RESULT_HEADER_SIZE {
        return Err(DB_ERROR_SQLITE);
    }
    // SAFETY: the fixed-size header was bounded above.
    let columns = u32::from_le_bytes(bytes[0..4].try_into().map_err(|_| DB_ERROR_SQLITE)?) as usize;
    let rows = u32::from_le_bytes(bytes[4..8].try_into().map_err(|_| DB_ERROR_SQLITE)?) as usize;
    if columns > abi::SQLITE_MAX_COLUMNS || rows > abi::SQLITE_MAX_ROWS {
        return Err(DB_ERROR_LIMIT);
    }
    let cells = rows.checked_mul(columns).ok_or(DB_ERROR_LIMIT)?;
    let estimated_allocation = bytes
        .len()
        .checked_add(cells.checked_mul(64).ok_or(DB_ERROR_LIMIT)?)
        .and_then(|size| size.checked_add(rows.checked_mul(16)?))
        .ok_or(DB_ERROR_LIMIT)?;
    if estimated_allocation > crate::GC_MAX_ALLOCATION {
        return Err(DB_ERROR_LIMIT);
    }
    let mut cursor = abi::SQLITE_QUERY_RESULT_HEADER_SIZE;
    for _ in 0..columns {
        let name_length = read_u32(bytes, &mut cursor).ok_or(DB_ERROR_SQLITE)? as usize;
        let name = take(bytes, &mut cursor, name_length).ok_or(DB_ERROR_SQLITE)?;
        if str::from_utf8(name).is_err() {
            return Err(DB_ERROR_INVALID_UTF8);
        }
    }
    let rows_descriptor = unsafe { &*rows_descriptor };
    let array_descriptor = unsafe { &*array_descriptor };
    let mut result = crate::allocate_array(rows_descriptor, 0);
    let _result_root = root_pointer(&mut result);
    for _ in 0..rows {
        let mut row = crate::allocate_array(array_descriptor, 0);
        let _row_root = root_pointer(&mut row);
        for _ in 0..columns {
            let record_start = cursor;
            let tag = read_u32(bytes, &mut cursor).ok_or(DB_ERROR_SQLITE)?;
            let length = read_u32(bytes, &mut cursor).ok_or(DB_ERROR_SQLITE)? as usize;
            let payload = take(bytes, &mut cursor, length).ok_or(DB_ERROR_SQLITE)?;
            validate_value_record(tag, payload)?;
            let record = bytes.get(record_start..cursor).ok_or(DB_ERROR_SQLITE)?;
            let mut value = alloc_text(OBJECT_KIND_BYTES, record);
            let _value_root = root_pointer(&mut value);
            // SAFETY: descriptors came from the generated program; row and
            // value roots keep all managed inputs live across this allocation.
            row = unsafe {
                crate::scatto_rt_array_push(
                    row as *const u8,
                    array_descriptor,
                    (&mut value as *mut usize).cast(),
                ) as usize
            };
        }
        // SAFETY: the array descriptor and row pointer are validated above.
        result = unsafe {
            crate::scatto_rt_array_push(
                result as *const u8,
                rows_descriptor,
                (&mut row as *mut usize).cast(),
            ) as usize
        };
    }
    if cursor != bytes.len() {
        return Err(DB_ERROR_SQLITE);
    }
    Ok(result)
}

fn root_pointer(value: &mut usize) -> RootGuard {
    let mut entry = Box::new(RootEntry {
        address: value as *mut usize as usize,
        descriptor: &crate::POINTER_ROOT_DESCRIPTOR as *const crate::PointerRootDescriptor as usize,
    });
    // SAFETY: the boxed entry remains at a stable address until guard drop;
    // its address points at a live pointer slot updated across GC allocations.
    unsafe { crate::scatto_rt_roots_push(entry.as_mut(), 1) };
    RootGuard { _entry: entry }
}

struct RootGuard {
    _entry: Box<RootEntry>,
}

impl Drop for RootGuard {
    fn drop(&mut self) {
        crate::scatto_rt_roots_pop();
    }
}

fn validate_value_record(tag: u32, payload: &[u8]) -> Result<(), u64> {
    if payload.len() > SQLITE_VALUE_MAX_PAYLOAD {
        return Err(DB_ERROR_LIMIT);
    }
    match tag {
        abi::SQLITE_VALUE_NULL if payload.is_empty() => Ok(()),
        abi::SQLITE_VALUE_INT | abi::SQLITE_VALUE_FLOAT if payload.len() == 8 => Ok(()),
        abi::SQLITE_VALUE_TEXT if str::from_utf8(payload).is_ok() => Ok(()),
        abi::SQLITE_VALUE_BLOB => Ok(()),
        abi::SQLITE_VALUE_BOOL if payload.len() == 1 && payload[0] <= 1 => Ok(()),
        abi::SQLITE_VALUE_NULL
        | abi::SQLITE_VALUE_INT
        | abi::SQLITE_VALUE_FLOAT
        | abi::SQLITE_VALUE_TEXT
        | abi::SQLITE_VALUE_BOOL => Err(DB_ERROR_TYPE_MISMATCH),
        _ => Err(DB_ERROR_TYPE_MISMATCH),
    }
}

fn encode_parameters(array: usize) -> Result<Vec<u8>, u64> {
    if array == 0 {
        return Err(DB_ERROR_TYPE_MISMATCH);
    }
    let descriptor = object_header(array).1.descriptor as *const ObjectDescriptor;
    let (header, _, element_size, stride) = array_header(array, unsafe { &*descriptor });
    if element_size != std::mem::size_of::<usize>() || header.length > abi::SQLITE_MAX_PARAMETERS {
        return Err(DB_ERROR_LIMIT);
    }
    let mut output = Vec::new();
    for index in 0..header.length {
        let offset = index.checked_mul(stride).ok_or(DB_ERROR_LIMIT)?;
        let element = array
            .checked_add(array_data_offset(unsafe { &*descriptor }))
            .and_then(|base| base.checked_add(offset))
            .ok_or(DB_ERROR_LIMIT)?;
        // SAFETY: array_header validated the object extent, element layout and
        // index bounds; SqlValue elements are one managed pointer each.
        let value = unsafe { ptr::read_unaligned(element as *const usize) };
        if value == 0 {
            return Err(DB_ERROR_TYPE_MISMATCH);
        }
        let record = validate_text_object(value, OBJECT_KIND_BYTES);
        let mut cursor = 0;
        let tag = read_u32(record, &mut cursor).ok_or(DB_ERROR_TYPE_MISMATCH)?;
        let length = read_u32(record, &mut cursor).ok_or(DB_ERROR_TYPE_MISMATCH)? as usize;
        let payload = take(record, &mut cursor, length).ok_or(DB_ERROR_TYPE_MISMATCH)?;
        if cursor != record.len() {
            return Err(DB_ERROR_TYPE_MISMATCH);
        }
        validate_value_record(tag, payload)?;
        let new_len = output
            .len()
            .checked_add(record.len())
            .ok_or(DB_ERROR_LIMIT)?;
        if new_len > abi::SQLITE_MAX_TRANSFER_BYTES {
            return Err(DB_ERROR_LIMIT);
        }
        output.extend_from_slice(record);
    }
    Ok(output)
}

fn array_data_offset(descriptor: &ObjectDescriptor) -> usize {
    crate::array_layout(descriptor).0
}

fn close(args: &[u64]) -> SqliteResultWords {
    if args.len() != 1 || args[0] == 0 {
        return err(DB_ERROR_INVALID_HANDLE);
    }
    let handle = args[0];
    let ownership = with_connection_owners(|owners| owners.ownership(handle));
    let status = match ownership {
        Some(ConnectionOwnership::Task(owner)) => {
            if worker::current_task() != Some(owner)
                || !crate::task::take_sqlite_connection(owner, handle)
                || !with_connection_owners(|owners| owners.claim_close(handle, owner))
            {
                return err(DB_ERROR_CLOSED);
            }
            let status = close_adapter_connection(handle);
            with_connection_owners(|owners| owners.finish_close(handle));
            status
        }
        Some(ConnectionOwnership::Closing) => return err(DB_ERROR_CLOSED),
        None => {
            if worker::current_task().is_some() {
                return err(DB_ERROR_CLOSED);
            }
            close_adapter_connection(handle)
        }
    };
    status_result(status, 0)
}

fn make_value(args: &[u64], tag: u32, payload: &[u8]) -> SqliteResultWords {
    if !args.is_empty() {
        return err(DB_ERROR_TYPE_MISMATCH);
    }
    encode_value(tag, payload)
}

fn make_scalar_value(args: &[u64], tag: u32, eight_bytes: bool) -> SqliteResultWords {
    if args.len() != 1 {
        return err(DB_ERROR_TYPE_MISMATCH);
    }
    let word = args[0];
    if tag == abi::SQLITE_VALUE_BOOL && word > 1 {
        return err(DB_ERROR_TYPE_MISMATCH);
    }
    let payload = if eight_bytes {
        word.to_le_bytes().to_vec()
    } else {
        vec![u8::from(word != 0)]
    };
    encode_value(tag, &payload)
}

fn make_text_value(args: &[u64], tag: u32, kind: u16) -> SqliteResultWords {
    if args.len() != 1 || args[0] == 0 {
        return err(DB_ERROR_TYPE_MISMATCH);
    }
    let payload = validate_text_object(args[0] as usize, kind);
    if payload.len() > SQLITE_VALUE_MAX_PAYLOAD {
        return err(DB_ERROR_LIMIT);
    }
    if tag == abi::SQLITE_VALUE_TEXT && str::from_utf8(payload).is_err() {
        return err(DB_ERROR_INVALID_UTF8);
    }
    encode_value(tag, payload)
}

fn encode_value(tag: u32, payload: &[u8]) -> SqliteResultWords {
    if payload.len() > SQLITE_VALUE_MAX_PAYLOAD {
        return err(DB_ERROR_LIMIT);
    }
    let Ok(length) = u32::try_from(payload.len()) else {
        return err(DB_ERROR_LIMIT);
    };
    let mut value = Vec::with_capacity(SQL_VALUE_HEADER_SIZE + payload.len());
    value.extend_from_slice(&tag.to_le_bytes());
    value.extend_from_slice(&length.to_le_bytes());
    value.extend_from_slice(payload);
    ok(alloc_text(OBJECT_KIND_BYTES, &value) as u64)
}

fn value_record(pointer: u64) -> Result<(u32, &'static [u8]), u64> {
    if pointer == 0 {
        return Err(DB_ERROR_TYPE_MISMATCH);
    }
    let record = validate_text_object(pointer as usize, OBJECT_KIND_BYTES);
    let mut cursor = 0;
    let tag = read_u32(record, &mut cursor).ok_or(DB_ERROR_TYPE_MISMATCH)?;
    let length = read_u32(record, &mut cursor).ok_or(DB_ERROR_TYPE_MISMATCH)? as usize;
    let payload = take(record, &mut cursor, length).ok_or(DB_ERROR_TYPE_MISMATCH)?;
    if cursor != record.len() {
        return Err(DB_ERROR_TYPE_MISMATCH);
    }
    validate_value_record(tag, payload)?;
    Ok((tag, payload))
}

fn as_scalar(args: &[u64], expected_tag: u32, failure: u64) -> SqliteResultWords {
    if args.len() != 1 {
        return err(DB_ERROR_TYPE_MISMATCH);
    }
    let Ok((tag, payload)) = value_record(args[0]) else {
        return err(failure);
    };
    if tag != expected_tag {
        return err(failure);
    }
    let bits = if expected_tag == abi::SQLITE_VALUE_BOOL {
        u64::from(payload[0])
    } else {
        u64::from_le_bytes(payload.try_into().map_err(|_| failure).unwrap_or([0; 8]))
    };
    ok(bits)
}

fn as_text(args: &[u64], expected_tag: u32, output_kind: u16) -> SqliteResultWords {
    if args.len() != 1 {
        return err(DB_ERROR_TYPE_MISMATCH);
    }
    let Ok((tag, payload)) = value_record(args[0]) else {
        return err(DB_ERROR_TYPE_MISMATCH);
    };
    if tag != expected_tag {
        return err(DB_ERROR_TYPE_MISMATCH);
    }
    if output_kind == OBJECT_KIND_STRING && str::from_utf8(payload).is_err() {
        return err(DB_ERROR_INVALID_UTF8);
    }
    ok(alloc_text(output_kind, payload) as u64)
}

fn is_null(args: &[u64]) -> SqliteResultWords {
    if args.len() != 1 {
        return err(DB_ERROR_TYPE_MISMATCH);
    }
    let is_null = value_record(args[0]).is_ok_and(|(tag, _)| tag == abi::SQLITE_VALUE_NULL);
    ok(u64::from(is_null))
}

fn kind_value(args: &[u64], kind: u32) -> SqliteResultWords {
    if !args.is_empty() {
        return err(DB_ERROR_TYPE_MISMATCH);
    }
    ok(u64::from(kind))
}

fn nullable_kind(args: &[u64]) -> SqliteResultWords {
    if args.len() != 1 {
        return err(DB_ERROR_TYPE_MISMATCH);
    }
    let kind = args[0];
    let allowed_bits = abi::SQLITE_KIND_NULLABLE_FLAG | 0xff;
    if kind & !allowed_bits != 0 {
        return err(DB_ERROR_TYPE_MISMATCH);
    }
    let base_kind = kind & 0xff;
    if base_kind > u64::from(abi::SQLITE_VALUE_BOOL) {
        return err(DB_ERROR_TYPE_MISMATCH);
    }
    if base_kind == u64::from(abi::SQLITE_VALUE_NULL) {
        return ok(base_kind);
    }
    ok(kind | abi::SQLITE_KIND_NULLABLE_FLAG)
}

fn validate_row(
    args: &[u64],
    row_descriptor: *const ObjectDescriptor,
    schema_descriptor: *const ObjectDescriptor,
) -> SqliteResultWords {
    if args.len() != 2 || args.contains(&0) {
        return err(DB_ERROR_TYPE_MISMATCH);
    }
    if row_descriptor.is_null() || schema_descriptor.is_null() {
        return err(DB_ERROR_TYPE_MISMATCH);
    }

    let row_descriptor = unsafe { &*row_descriptor };
    let schema_descriptor = unsafe { &*schema_descriptor };
    let (row_header, row_data_offset, row_element_size, row_stride) =
        array_header(args[0] as usize, row_descriptor);
    let (schema_header, schema_data_offset, schema_element_size, schema_stride) =
        array_header(args[1] as usize, schema_descriptor);
    if row_header.length > abi::SQLITE_MAX_COLUMNS || schema_header.length > abi::SQLITE_MAX_COLUMNS
    {
        return err(DB_ERROR_LIMIT);
    }
    if row_header.length != schema_header.length
        || row_element_size != std::mem::size_of::<usize>()
        || schema_element_size != std::mem::size_of::<u64>()
    {
        return err(DB_ERROR_TYPE_MISMATCH);
    }

    for index in 0..row_header.length {
        let Some(row_offset) = (args[0] as usize)
            .checked_add(row_data_offset)
            .and_then(|base| {
                index
                    .checked_mul(row_stride)
                    .and_then(|offset| base.checked_add(offset))
            })
        else {
            return err(DB_ERROR_LIMIT);
        };
        let Some(schema_offset) =
            (args[1] as usize)
                .checked_add(schema_data_offset)
                .and_then(|base| {
                    index
                        .checked_mul(schema_stride)
                        .and_then(|offset| base.checked_add(offset))
                })
        else {
            return err(DB_ERROR_LIMIT);
        };
        // SAFETY: `array_header` validated each object extent and element
        // layout; indices are bounded by the validated array lengths.
        let (row_value, kind) = unsafe {
            (
                ptr::read_unaligned(row_offset as *const usize),
                ptr::read_unaligned(schema_offset as *const u64),
            )
        };
        let allowed_bits = abi::SQLITE_KIND_NULLABLE_FLAG | 0xff;
        if row_value == 0 || kind & !allowed_bits != 0 {
            return err(DB_ERROR_TYPE_MISMATCH);
        }
        let nullable = kind & abi::SQLITE_KIND_NULLABLE_FLAG != 0;
        let expected_kind = kind & 0xff;
        if expected_kind > u64::from(abi::SQLITE_VALUE_BOOL) {
            return err(DB_ERROR_TYPE_MISMATCH);
        }
        let Ok((actual_kind, _)) = value_record(row_value as u64) else {
            return err(DB_ERROR_TYPE_MISMATCH);
        };
        let expected_matches = expected_kind == u64::from(actual_kind);
        let nullable_null_matches = nullable && actual_kind == abi::SQLITE_VALUE_NULL;
        if !expected_matches && !nullable_null_matches {
            return err(DB_ERROR_TYPE_MISMATCH);
        }
    }
    ok(0)
}

fn status_result(status: u32, payload: u64) -> SqliteResultWords {
    if status == abi::SQLITE_STATUS_OK {
        ok(payload)
    } else {
        err(error_from_adapter_status(status))
    }
}

fn error_from_adapter_status(status: u32) -> u64 {
    match status {
        abi::SQLITE_STATUS_INVALID_HANDLE => DB_ERROR_INVALID_HANDLE,
        abi::SQLITE_STATUS_CLOSED => DB_ERROR_CLOSED,
        abi::SQLITE_STATUS_LIMIT => DB_ERROR_LIMIT,
        abi::SQLITE_STATUS_TYPE => DB_ERROR_TYPE_MISMATCH,
        abi::SQLITE_STATUS_NOT_FOUND => DB_ERROR_NOT_FOUND,
        abi::SQLITE_STATUS_INVALID_UTF8 => DB_ERROR_INVALID_UTF8,
        abi::SQLITE_STATUS_INVALID_ARGUMENT => DB_ERROR_INVALID_PATH,
        _ => DB_ERROR_SQLITE,
    }
}

fn ok(payload: u64) -> SqliteResultWords {
    SqliteResultWords { tag: 1, payload }
}

fn err(payload: u64) -> SqliteResultWords {
    SqliteResultWords { tag: 0, payload }
}

fn optional_none() -> SqliteOptionalResultWords {
    SqliteOptionalResultWords {
        result_tag: 1,
        option_tag: 0,
        value_bits: 0,
    }
}

fn optional_some(value_bits: u64) -> SqliteOptionalResultWords {
    SqliteOptionalResultWords {
        result_tag: 1,
        option_tag: 1,
        value_bits,
    }
}

fn optional_err(error_tag: u64) -> SqliteOptionalResultWords {
    SqliteOptionalResultWords {
        result_tag: 0,
        option_tag: error_tag,
        value_bits: 0,
    }
}

fn optional_from_result(result: SqliteResultWords) -> SqliteOptionalResultWords {
    if result.tag == 0 {
        optional_err(result.payload)
    } else {
        optional_some(result.payload)
    }
}

unsafe fn write_result(output: *mut SqliteResultWords, result: SqliteResultWords) {
    // SAFETY: caller provides two writable u64 words; write is unaligned-safe.
    unsafe { ptr::write_unaligned(output, result) };
}

unsafe fn write_optional_result(
    output: *mut SqliteOptionalResultWords,
    result: SqliteOptionalResultWords,
) {
    // SAFETY: caller provides three writable u64 words; write is unaligned-safe.
    unsafe { ptr::write_unaligned(output, result) };
}

fn read_u32(bytes: &[u8], cursor: &mut usize) -> Option<u32> {
    let end = cursor.checked_add(4)?;
    let value = u32::from_le_bytes(bytes.get(*cursor..end)?.try_into().ok()?);
    *cursor = end;
    Some(value)
}

fn take<'a>(bytes: &'a [u8], cursor: &mut usize, length: usize) -> Option<&'a [u8]> {
    let end = cursor.checked_add(length)?;
    let value = bytes.get(*cursor..end)?;
    *cursor = end;
    Some(value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::OBJECT_KIND_ARRAY;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn nullable_sql_kind_descriptor_is_closed_and_idempotent() {
        let nullable_int = nullable_kind(&[u64::from(abi::SQLITE_VALUE_INT)]);
        assert_eq!(
            nullable_int,
            ok(abi::SQLITE_KIND_NULLABLE_FLAG | u64::from(abi::SQLITE_VALUE_INT))
        );
        assert_eq!(nullable_kind(&[nullable_int.payload]), nullable_int);
        assert_eq!(
            nullable_kind(&[u64::from(abi::SQLITE_VALUE_NULL)]),
            ok(u64::from(abi::SQLITE_VALUE_NULL))
        );
        assert_eq!(nullable_kind(&[]), err(DB_ERROR_TYPE_MISMATCH));
        assert_eq!(
            nullable_kind(&[u64::from(abi::SQLITE_VALUE_BOOL) + 1]),
            err(DB_ERROR_TYPE_MISMATCH)
        );
        assert_eq!(nullable_kind(&[1 << 9]), err(DB_ERROR_TYPE_MISMATCH));
    }

    #[test]
    fn optional_sqlite_result_words_match_nested_result_option_layout() {
        assert_eq!(std::mem::size_of::<SqliteOptionalResultWords>(), 24);
        assert_eq!(std::mem::align_of::<SqliteOptionalResultWords>(), 8);
        assert_eq!(
            optional_none(),
            SqliteOptionalResultWords {
                result_tag: 1,
                option_tag: 0,
                value_bits: 0,
            }
        );
        assert_eq!(
            optional_some(42),
            SqliteOptionalResultWords {
                result_tag: 1,
                option_tag: 1,
                value_bits: 42,
            }
        );
        assert_eq!(
            optional_from_result(err(DB_ERROR_TYPE_MISMATCH)),
            SqliteOptionalResultWords {
                result_tag: 0,
                option_tag: DB_ERROR_TYPE_MISMATCH,
                value_bits: 0,
            }
        );
    }

    #[repr(C)]
    struct RootDescriptor {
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

    #[repr(C, align(8))]
    struct ArrayBlob {
        array: RootDescriptor,
        child: RootDescriptor,
    }

    fn array_fixture() -> (Box<ArrayBlob>, ObjectDescriptor) {
        let blob = ArrayBlob {
            array: RootDescriptor {
                magic: crate::ROOT_DESCRIPTOR_MAGIC,
                version: crate::ROOT_DESCRIPTOR_VERSION,
                kind: crate::ROOT_KIND_ARRAY,
                size: 8,
                align: 8,
                tag_offset: 0,
                field_count: 1,
                fields_offset: crate::ROOT_HEADER_SIZE as u32,
                variant_count: 0,
                variants_offset: 0,
                blob_size: (crate::ROOT_HEADER_SIZE * 2) as u32,
                reserved: [0; 8],
            },
            child: RootDescriptor {
                magic: crate::ROOT_DESCRIPTOR_MAGIC,
                version: crate::ROOT_DESCRIPTOR_VERSION,
                kind: crate::ROOT_KIND_POINTER,
                size: 8,
                align: 8,
                tag_offset: 0,
                field_count: 0,
                fields_offset: 0,
                variant_count: 0,
                variants_offset: 0,
                blob_size: (crate::ROOT_HEADER_SIZE * 2) as u32,
                reserved: [0; 8],
            },
        };
        let blob = Box::new(blob);
        let descriptor = ObjectDescriptor {
            magic: crate::OBJECT_DESCRIPTOR_MAGIC,
            version: crate::OBJECT_DESCRIPTOR_VERSION,
            kind: OBJECT_KIND_ARRAY,
            align: 8,
            payload_align: 8,
            root_blob: &*blob as *const ArrayBlob as usize,
            root_offset: 0,
            reserved: 0,
        };
        (blob, descriptor)
    }

    struct TempDirectory(PathBuf);

    impl TempDirectory {
        fn new() -> Self {
            let nonce = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("clock after epoch")
                .as_nanos();
            let path = std::env::temp_dir().join(format!(
                "scatto-runtime-sqlite-{}-{nonce}",
                std::process::id()
            ));
            fs::create_dir_all(&path).expect("create temp directory");
            Self(path)
        }
    }

    impl Drop for TempDirectory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    struct RootsEnv;

    impl RootsEnv {
        fn set(read: &Path, write: Option<&Path>) -> Self {
            unsafe {
                std::env::set_var(crate::FS_READ_ROOT_COUNT_ENV, "1");
                std::env::set_var(format!("{}0", crate::FS_READ_ROOT_ENV_PREFIX), read);
                if let Some(write) = write {
                    std::env::set_var(crate::FS_WRITE_ROOT_COUNT_ENV, "1");
                    std::env::set_var(format!("{}0", crate::FS_WRITE_ROOT_ENV_PREFIX), write);
                } else {
                    std::env::remove_var(crate::FS_WRITE_ROOT_COUNT_ENV);
                    std::env::remove_var(format!("{}0", crate::FS_WRITE_ROOT_ENV_PREFIX));
                }
            }
            Self
        }
    }

    impl Drop for RootsEnv {
        fn drop(&mut self) {
            unsafe {
                std::env::remove_var(crate::FS_READ_ROOT_COUNT_ENV);
                std::env::remove_var(format!("{}0", crate::FS_READ_ROOT_ENV_PREFIX));
                std::env::remove_var(crate::FS_WRITE_ROOT_COUNT_ENV);
                std::env::remove_var(format!("{}0", crate::FS_WRITE_ROOT_ENV_PREFIX));
            }
        }
    }

    #[test]
    fn sqlite_value_wire_round_trips_scalar_payloads() {
        let int = 0x0102_0304_0506_0708_u64;
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&abi::SQLITE_VALUE_INT.to_le_bytes());
        bytes.extend_from_slice(&8_u32.to_le_bytes());
        bytes.extend_from_slice(&int.to_le_bytes());
        let mut cursor = 0;
        assert_eq!(read_u32(&bytes, &mut cursor), Some(abi::SQLITE_VALUE_INT));
        assert_eq!(read_u32(&bytes, &mut cursor), Some(8));
        assert_eq!(
            take(&bytes, &mut cursor, 8),
            Some(int.to_le_bytes().as_slice())
        );
        assert_eq!(cursor, bytes.len());
    }

    #[test]
    fn database_result_words_use_tag_then_payload() {
        assert_eq!(std::mem::size_of::<SqliteResultWords>(), 16);
        assert_eq!(std::mem::align_of::<SqliteResultWords>(), 8);
        assert_eq!(std::mem::offset_of!(SqliteResultWords, payload), 8);
        assert_eq!(
            ok(42),
            SqliteResultWords {
                tag: 1,
                payload: 42
            }
        );
        assert_eq!(
            err(DB_ERROR_DENIED),
            SqliteResultWords {
                tag: 0,
                payload: DB_ERROR_DENIED
            }
        );
    }

    #[test]
    fn adapter_statuses_map_to_closed_db_error_tags() {
        assert_eq!(DB_ERROR_INVALID_HANDLE, 7);
        assert_eq!(DB_ERROR_CLOSED, 8);
        assert_eq!(
            error_from_adapter_status(abi::SQLITE_STATUS_INVALID_HANDLE),
            DB_ERROR_INVALID_HANDLE
        );
        assert_eq!(
            error_from_adapter_status(abi::SQLITE_STATUS_CLOSED),
            DB_ERROR_CLOSED
        );
        assert_eq!(
            error_from_adapter_status(abi::SQLITE_STATUS_LIMIT),
            DB_ERROR_LIMIT
        );
        assert_eq!(
            error_from_adapter_status(abi::SQLITE_STATUS_TYPE),
            DB_ERROR_TYPE_MISMATCH
        );
        assert_eq!(
            error_from_adapter_status(abi::SQLITE_STATUS_NOT_FOUND),
            DB_ERROR_NOT_FOUND
        );
        assert_eq!(
            error_from_adapter_status(abi::SQLITE_STATUS_INVALID_UTF8),
            DB_ERROR_INVALID_UTF8
        );
        assert_eq!(
            error_from_adapter_status(abi::SQLITE_STATUS_SQLITE),
            DB_ERROR_SQLITE
        );
    }

    #[test]
    fn adapter_abi_mismatch_fails_closed() {
        assert!(adapter_abi_matches(abi::SQLITE_ADAPTER_ABI_VERSION));
        assert!(!adapter_abi_matches(abi::SQLITE_ADAPTER_ABI_VERSION - 1));
        assert!(!adapter_abi_matches(abi::SQLITE_ADAPTER_ABI_VERSION + 1));
    }

    #[test]
    fn sqlite_paths_require_directory_roots_and_reject_symlink_sidecars() {
        let _lock = crate::tests::test_lock();
        let directory = TempDirectory::new();
        let database = directory.0.join("sample.sqlite");
        fs::write(&database, b"sqlite fixture").expect("write fixture");
        let read_only_roots = RootsEnv::set(&directory.0, None);
        assert_eq!(
            resolve_database_path(database.to_str().unwrap(), false),
            Err(DB_ERROR_DENIED)
        );
        drop(read_only_roots);
        let _roots = RootsEnv::set(&directory.0, Some(&directory.0));
        let canonical_database = database
            .parent()
            .unwrap()
            .canonicalize()
            .unwrap()
            .join(database.file_name().unwrap());

        assert_eq!(
            resolve_database_path(database.to_str().unwrap(), false),
            Ok(canonical_database.clone())
        );
        assert_eq!(
            resolve_database_path(database.to_str().unwrap(), true),
            Ok(canonical_database)
        );

        #[cfg(unix)]
        {
            let outside = directory.0.join("outside");
            fs::write(&outside, b"outside").expect("write sidecar target");
            let sidecar = directory.0.join("sample.sqlite-wal");
            std::os::unix::fs::symlink(&outside, &sidecar).expect("create symlink sidecar");
            assert_eq!(
                resolve_database_path(database.to_str().unwrap(), false),
                Err(DB_ERROR_DENIED)
            );
        }
    }

    #[test]
    fn sqlite_create_requires_both_read_and_write_directory_roots() {
        let _lock = crate::tests::test_lock();
        let directory = TempDirectory::new();
        let missing = directory.0.join("new.sqlite");
        let read_only_roots = RootsEnv::set(&directory.0, None);

        assert_eq!(
            resolve_database_path(missing.to_str().unwrap(), true),
            Err(DB_ERROR_DENIED)
        );

        drop(read_only_roots);
        let _roots = RootsEnv::set(&directory.0, Some(&directory.0));
        let canonical_path = missing
            .parent()
            .unwrap()
            .canonicalize()
            .unwrap()
            .join(missing.file_name().unwrap());
        assert_eq!(
            resolve_database_path(missing.to_str().unwrap(), true),
            Ok(canonical_path)
        );
    }

    #[test]
    fn query_materialization_keeps_nested_arrays_and_values_alive_under_gc_stress() {
        let _lock = crate::tests::test_lock();
        crate::scatto_rt_gc_collect();
        crate::scatto_rt_gc_stress(1);

        let (array_blob, array_descriptor) = array_fixture();
        let (rows_blob, rows_descriptor) = array_fixture();
        let mut wire = Vec::new();
        wire.extend_from_slice(&1_u32.to_le_bytes());
        wire.extend_from_slice(&96_u32.to_le_bytes());
        wire.extend_from_slice(&4_u32.to_le_bytes());
        wire.extend_from_slice(b"name");
        for value in 0..96_u64 {
            wire.extend_from_slice(&abi::SQLITE_VALUE_INT.to_le_bytes());
            wire.extend_from_slice(&8_u32.to_le_bytes());
            wire.extend_from_slice(&value.to_le_bytes());
        }

        let mut rows = materialize_query(&wire, &array_descriptor, &rows_descriptor)
            .expect("materialize typed query rows");
        let _rows_root = root_pointer(&mut rows);
        crate::scatto_rt_gc_collect();

        // SAFETY: descriptors and managed array are valid; indexes are in range.
        assert_eq!(unsafe { crate::scatto_rt_array_len(rows as *const u8) }, 96);
        let row_slot = unsafe { crate::scatto_rt_array_get(rows as *const u8, 95) };
        let row = unsafe { ptr::read_unaligned(row_slot.cast::<usize>()) };
        assert_eq!(unsafe { crate::scatto_rt_array_len(row as *const u8) }, 1);
        let value_slot = unsafe { crate::scatto_rt_array_get(row as *const u8, 0) };
        let value = unsafe { ptr::read_unaligned(value_slot.cast::<usize>()) };
        let (tag, payload) = value_record(value as u64).expect("valid copied SQL value");
        assert_eq!(tag, abi::SQLITE_VALUE_INT);
        assert_eq!(u64::from_le_bytes(payload.try_into().unwrap()), 95);

        drop(_rows_root);
        crate::scatto_rt_gc_collect();
        crate::scatto_rt_gc_stress(0);
        let _ = (array_blob, rows_blob);
    }
}
