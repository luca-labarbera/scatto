//! Bounded, parameterized SQLite operations for the future Scatto adapter ABI.
//!
//! This crate deliberately exposes a Rust API only. It does not define the
//! Scatto C ABI, runtime resource table, or manifest path-policy integration.

use std::fmt;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::slice;
use std::str;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use rusqlite::hooks::{AuthAction, AuthContext, Authorization};
use rusqlite::types::{Value as SqliteValue, ValueRef};
use rusqlite::{Connection as SqliteConnection, OpenFlags, Transaction as SqliteTransaction};

pub const MAX_SQL_BYTES: usize = 1024 * 1024;
pub const MAX_PARAMETERS: usize = 256;
pub const MAX_ROWS: usize = 10_000;
pub const MAX_COLUMNS: usize = 256;
pub const MAX_CELL_BYTES: usize = 64 * 1024 * 1024;
pub const MAX_TRANSFER_BYTES: usize = 64 * 1024 * 1024;
pub const MAX_BUSY_TIMEOUT: Duration = Duration::from_secs(30);
/// Maximum number of tracked connection slots, including retired slots.
pub const MAX_CONNECTIONS: usize = 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenMode {
    ReadOnly,
    ReadWrite,
    Create,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Null,
    Int(i64),
    Float(f64),
    Text(String),
    Blob(Vec<u8>),
    Bool(bool),
}

#[derive(Debug, Clone, PartialEq)]
pub struct QueryResult {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<Value>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorKind {
    InvalidLimit,
    InvalidHandle,
    HandleLimit,
    Sqlite,
    TypeMismatch,
    InvalidUtf8,
    ResultLimit,
}

#[derive(Debug)]
pub struct Error {
    kind: ErrorKind,
    message: String,
}

impl Error {
    fn new(kind: ErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
        }
    }

    pub fn kind(&self) -> ErrorKind {
        self.kind
    }
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for Error {}

/// Opaque identifier for one live connection in [`ConnectionRegistry`].
///
/// The generation prevents a closed identifier from naming a later
/// connection that reuses the same slot. This is a safe Rust foundation only;
/// it is not the Scatto adapter ABI or a language-level affine value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ConnectionHandle {
    registry: u64,
    slot: u32,
    generation: u32,
}

impl ConnectionHandle {
    fn from_abi(handle: scatto_abi::sqlite::SqliteHandle) -> Self {
        Self {
            registry: handle.registry_id,
            slot: handle.slot,
            generation: handle.generation,
        }
    }

    fn to_abi(self) -> scatto_abi::sqlite::SqliteHandle {
        scatto_abi::sqlite::SqliteHandle {
            registry_id: self.registry,
            slot: self.slot,
            generation: self.generation,
        }
    }
}

#[derive(Default)]
struct ConnectionSlot {
    generation: u32,
    database: Option<Database>,
    retired: bool,
}

/// Bounded registry for opaque, generation-checked SQLite connection handles.
///
/// A future runtime bridge can own this table and translate Scatto's affine
/// resource operations into registry calls. Paths and permissions remain the
/// caller's responsibility before constructing a [`Database`].
pub struct ConnectionRegistry {
    identity: u64,
    slots: Vec<ConnectionSlot>,
    live: usize,
}

static NEXT_REGISTRY_ID: AtomicU64 = AtomicU64::new(1);

impl ConnectionRegistry {
    /// Creates a registry with a process-unique identity.
    pub fn new() -> Result<Self, Error> {
        let identity = NEXT_REGISTRY_ID
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |id| id.checked_add(1))
            .map_err(|_| {
                Error::new(ErrorKind::HandleLimit, "SQLite registry identity exhausted")
            })?;
        Ok(Self {
            identity,
            slots: Vec::new(),
            live: 0,
        })
    }

    /// Registers an already-open database and returns its opaque handle.
    pub fn insert(&mut self, database: Database) -> Result<ConnectionHandle, Error> {
        if self.live >= MAX_CONNECTIONS {
            return Err(Error::new(
                ErrorKind::HandleLimit,
                "SQLite connection limit reached",
            ));
        }

        if let Some((index, slot)) = self
            .slots
            .iter_mut()
            .enumerate()
            .find(|(_, slot)| slot.database.is_none() && !slot.retired)
        {
            let slot_index = u32::try_from(index)
                .map_err(|_| Error::new(ErrorKind::HandleLimit, "SQLite handle slot overflow"))?;
            slot.database = Some(database);
            self.live += 1;
            return Ok(ConnectionHandle {
                registry: self.identity,
                slot: slot_index,
                generation: slot.generation,
            });
        }

        if self.slots.len() >= MAX_CONNECTIONS {
            return Err(Error::new(
                ErrorKind::HandleLimit,
                "SQLite connection slot limit reached",
            ));
        }
        let index = u32::try_from(self.slots.len())
            .map_err(|_| Error::new(ErrorKind::HandleLimit, "SQLite handle slot overflow"))?;
        self.slots.push(ConnectionSlot {
            generation: 1,
            database: Some(database),
            retired: false,
        });
        self.live += 1;
        Ok(ConnectionHandle {
            registry: self.identity,
            slot: index,
            generation: 1,
        })
    }

    /// Closes a connection exactly once; stale and repeated handles are errors.
    pub fn close(&mut self, handle: ConnectionHandle) -> Result<(), Error> {
        let slot = self.slot_mut(handle)?;
        slot.database.take().ok_or_else(invalid_handle)?;
        if slot.generation == u32::MAX {
            slot.retired = true;
        } else {
            slot.generation += 1;
        }
        self.live -= 1;
        Ok(())
    }

    pub fn execute(
        &self,
        handle: ConnectionHandle,
        sql: &str,
        parameters: &[Value],
    ) -> Result<usize, Error> {
        self.database(handle)?.execute(sql, parameters)
    }

    /// Runs a bounded, read-only prepared query through a live handle.
    pub fn query(
        &self,
        handle: ConnectionHandle,
        sql: &str,
        parameters: &[Value],
    ) -> Result<QueryResult, Error> {
        self.database(handle)?.query(sql, parameters)
    }

    /// Runs an adapter-owned transaction through a live handle.
    pub fn transaction<T>(
        &mut self,
        handle: ConnectionHandle,
        operation: impl FnOnce(&mut Transaction<'_>) -> Result<T, Error>,
    ) -> Result<T, Error> {
        self.slot_mut(handle)?
            .database
            .as_mut()
            .ok_or_else(invalid_handle)?
            .transaction(operation)
    }

    /// Returns the number of currently registered connections.
    pub fn live_connections(&self) -> usize {
        self.live
    }

    fn database(&self, handle: ConnectionHandle) -> Result<&Database, Error> {
        let slot = self.slot(handle)?;
        slot.database.as_ref().ok_or_else(invalid_handle)
    }

    fn slot(&self, handle: ConnectionHandle) -> Result<&ConnectionSlot, Error> {
        if handle.registry != self.identity {
            return Err(invalid_handle());
        }
        let slot = self
            .slots
            .get(usize::try_from(handle.slot).map_err(|_| invalid_handle())?)
            .ok_or_else(invalid_handle)?;
        if slot.generation != handle.generation {
            return Err(invalid_handle());
        }
        Ok(slot)
    }

    fn slot_mut(&mut self, handle: ConnectionHandle) -> Result<&mut ConnectionSlot, Error> {
        if handle.registry != self.identity {
            return Err(invalid_handle());
        }
        let slot = self
            .slots
            .get_mut(usize::try_from(handle.slot).map_err(|_| invalid_handle())?)
            .ok_or_else(invalid_handle)?;
        if slot.generation != handle.generation {
            return Err(invalid_handle());
        }
        Ok(slot)
    }
}

fn invalid_handle() -> Error {
    Error::new(ErrorKind::InvalidHandle, "invalid or stale SQLite handle")
}

static FFI_REGISTRY: OnceLock<Mutex<Option<ConnectionRegistry>>> = OnceLock::new();

fn with_ffi_registry<T>(
    operation: impl FnOnce(&mut ConnectionRegistry) -> Result<T, Error>,
) -> Result<T, Error> {
    let registry = FFI_REGISTRY.get_or_init(|| Mutex::new(None));
    let mut guard = registry
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if guard.is_none() {
        *guard = Some(ConnectionRegistry::new()?);
    }
    operation(guard.as_mut().expect("registry initialized"))
}

fn ffi_status(result: Result<(), Error>) -> u32 {
    use scatto_abi::sqlite::*;
    match result {
        Ok(()) => SQLITE_STATUS_OK,
        Err(error) => match error.kind() {
            ErrorKind::InvalidHandle => SQLITE_STATUS_INVALID_HANDLE,
            ErrorKind::InvalidLimit | ErrorKind::HandleLimit | ErrorKind::ResultLimit => {
                SQLITE_STATUS_LIMIT
            }
            ErrorKind::TypeMismatch => SQLITE_STATUS_TYPE,
            ErrorKind::InvalidUtf8 => SQLITE_STATUS_INVALID_UTF8,
            ErrorKind::Sqlite => SQLITE_STATUS_SQLITE,
        },
    }
}

/// Returns the adapter ABI understood by Scatto's optional SQLite bridge.
#[unsafe(no_mangle)]
pub extern "C" fn scatto_sqlite_adapter_abi() -> u64 {
    scatto_abi::sqlite::SQLITE_ADAPTER_ABI_VERSION
}

/// Opens a database and writes its opaque token to `output` on success.
///
/// # Safety
///
/// For nonzero `path_len`, `path` must reference `path_len` readable bytes;
/// `output` must reference one writable [`scatto_abi::sqlite::SqliteHandle`].
/// The function copies and validates the input bytes before opening SQLite.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn scatto_sqlite_adapter_open(
    path: *const u8,
    path_len: usize,
    mode: u32,
    busy_timeout_ms: u64,
    output: *mut scatto_abi::sqlite::SqliteHandle,
) -> u32 {
    use scatto_abi::sqlite::*;
    if output.is_null() || path.is_null() || path_len == 0 || path_len > SQLITE_MAX_PATH_BYTES {
        return SQLITE_STATUS_INVALID_ARGUMENT;
    }
    // SAFETY: required by this function's C ABI contract; the bytes are copied
    // into Rust-owned storage before parsing or calling the database library.
    let path_bytes = unsafe { slice::from_raw_parts(path, path_len) };
    let path = match str::from_utf8(path_bytes) {
        Ok(path) => path.to_owned(),
        Err(_) => return SQLITE_STATUS_INVALID_UTF8,
    };
    let mode = match mode {
        SQLITE_OPEN_READ_ONLY => OpenMode::ReadOnly,
        SQLITE_OPEN_READ_WRITE => OpenMode::ReadWrite,
        SQLITE_OPEN_CREATE => OpenMode::Create,
        _ => return SQLITE_STATUS_INVALID_ARGUMENT,
    };
    if busy_timeout_ms > SQLITE_MAX_BUSY_TIMEOUT_MS {
        return SQLITE_STATUS_LIMIT;
    }

    let result = catch_unwind(AssertUnwindSafe(|| {
        let database = Database::open(path, mode, Duration::from_millis(busy_timeout_ms))?;
        with_ffi_registry(|registry| {
            let handle = registry.insert(database)?;
            // SAFETY: output is non-null and writable by the caller contract.
            unsafe { output.write(handle.to_abi()) };
            Ok(())
        })
    }));
    match result {
        Ok(result) => ffi_status(result),
        Err(_) => SQLITE_STATUS_PANIC,
    }
}

/// Closes an adapter connection. Invalid or repeated tokens fail closed.
#[unsafe(no_mangle)]
pub extern "C" fn scatto_sqlite_adapter_close(handle: scatto_abi::sqlite::SqliteHandle) -> u32 {
    let result = catch_unwind(AssertUnwindSafe(|| {
        with_ffi_registry(|registry| registry.close(ConnectionHandle::from_abi(handle)))
    }));
    match result {
        Ok(result) => ffi_status(result),
        Err(_) => scatto_abi::sqlite::SQLITE_STATUS_PANIC,
    }
}

impl From<rusqlite::Error> for Error {
    fn from(error: rusqlite::Error) -> Self {
        Self::new(ErrorKind::Sqlite, error.to_string())
    }
}

pub struct Database {
    connection: SqliteConnection,
    transaction_control_allowed: Arc<AtomicBool>,
}

impl Database {
    pub fn open(
        path: impl AsRef<Path>,
        mode: OpenMode,
        busy_timeout: Duration,
    ) -> Result<Self, Error> {
        if busy_timeout > MAX_BUSY_TIMEOUT {
            return Err(Error::new(
                ErrorKind::InvalidLimit,
                "SQLite busy timeout exceeds 30000 ms",
            ));
        }

        let flags = match mode {
            OpenMode::ReadOnly => OpenFlags::SQLITE_OPEN_READ_ONLY,
            OpenMode::ReadWrite => OpenFlags::SQLITE_OPEN_READ_WRITE,
            OpenMode::Create => OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE,
        };
        let mut connection = SqliteConnection::open_with_flags(path, flags)?;
        connection.busy_timeout(busy_timeout)?;
        connection.set_db_config(rusqlite::config::DbConfig::SQLITE_DBCONFIG_DEFENSIVE, true)?;
        connection.set_db_config(
            rusqlite::config::DbConfig::SQLITE_DBCONFIG_TRUSTED_SCHEMA,
            false,
        )?;

        let transaction_control_allowed = Arc::new(AtomicBool::new(false));
        let authorizer_transaction_control = Arc::clone(&transaction_control_allowed);
        connection.authorizer(Some(move |context: AuthContext<'_>| {
            authorize_action(
                context.action,
                mode,
                authorizer_transaction_control.load(Ordering::Acquire),
            )
        }))?;

        Ok(Self {
            connection,
            transaction_control_allowed,
        })
    }

    pub fn execute(&self, sql: &str, parameters: &[Value]) -> Result<usize, Error> {
        validate_request(sql, parameters)?;
        let values = bind_values(parameters);
        let changed = self
            .connection
            .prepare(sql)?
            .execute(rusqlite::params_from_iter(values))?;
        Ok(changed)
    }

    pub fn query(&self, sql: &str, parameters: &[Value]) -> Result<QueryResult, Error> {
        validate_request(sql, parameters)?;
        query_on(&self.connection, sql, parameters)
    }

    pub fn transaction<T>(
        &mut self,
        operation: impl FnOnce(&mut Transaction<'_>) -> Result<T, Error>,
    ) -> Result<T, Error> {
        let transaction = {
            let _permit =
                TransactionControlPermit::new(Arc::clone(&self.transaction_control_allowed));
            self.connection.transaction()?
        };
        let mut transaction = Transaction {
            inner: Some(transaction),
            transaction_control_allowed: Arc::clone(&self.transaction_control_allowed),
        };
        match operation(&mut transaction) {
            Ok(value) => {
                let _permit =
                    TransactionControlPermit::new(Arc::clone(&self.transaction_control_allowed));
                transaction.finish_commit()?;
                Ok(value)
            }
            Err(error) => {
                let _permit =
                    TransactionControlPermit::new(Arc::clone(&self.transaction_control_allowed));
                transaction.finish_rollback()?;
                Err(error)
            }
        }
    }
}

/// A transaction controlled by [`Database::transaction`].
///
/// The callback can issue bound SQL, while the adapter owns finalization.
/// The wrapper intentionally has no public `commit` or `rollback` methods.
///
/// ```compile_fail
/// use scatto_sqlite_adapter::Transaction;
///
/// fn close_early(transaction: &mut Transaction<'_>) {
///     transaction.commit();
/// }
/// ```
pub struct Transaction<'connection> {
    inner: Option<SqliteTransaction<'connection>>,
    transaction_control_allowed: Arc<AtomicBool>,
}

impl Transaction<'_> {
    pub fn execute(&mut self, sql: &str, parameters: &[Value]) -> Result<usize, Error> {
        validate_request(sql, parameters)?;
        let values = bind_values(parameters);
        let changed = self
            .active()?
            .prepare(sql)?
            .execute(rusqlite::params_from_iter(values))?;
        Ok(changed)
    }

    pub fn query(&self, sql: &str, parameters: &[Value]) -> Result<QueryResult, Error> {
        validate_request(sql, parameters)?;
        query_on(self.active()?, sql, parameters)
    }

    fn active(&self) -> Result<&SqliteTransaction<'_>, Error> {
        self.inner
            .as_ref()
            .filter(|transaction| !transaction.is_autocommit())
            .ok_or_else(transaction_finished)
    }

    fn finish_commit(&mut self) -> Result<(), Error> {
        self.active()?;
        self.inner
            .take()
            .ok_or_else(transaction_finished)?
            .commit()?;
        Ok(())
    }

    fn finish_rollback(&mut self) -> Result<(), Error> {
        let transaction = self.inner.take().ok_or_else(transaction_finished)?;
        if !transaction.is_autocommit() {
            transaction.rollback()?;
        }
        Ok(())
    }
}

impl Drop for Transaction<'_> {
    fn drop(&mut self) {
        if let Some(transaction) = self.inner.take() {
            let _permit =
                TransactionControlPermit::new(Arc::clone(&self.transaction_control_allowed));
            drop(transaction);
        }
    }
}

struct TransactionControlPermit(Arc<AtomicBool>);

impl TransactionControlPermit {
    fn new(allowed: Arc<AtomicBool>) -> Self {
        allowed.store(true, Ordering::Release);
        Self(allowed)
    }
}

impl Drop for TransactionControlPermit {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

fn authorize_action(
    action: AuthAction<'_>,
    mode: OpenMode,
    transaction_control_allowed: bool,
) -> Authorization {
    use AuthAction as Action;

    let allowed = match action {
        Action::Attach { .. }
        | Action::Detach { .. }
        | Action::Pragma { .. }
        | Action::Savepoint { .. } => false,
        Action::Transaction { .. } => transaction_control_allowed,
        Action::Function { function_name }
            if function_name.eq_ignore_ascii_case("load_extension")
                || function_name.eq_ignore_ascii_case("fts3_tokenizer") =>
        {
            false
        }
        Action::Unknown { .. } => false,
        Action::Read { .. } | Action::Select | Action::Recursive | Action::Function { .. } => true,
        _ => mode != OpenMode::ReadOnly,
    };

    if allowed {
        Authorization::Allow
    } else {
        Authorization::Deny
    }
}

fn transaction_finished() -> Error {
    Error::new(ErrorKind::Sqlite, "transaction has already finished")
}

fn validate_request(sql: &str, parameters: &[Value]) -> Result<(), Error> {
    if sql.is_empty() || sql.len() > MAX_SQL_BYTES || parameters.len() > MAX_PARAMETERS {
        return Err(Error::new(
            ErrorKind::InvalidLimit,
            "SQL must be non-empty and at most 1 MiB with at most 256 parameters",
        ));
    }
    let mut transfer_bytes = 0usize;
    for parameter in parameters {
        match parameter {
            Value::Text(value) if value.len() > MAX_CELL_BYTES => {
                return Err(Error::new(
                    ErrorKind::InvalidLimit,
                    "text parameter exceeds 64 MiB",
                ));
            }
            Value::Blob(value) if value.len() > MAX_CELL_BYTES => {
                return Err(Error::new(
                    ErrorKind::InvalidLimit,
                    "blob parameter exceeds 64 MiB",
                ));
            }
            Value::Float(value) if !value.is_finite() => {
                return Err(Error::new(
                    ErrorKind::TypeMismatch,
                    "SQLite float parameters must be finite",
                ));
            }
            _ => {}
        }
        transfer_bytes = transfer_bytes.saturating_add(value_size(parameter));
        if transfer_bytes > MAX_TRANSFER_BYTES {
            return Err(Error::new(
                ErrorKind::InvalidLimit,
                "SQL parameters exceed 64 MiB in total",
            ));
        }
    }
    Ok(())
}

fn bind_values(parameters: &[Value]) -> Vec<SqliteValue> {
    parameters
        .iter()
        .map(|value| match value {
            Value::Null => SqliteValue::Null,
            Value::Int(value) => SqliteValue::Integer(*value),
            Value::Float(value) => SqliteValue::Real(*value),
            Value::Text(value) => SqliteValue::Text(value.clone()),
            Value::Blob(value) => SqliteValue::Blob(value.clone()),
            Value::Bool(value) => SqliteValue::Integer(i64::from(*value)),
        })
        .collect()
}

fn query_on(
    connection: &SqliteConnection,
    sql: &str,
    parameters: &[Value],
) -> Result<QueryResult, Error> {
    let values = bind_values(parameters);
    let mut statement = connection.prepare(sql)?;
    if !statement.readonly() {
        return Err(Error::new(
            ErrorKind::Sqlite,
            "query accepts read-only SQL statements",
        ));
    }
    if statement.column_count() > MAX_COLUMNS || statement.parameter_count() != parameters.len() {
        return Err(Error::new(
            ErrorKind::InvalidLimit,
            "query column or parameter count is invalid",
        ));
    }

    let columns = statement
        .column_names()
        .map(str::to_owned)
        .collect::<Vec<_>>();
    let mut transfer_bytes = columns.iter().map(String::len).sum::<usize>();
    if transfer_bytes > MAX_TRANSFER_BYTES {
        return Err(Error::new(
            ErrorKind::ResultLimit,
            "query column names exceed 64 MiB in total",
        ));
    }
    let mut rows = statement.query(rusqlite::params_from_iter(values))?;
    let mut result = QueryResult {
        columns,
        rows: Vec::new(),
    };
    while let Some(row) = rows.next()? {
        if result.rows.len() == MAX_ROWS {
            return Err(Error::new(
                ErrorKind::ResultLimit,
                "query exceeds 10000 rows",
            ));
        }
        let mut values = Vec::with_capacity(result.columns.len());
        for index in 0..result.columns.len() {
            let raw = row.get_ref(index)?;
            transfer_bytes = transfer_bytes.saturating_add(value_ref_size(raw));
            if transfer_bytes > MAX_TRANSFER_BYTES {
                return Err(Error::new(
                    ErrorKind::ResultLimit,
                    "query result exceeds 64 MiB in total",
                ));
            }
            values.push(read_value(raw)?);
        }
        result.rows.push(values);
    }
    Ok(result)
}

fn value_size(value: &Value) -> usize {
    match value {
        Value::Text(value) => value.len(),
        Value::Blob(value) => value.len(),
        Value::Null | Value::Int(_) | Value::Float(_) | Value::Bool(_) => 8,
    }
}

fn value_ref_size(value: ValueRef<'_>) -> usize {
    match value {
        ValueRef::Text(value) | ValueRef::Blob(value) => value.len(),
        ValueRef::Null | ValueRef::Integer(_) | ValueRef::Real(_) => 8,
    }
}

fn read_value(value: ValueRef<'_>) -> Result<Value, Error> {
    match value {
        ValueRef::Null => Ok(Value::Null),
        ValueRef::Integer(value) => Ok(Value::Int(value)),
        ValueRef::Real(value) if value.is_finite() => Ok(Value::Float(value)),
        ValueRef::Real(_) => Err(Error::new(
            ErrorKind::TypeMismatch,
            "SQLite returned a non-finite float",
        )),
        ValueRef::Text(bytes) if bytes.len() <= MAX_CELL_BYTES => {
            let text = str::from_utf8(bytes).map_err(|_| {
                Error::new(ErrorKind::InvalidUtf8, "SQLite text is not valid UTF-8")
            })?;
            Ok(Value::Text(text.to_owned()))
        }
        ValueRef::Blob(bytes) if bytes.len() <= MAX_CELL_BYTES => Ok(Value::Blob(bytes.to_vec())),
        ValueRef::Text(_) | ValueRef::Blob(_) => Err(Error::new(
            ErrorKind::ResultLimit,
            "SQLite cell exceeds 64 MiB",
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    struct TestDatabase {
        path: std::path::PathBuf,
        database: Option<Database>,
    }

    impl TestDatabase {
        fn new() -> Self {
            static NEXT_FIXTURE: AtomicU64 = AtomicU64::new(0);
            let nonce = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("clock after epoch")
                .as_nanos();
            let sequence = NEXT_FIXTURE.fetch_add(1, Ordering::Relaxed);
            let root = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("target/tmp")
                .join(format!("sqlite-{}-{nonce}-{sequence}", std::process::id()));
            fs::create_dir_all(&root).expect("create fixture directory");
            let path = root.join("fixture.sqlite");
            let database = Database::open(&path, OpenMode::Create, Duration::ZERO)
                .expect("open fixture database");
            Self {
                path,
                database: Some(database),
            }
        }

        fn database(&self) -> &Database {
            self.database.as_ref().expect("fixture database")
        }

        fn database_mut(&mut self) -> &mut Database {
            self.database.as_mut().expect("fixture database")
        }
    }

    impl Drop for TestDatabase {
        fn drop(&mut self) {
            drop(self.database.take());
            let _ = fs::remove_dir_all(self.path.parent().expect("fixture parent"));
        }
    }

    #[test]
    fn query_binds_injection_shaped_text_as_data() {
        let fixture = TestDatabase::new();
        fixture
            .database()
            .execute("CREATE TABLE records (value TEXT NOT NULL)", &[])
            .expect("create table");
        let literal = "x'); DROP TABLE records; --";
        fixture
            .database()
            .execute(
                "INSERT INTO records(value) VALUES (?1)",
                &[Value::Text(literal.into())],
            )
            .expect("insert bound text");

        let rows = fixture
            .database()
            .query("SELECT value FROM records", &[])
            .expect("read row");

        assert_eq!(rows.rows[0], [Value::Text(literal.into())]);
    }

    #[test]
    fn query_preserves_null_and_validates_actual_sqlite_types() {
        let fixture = TestDatabase::new();
        let rows = fixture
            .database()
            .query("SELECT NULL, 42, 1.5, 'text', X'0102'", &[])
            .expect("read typed values");

        assert_eq!(
            rows.rows[0],
            [
                Value::Null,
                Value::Int(42),
                Value::Float(1.5),
                Value::Text("text".into()),
                Value::Blob(vec![1, 2]),
            ]
        );
    }

    #[test]
    fn registry_rejects_stale_and_repeated_handles_after_slot_reuse() {
        let mut registry = ConnectionRegistry::new().expect("create registry");
        let first = registry
            .insert(
                Database::open(":memory:", OpenMode::Create, Duration::ZERO).expect("open first"),
            )
            .expect("register first connection");
        registry.close(first).expect("close first connection");
        assert_eq!(registry.live_connections(), 0);
        assert_eq!(
            registry.close(first).expect_err("double close").kind(),
            ErrorKind::InvalidHandle
        );

        let second = registry
            .insert(
                Database::open(":memory:", OpenMode::Create, Duration::ZERO).expect("open second"),
            )
            .expect("register second connection");
        assert_eq!(first.slot, second.slot);
        assert_ne!(first.generation, second.generation);
        assert_eq!(
            registry
                .query(first, "SELECT 1", &[])
                .expect_err("stale query")
                .kind(),
            ErrorKind::InvalidHandle
        );
        assert_eq!(
            registry
                .query(second, "SELECT 1", &[])
                .expect("live query")
                .rows[0][0],
            Value::Int(1)
        );
        registry.close(second).expect("close second connection");
    }

    #[test]
    fn registry_identity_rejects_handle_from_another_registry() {
        let mut first_registry = ConnectionRegistry::new().expect("create first registry");
        let mut second_registry = ConnectionRegistry::new().expect("create second registry");
        let first = first_registry
            .insert(
                Database::open(":memory:", OpenMode::Create, Duration::ZERO).expect("open first"),
            )
            .expect("register first");
        let second = second_registry
            .insert(
                Database::open(":memory:", OpenMode::Create, Duration::ZERO).expect("open second"),
            )
            .expect("register second");
        assert_eq!(first.slot, second.slot);
        assert_eq!(first.generation, second.generation);
        assert_ne!(first.registry, second.registry);
        assert_eq!(
            second_registry
                .close(first)
                .expect_err("foreign close")
                .kind(),
            ErrorKind::InvalidHandle
        );
        assert_eq!(
            second_registry
                .query(first, "SELECT 1", &[])
                .expect_err("foreign query")
                .kind(),
            ErrorKind::InvalidHandle
        );
        assert_eq!(
            first_registry
                .query(first, "SELECT 1", &[])
                .expect("owner query")
                .rows[0][0],
            Value::Int(1)
        );
        first_registry.close(first).expect("close first");
        second_registry.close(second).expect("close second");
    }

    #[test]
    fn registry_enforces_connection_cap_and_retires_generation_overflow() {
        let mut registry = ConnectionRegistry::new().expect("create registry");
        let handle = registry
            .insert(Database::open(":memory:", OpenMode::Create, Duration::ZERO).expect("open"))
            .expect("register");
        registry.slots[handle.slot as usize].generation = u32::MAX;
        let max_handle = ConnectionHandle {
            generation: u32::MAX,
            ..handle
        };
        registry.close(max_handle).expect("close max generation");
        let next = registry
            .insert(
                Database::open(":memory:", OpenMode::Create, Duration::ZERO).expect("open next"),
            )
            .expect("register next");
        assert_ne!(next.slot, handle.slot);
        assert_eq!(
            registry.close(handle).expect_err("old generation").kind(),
            ErrorKind::InvalidHandle
        );

        let mut full_registry = ConnectionRegistry::new().expect("create full registry");
        for _ in 0..MAX_CONNECTIONS {
            full_registry
                .insert(
                    Database::open(":memory:", OpenMode::Create, Duration::ZERO)
                        .expect("open capped"),
                )
                .expect("fill connection registry");
        }
        assert_eq!(full_registry.live_connections(), MAX_CONNECTIONS);
        let error = full_registry
            .insert(
                Database::open(":memory:", OpenMode::Create, Duration::ZERO)
                    .expect("open overflow"),
            )
            .expect_err("connection cap");
        assert_eq!(error.kind(), ErrorKind::HandleLimit);
    }

    #[test]
    fn registry_slot_cap_includes_retired_slots() {
        let mut registry = ConnectionRegistry::new().expect("create registry");
        registry.slots = (0..MAX_CONNECTIONS)
            .map(|_| ConnectionSlot {
                generation: u32::MAX,
                database: None,
                retired: true,
            })
            .collect();
        let error = registry
            .insert(Database::open(":memory:", OpenMode::Create, Duration::ZERO).expect("open"))
            .expect_err("retired slots cap");
        assert_eq!(error.kind(), ErrorKind::HandleLimit);
        assert_eq!(registry.slots.len(), MAX_CONNECTIONS);
    }

    #[test]
    fn c_abi_opens_and_closes_opaque_database_handle() {
        let fixture = TestDatabase::new();
        let path = fixture
            .path
            .to_str()
            .expect("UTF-8 fixture path")
            .as_bytes();
        let mut handle = scatto_abi::sqlite::SqliteHandle::default();
        // SAFETY: path is a live byte slice and handle points to writable
        // storage with the exact ABI layout.
        let status = unsafe {
            scatto_sqlite_adapter_open(
                path.as_ptr(),
                path.len(),
                scatto_abi::sqlite::SQLITE_OPEN_READ_WRITE,
                0,
                &mut handle,
            )
        };
        assert_eq!(scatto_sqlite_adapter_abi(), 1);
        assert_eq!(status, scatto_abi::sqlite::SQLITE_STATUS_OK);
        assert_ne!(handle.registry_id, 0);
        assert_eq!(handle.generation, 1);
        assert_eq!(
            scatto_sqlite_adapter_close(handle),
            scatto_abi::sqlite::SQLITE_STATUS_OK
        );
        assert_eq!(
            scatto_sqlite_adapter_close(handle),
            scatto_abi::sqlite::SQLITE_STATUS_INVALID_HANDLE
        );
    }

    #[test]
    fn c_abi_rejects_bad_open_arguments_without_mutating_output() {
        let mut handle = scatto_abi::sqlite::SqliteHandle {
            registry_id: 17,
            slot: 2,
            generation: 3,
        };
        // SAFETY: path is null only with a nonzero length; validation returns
        // before any pointer is read, and handle is valid output storage.
        let status = unsafe {
            scatto_sqlite_adapter_open(
                std::ptr::null(),
                1,
                scatto_abi::sqlite::SQLITE_OPEN_READ_ONLY,
                0,
                &mut handle,
            )
        };
        assert_eq!(status, scatto_abi::sqlite::SQLITE_STATUS_INVALID_ARGUMENT);
        assert_eq!(handle.registry_id, 17);
        assert_eq!(handle.slot, 2);
        assert_eq!(handle.generation, 3);
    }

    #[test]
    fn registry_transaction_keeps_commit_and_rollback_ownership() {
        let mut registry = ConnectionRegistry::new().expect("create registry");
        let handle = registry
            .insert(Database::open(":memory:", OpenMode::Create, Duration::ZERO).expect("open"))
            .expect("register");
        registry
            .execute(handle, "CREATE TABLE records (value INTEGER)", &[])
            .expect("create table");
        registry
            .transaction(handle, |transaction| {
                transaction.execute("INSERT INTO records VALUES (1)", &[])?;
                Ok(())
            })
            .expect("commit through registry");
        let error = registry.transaction::<()>(handle, |transaction| {
            transaction.execute("INSERT INTO records VALUES (2)", &[])?;
            Err(Error::new(ErrorKind::Sqlite, "rollback"))
        });
        assert_eq!(error.expect_err("rollback error").to_string(), "rollback");
        let rows = registry
            .query(handle, "SELECT value FROM records", &[])
            .expect("query after rollback");
        assert_eq!(rows.rows, [[Value::Int(1)]]);
        registry.close(handle).expect("close");
    }

    #[test]
    fn transaction_commits_success_and_rolls_back_errors() {
        let mut fixture = TestDatabase::new();
        fixture
            .database()
            .execute("CREATE TABLE records (value INTEGER NOT NULL)", &[])
            .expect("create table");
        fixture
            .database_mut()
            .transaction(|transaction| {
                transaction.execute("INSERT INTO records VALUES (1)", &[])?;
                Ok(())
            })
            .expect("commit transaction");
        let failure = fixture.database_mut().transaction::<()>(|transaction| {
            transaction.execute("INSERT INTO records VALUES (2)", &[])?;
            Err(Error::new(ErrorKind::Sqlite, "abort transaction"))
        });
        assert_eq!(
            failure.expect_err("operation error").to_string(),
            "abort transaction"
        );
        let rows = fixture
            .database()
            .query("SELECT value FROM records ORDER BY value", &[])
            .expect("read committed state");

        assert_eq!(rows.rows.len(), 1);
    }

    #[test]
    fn transaction_callback_cannot_commit_or_rollback_with_raw_sql() {
        let mut fixture = TestDatabase::new();
        fixture
            .database()
            .execute("CREATE TABLE records (value INTEGER NOT NULL)", &[])
            .expect("create table");

        fixture
            .database_mut()
            .transaction(|transaction| {
                transaction.execute("INSERT INTO records VALUES (1)", &[])?;
                assert!(transaction.execute("COMMIT", &[]).is_err());
                assert!(transaction.execute("ROLLBACK", &[]).is_err());
                Ok(())
            })
            .expect("outer transaction commits");

        let rows = fixture
            .database()
            .query("SELECT value FROM records", &[])
            .expect("read committed state");
        assert_eq!(rows.rows, [[Value::Int(1)]]);
    }

    #[test]
    fn implicit_rollback_cannot_leave_later_writes_in_autocommit() {
        let mut fixture = TestDatabase::new();
        fixture
            .database()
            .execute("CREATE TABLE records (value INTEGER UNIQUE)", &[])
            .unwrap();

        let error = fixture
            .database_mut()
            .transaction(|transaction| {
                transaction.execute("INSERT INTO records VALUES (1)", &[])?;
                let conflict = transaction
                    .execute("INSERT OR ROLLBACK INTO records VALUES (1)", &[])
                    .unwrap_err();
                assert!(
                    transaction
                        .execute("INSERT INTO records VALUES (2)", &[])
                        .is_err()
                );
                Err::<(), _>(conflict)
            })
            .unwrap_err();
        assert!(error.to_string().contains("UNIQUE constraint"));
        assert!(
            fixture
                .database()
                .query("SELECT value FROM records", &[])
                .unwrap()
                .rows
                .is_empty()
        );
    }

    #[test]
    fn read_only_open_rejects_writes() {
        let fixture = TestDatabase::new();
        fixture
            .database()
            .execute("CREATE TABLE records (value INTEGER)", &[])
            .expect("create table");
        let readonly = Database::open(&fixture.path, OpenMode::ReadOnly, Duration::ZERO)
            .expect("open read-only database");

        let error = readonly
            .execute("INSERT INTO records VALUES (1)", &[])
            .expect_err("read-only write rejected");

        assert_eq!(error.kind(), ErrorKind::Sqlite);
    }

    #[test]
    fn query_rejects_write_statements_and_parameter_mismatch() {
        let fixture = TestDatabase::new();
        let write = fixture
            .database()
            .query("CREATE TABLE records (value INTEGER)", &[])
            .expect_err("query is read-only");
        let mismatch = fixture
            .database()
            .query("SELECT ?1", &[])
            .expect_err("parameter count mismatch");

        assert_eq!(write.kind(), ErrorKind::Sqlite);
        assert_eq!(mismatch.kind(), ErrorKind::InvalidLimit);
    }

    #[test]
    fn execute_and_query_reject_sqlite_control_statements() {
        let fixture = TestDatabase::new();

        for sql in [
            "ATTACH DATABASE ':memory:' AS other",
            "DETACH DATABASE other",
            "PRAGMA user_version",
            "PRAGMA user_version = 7",
            "BEGIN",
            "BEGIN IMMEDIATE",
            "COMMIT",
            "ROLLBACK",
            "SAVEPOINT nested",
            "RELEASE SAVEPOINT nested",
        ] {
            assert!(
                fixture.database().execute(sql, &[]).is_err(),
                "execute must reject {sql}"
            );
            assert!(
                fixture.database().query(sql, &[]).is_err(),
                "query must reject {sql}"
            );
        }
    }

    #[test]
    fn execute_and_query_reject_multiple_statements() {
        let fixture = TestDatabase::new();

        assert!(
            fixture
                .database()
                .execute("SELECT 1; SELECT 2", &[])
                .is_err()
        );
        assert!(fixture.database().query("SELECT 1; SELECT 2", &[]).is_err());
    }

    #[test]
    fn read_only_connection_rejects_pragma_and_attach() {
        let fixture = TestDatabase::new();
        let readonly = Database::open(&fixture.path, OpenMode::ReadOnly, Duration::ZERO)
            .expect("open read-only database");

        assert!(readonly.query("PRAGMA user_version", &[]).is_err());
        assert!(
            readonly
                .execute("ATTACH DATABASE ':memory:' AS other", &[])
                .is_err()
        );
        assert!(readonly.query("SELECT 1", &[]).is_ok());
    }

    #[test]
    fn open_rejects_busy_timeout_above_limit() {
        let result = Database::open(
            ":memory:",
            OpenMode::Create,
            MAX_BUSY_TIMEOUT + Duration::from_millis(1),
        );
        let error = match result {
            Ok(_) => panic!("timeout limit must reject oversized value"),
            Err(error) => error,
        };

        assert_eq!(error.kind(), ErrorKind::InvalidLimit);
    }
}
