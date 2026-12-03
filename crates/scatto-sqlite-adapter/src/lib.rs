//! Bounded, parameterized SQLite operations for the future Scatto adapter ABI.
//!
//! This crate deliberately exposes a Rust API only. It does not define the
//! Scatto C ABI, runtime resource table, or manifest path-policy integration.

use std::cell::RefCell;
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
/// Maximum number of live statement handles owned by one connection.
pub const MAX_STATEMENTS_PER_CONNECTION: usize = 64;
const STATEMENT_CACHE_CAPACITY: usize = MAX_STATEMENTS_PER_CONNECTION;
/// Maximum number of tracked connection slots, including retired slots.
pub const MAX_CONNECTIONS: usize = 1024;
/// Maximum number of transaction token slots tracked by the adapter.
pub const MAX_TRANSACTIONS: usize = MAX_CONNECTIONS;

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
    NotFound,
    Sqlite,
    TypeMismatch,
    InvalidUtf8,
    ResultLimit,
    Closed,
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
    fn to_abi(self) -> scatto_abi::sqlite::SqliteHandle {
        scatto_abi::sqlite::SqliteHandle(
            (u64::from(self.generation) << 32) | (u64::from(self.slot) + 1),
        )
    }
}

/// Opaque identifier for one reusable statement owned by a live connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct StatementHandle {
    registry: u64,
    slot: u32,
    generation: u32,
}

impl StatementHandle {
    fn to_abi(self) -> scatto_abi::sqlite::SqliteStatementHandle {
        scatto_abi::sqlite::SqliteStatementHandle(
            (u64::from(self.generation) << 32) | (u64::from(self.slot) + 1),
        )
    }
}

/// Opaque identifier for one active, connection-owned transaction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TransactionHandle {
    registry: u64,
    slot: u32,
    generation: u32,
}

impl TransactionHandle {
    fn to_abi(self) -> scatto_abi::sqlite::SqliteTransactionHandle {
        scatto_abi::sqlite::SqliteTransactionHandle(
            (u64::from(self.generation) << 32) | (u64::from(self.slot) + 1),
        )
    }
}

#[derive(Default)]
struct ConnectionSlot {
    generation: u32,
    database: Option<Arc<Mutex<Option<Database>>>>,
    active_transaction: Option<TransactionHandle>,
    retired: bool,
}

#[derive(Default)]
struct StatementSlot {
    generation: u32,
    owner: Option<ConnectionHandle>,
    statement: Option<Arc<Mutex<Option<StatementEntry>>>>,
    retired: bool,
}

struct StatementEntry {
    database: Arc<Mutex<Option<Database>>>,
    sql: String,
}

#[derive(Default)]
struct TransactionSlot {
    generation: u32,
    owner: Option<ConnectionHandle>,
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
    statement_slots: Vec<StatementSlot>,
    transaction_slots: Vec<TransactionSlot>,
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
            statement_slots: Vec::new(),
            transaction_slots: Vec::new(),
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
            slot.database = Some(Arc::new(Mutex::new(Some(database))));
            slot.active_transaction = None;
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
            database: Some(Arc::new(Mutex::new(Some(database)))),
            active_transaction: None,
            retired: false,
        });
        self.live += 1;
        Ok(ConnectionHandle {
            registry: self.identity,
            slot: index,
            generation: 1,
        })
    }

    fn decode_abi_handle(
        &self,
        handle: scatto_abi::sqlite::SqliteHandle,
    ) -> Result<ConnectionHandle, Error> {
        let index = u32::try_from(handle.0 & u64::from(u32::MAX)).map_err(|_| invalid_handle())?;
        let generation = u32::try_from(handle.0 >> 32).map_err(|_| invalid_handle())?;
        if index == 0 || generation == 0 {
            return Err(invalid_handle());
        }
        Ok(ConnectionHandle {
            registry: self.identity,
            slot: index - 1,
            generation,
        })
    }

    fn decode_abi_statement_handle(
        &self,
        handle: scatto_abi::sqlite::SqliteStatementHandle,
    ) -> Result<StatementHandle, Error> {
        let index = u32::try_from(handle.0 & u64::from(u32::MAX)).map_err(|_| invalid_handle())?;
        let generation = u32::try_from(handle.0 >> 32).map_err(|_| invalid_handle())?;
        if index == 0 || generation == 0 {
            return Err(invalid_handle());
        }
        Ok(StatementHandle {
            registry: self.identity,
            slot: index - 1,
            generation,
        })
    }

    fn decode_abi_transaction_handle(
        &self,
        handle: scatto_abi::sqlite::SqliteTransactionHandle,
    ) -> Result<TransactionHandle, Error> {
        let index = u32::try_from(handle.0 & u64::from(u32::MAX)).map_err(|_| invalid_handle())?;
        let generation = u32::try_from(handle.0 >> 32).map_err(|_| invalid_handle())?;
        if index == 0 || generation == 0 {
            return Err(invalid_handle());
        }
        Ok(TransactionHandle {
            registry: self.identity,
            slot: index - 1,
            generation,
        })
    }

    /// Validates and registers one reusable SQL statement for a live connection.
    pub fn prepare(
        &mut self,
        connection: ConnectionHandle,
        sql: &str,
    ) -> Result<StatementHandle, Error> {
        validate_request(sql, &[])?;
        let database = self.database_shared(connection)?;
        {
            let database = database
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            database
                .as_ref()
                .ok_or_else(invalid_handle)?
                .validate_statement(sql)?;
        }

        let connection_statement_count = self
            .statement_slots
            .iter()
            .filter(|slot| slot.owner == Some(connection) && slot.statement.is_some())
            .count();
        if connection_statement_count >= MAX_STATEMENTS_PER_CONNECTION {
            return Err(Error::new(
                ErrorKind::HandleLimit,
                "SQLite statement limit reached for connection",
            ));
        }

        if let Some((index, slot)) = self
            .statement_slots
            .iter_mut()
            .enumerate()
            .find(|(_, slot)| slot.statement.is_none() && !slot.retired)
        {
            let slot_index = u32::try_from(index).map_err(|_| {
                Error::new(ErrorKind::HandleLimit, "SQLite statement slot overflow")
            })?;
            slot.owner = Some(connection);
            slot.statement = Some(Arc::new(Mutex::new(Some(StatementEntry {
                database,
                sql: sql.to_owned(),
            }))));
            return Ok(StatementHandle {
                registry: self.identity,
                slot: slot_index,
                generation: slot.generation,
            });
        }

        let index = u32::try_from(self.statement_slots.len())
            .map_err(|_| Error::new(ErrorKind::HandleLimit, "SQLite statement slot overflow"))?;
        self.statement_slots.push(StatementSlot {
            generation: 1,
            owner: Some(connection),
            statement: Some(Arc::new(Mutex::new(Some(StatementEntry {
                database,
                sql: sql.to_owned(),
            })))),
            retired: false,
        });
        Ok(StatementHandle {
            registry: self.identity,
            slot: index,
            generation: 1,
        })
    }

    /// Executes one previously validated statement with fresh bindings.
    pub fn statement_execute(
        &self,
        handle: StatementHandle,
        parameters: &[Value],
    ) -> Result<usize, Error> {
        let statement = self.statement(handle)?;
        let statement = statement
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let entry = statement.as_ref().ok_or_else(closed_handle)?;
        let database = entry
            .database
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        database
            .as_ref()
            .ok_or_else(closed_handle)?
            .statement_execute(&entry.sql, parameters)
    }

    /// Queries one previously validated read-only statement.
    pub fn statement_query(
        &self,
        handle: StatementHandle,
        parameters: &[Value],
    ) -> Result<QueryResult, Error> {
        let statement = self.statement(handle)?;
        let statement = statement
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let entry = statement.as_ref().ok_or_else(closed_handle)?;
        let database = entry
            .database
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        database
            .as_ref()
            .ok_or_else(closed_handle)?
            .query(&entry.sql, parameters)
    }

    /// Returns the first integer cell of a prepared statement using two fixed
    /// integer bindings, without materializing query values or result rows.
    pub fn statement_query_int2(
        &self,
        handle: StatementHandle,
        first: i64,
        second: i64,
    ) -> Result<i64, Error> {
        let statement = self.statement(handle)?;
        let statement = statement
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let entry = statement.as_ref().ok_or_else(closed_handle)?;
        let database = entry
            .database
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        database
            .as_ref()
            .ok_or_else(closed_handle)?
            .query_int2(&entry.sql, first, second)
    }

    /// Invalidates one statement handle. Repeated and stale closes fail closed.
    pub fn close_statement(&mut self, handle: StatementHandle) -> Result<(), Error> {
        let slot = self.statement_slot_mut(handle)?;
        slot.owner = None;
        let statement = slot.statement.take().ok_or_else(invalid_handle)?;
        retire_statement_slot(slot);
        statement
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();
        Ok(())
    }

    /// Begins the single active source transaction allowed for a connection.
    pub fn begin_transaction(
        &mut self,
        connection: ConnectionHandle,
    ) -> Result<TransactionHandle, Error> {
        let database = self.database_shared(connection)?;
        if self.slot(connection)?.active_transaction.is_some() {
            return Err(transaction_already_active());
        }

        let reusable_slot = self
            .transaction_slots
            .iter()
            .position(|slot| slot.owner.is_none() && !slot.retired);
        let (index, generation) = if let Some(index) = reusable_slot {
            let slot = &self.transaction_slots[index];
            let index = u32::try_from(index).map_err(|_| {
                Error::new(ErrorKind::HandleLimit, "SQLite transaction slot overflow")
            })?;
            (index, slot.generation)
        } else {
            if self.transaction_slots.len() >= MAX_TRANSACTIONS {
                return Err(Error::new(
                    ErrorKind::HandleLimit,
                    "SQLite transaction handle limit reached",
                ));
            }
            let index = u32::try_from(self.transaction_slots.len()).map_err(|_| {
                Error::new(ErrorKind::HandleLimit, "SQLite transaction slot overflow")
            })?;
            self.transaction_slots.push(TransactionSlot {
                generation: 1,
                owner: None,
                retired: false,
            });
            (index, 1)
        };

        let handle = TransactionHandle {
            registry: self.identity,
            slot: index,
            generation,
        };
        let result = {
            let mut database = database
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            database
                .as_mut()
                .ok_or_else(closed_handle)?
                .begin_source_transaction()
        };
        if let Err(error) = result {
            let rollback_confirmed = {
                let mut database = database
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                database.as_mut().is_some_and(|database| {
                    database.connection.is_autocommit()
                        || (database.rollback_source_transaction().is_ok()
                            && database.connection.is_autocommit())
                })
            };
            if !rollback_confirmed {
                self.retire_connection(connection, database)?;
            }
            return Err(error);
        }

        self.transaction_slots[index as usize].owner = Some(connection);
        self.slot_mut(connection)?.active_transaction = Some(handle);
        Ok(handle)
    }

    /// Commits and consumes a transaction handle, even when finalization fails.
    pub fn commit_transaction(&mut self, handle: TransactionHandle) -> Result<(), Error> {
        let (connection, database) = self.transaction_database(handle)?;
        let commit_result = {
            let mut database = database
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            database
                .as_mut()
                .ok_or_else(closed_handle)?
                .commit_source_transaction()
        };

        match commit_result {
            Ok(()) => match self.consume_transaction(handle, connection) {
                Ok(()) => Ok(()),
                Err(error) => {
                    let _ = self.retire_connection(connection, database);
                    Err(error)
                }
            },
            Err(commit_error) => {
                let rollback_confirmed = {
                    let mut database = database
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    database.as_mut().is_some_and(|database| {
                        database.connection.is_autocommit()
                            || (database.rollback_source_transaction().is_ok()
                                && database.connection.is_autocommit())
                    })
                };
                if !rollback_confirmed {
                    self.retire_connection(connection, database)?;
                } else if self.consume_transaction(handle, connection).is_err() {
                    let _ = self.retire_connection(connection, database);
                }
                Err(commit_error)
            }
        }
    }

    /// Rolls back and consumes a transaction handle exactly once.
    pub fn rollback_transaction(&mut self, handle: TransactionHandle) -> Result<(), Error> {
        let (connection, database) = self.transaction_database(handle)?;
        let rollback_result = {
            let mut database = database
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            database
                .as_mut()
                .ok_or_else(closed_handle)?
                .rollback_source_transaction()
        };
        if let Err(error) = rollback_result {
            let rollback_confirmed = database
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .as_ref()
                .is_some_and(|database| database.connection.is_autocommit());
            if !rollback_confirmed {
                self.retire_connection(connection, database)?;
            } else if self.consume_transaction(handle, connection).is_err() {
                let _ = self.retire_connection(connection, database);
            }
            return Err(error);
        }
        match self.consume_transaction(handle, connection) {
            Ok(()) => Ok(()),
            Err(error) => {
                let _ = self.retire_connection(connection, database);
                Err(error)
            }
        }
    }

    fn transaction_database(
        &self,
        handle: TransactionHandle,
    ) -> Result<(ConnectionHandle, SharedDatabase), Error> {
        let slot = self.transaction_slot(handle)?;
        let connection = slot.owner.ok_or_else(closed_transaction_handle)?;
        let parent = self.slot(connection)?;
        if parent.active_transaction != Some(handle) {
            return Err(closed_transaction_handle());
        }
        Ok((
            connection,
            parent
                .database
                .as_ref()
                .cloned()
                .ok_or_else(closed_handle)?,
        ))
    }

    fn consume_transaction(
        &mut self,
        handle: TransactionHandle,
        connection: ConnectionHandle,
    ) -> Result<(), Error> {
        if self.slot(connection)?.active_transaction != Some(handle) {
            return Err(closed_transaction_handle());
        }
        let slot = self.transaction_slot_mut(handle)?;
        if slot.owner != Some(connection) {
            return Err(closed_transaction_handle());
        }
        slot.owner = None;
        retire_transaction_slot(slot);
        let parent = self.slot_mut(connection)?;
        parent.active_transaction = None;
        Ok(())
    }

    fn invalidate_transaction_child(&mut self, connection: ConnectionHandle) {
        let active = self
            .slots
            .get(connection.slot as usize)
            .and_then(|slot| slot.active_transaction);
        if let Some(handle) = active
            && let Ok(slot) = self.transaction_slot_mut(handle)
        {
            slot.owner = None;
            retire_transaction_slot(slot);
        }
        if let Ok(slot) = self.slot_mut(connection) {
            slot.active_transaction = None;
        }
    }

    fn retire_connection(
        &mut self,
        connection: ConnectionHandle,
        database: Arc<Mutex<Option<Database>>>,
    ) -> Result<(), Error> {
        self.invalidate_statement_children(connection);
        self.invalidate_transaction_child(connection);
        let slot = self.slot_mut(connection)?;
        if !slot
            .database
            .as_ref()
            .is_some_and(|current| Arc::ptr_eq(current, &database))
        {
            return Err(invalid_handle());
        }
        slot.database.take();
        retire_connection_slot(slot);
        self.live -= 1;
        let mut database = database
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        drop(database.take());
        Ok(())
    }

    /// Retires a transaction's parent after an FFI panic. Dropping the database
    /// forces SQLite to end any transaction whose completion state is unknown.
    fn retire_transaction_parent_after_panic(&mut self, handle: TransactionHandle) {
        let connection = self
            .transaction_slots
            .get(handle.slot as usize)
            .filter(|slot| slot.generation == handle.generation)
            .and_then(|slot| slot.owner)
            .or_else(|| {
                self.slots.iter().enumerate().find_map(|(index, slot)| {
                    if slot.active_transaction != Some(handle) {
                        return None;
                    }
                    Some(ConnectionHandle {
                        registry: self.identity,
                        slot: u32::try_from(index).ok()?,
                        generation: slot.generation,
                    })
                })
            });
        if let Some(connection) = connection
            && let Ok(database) = self.database_shared(connection)
        {
            let _ = self.retire_connection(connection, database);
        }
    }

    /// Retires a connection after `begin` panics, even if SQLite began before
    /// the affine token could be returned to the caller.
    fn retire_connection_after_panic(&mut self, connection: ConnectionHandle) {
        if let Ok(database) = self.database_shared(connection) {
            let _ = self.retire_connection(connection, database);
        }
    }

    fn transaction_slot(&self, handle: TransactionHandle) -> Result<&TransactionSlot, Error> {
        if handle.registry != self.identity {
            return Err(invalid_handle());
        }
        let slot = self
            .transaction_slots
            .get(handle.slot as usize)
            .ok_or_else(invalid_handle)?;
        if slot.generation != handle.generation {
            return Err(if handle.generation < slot.generation {
                closed_transaction_handle()
            } else {
                invalid_handle()
            });
        }
        if slot.owner.is_none() {
            return Err(closed_transaction_handle());
        }
        Ok(slot)
    }

    fn transaction_slot_mut(
        &mut self,
        handle: TransactionHandle,
    ) -> Result<&mut TransactionSlot, Error> {
        if handle.registry != self.identity {
            return Err(invalid_handle());
        }
        let slot = self
            .transaction_slots
            .get_mut(handle.slot as usize)
            .ok_or_else(invalid_handle)?;
        if slot.generation != handle.generation {
            return Err(if handle.generation < slot.generation {
                closed_transaction_handle()
            } else {
                invalid_handle()
            });
        }
        if slot.owner.is_none() {
            return Err(closed_transaction_handle());
        }
        Ok(slot)
    }

    fn statement(
        &self,
        handle: StatementHandle,
    ) -> Result<Arc<Mutex<Option<StatementEntry>>>, Error> {
        if handle.registry != self.identity {
            return Err(invalid_handle());
        }
        let slot = self
            .statement_slots
            .get(handle.slot as usize)
            .ok_or_else(invalid_handle)?;
        if slot.generation != handle.generation {
            return Err(if handle.generation < slot.generation {
                closed_handle()
            } else {
                invalid_handle()
            });
        }
        slot.statement.as_ref().cloned().ok_or_else(closed_handle)
    }

    fn statement_slot_mut(&mut self, handle: StatementHandle) -> Result<&mut StatementSlot, Error> {
        if handle.registry != self.identity {
            return Err(invalid_handle());
        }
        let slot = self
            .statement_slots
            .get_mut(handle.slot as usize)
            .ok_or_else(invalid_handle)?;
        if slot.generation != handle.generation {
            return Err(if handle.generation < slot.generation {
                closed_handle()
            } else {
                invalid_handle()
            });
        }
        if slot.statement.is_none() {
            return Err(closed_handle());
        }
        if slot.owner.is_none() {
            return Err(invalid_handle());
        }
        Ok(slot)
    }

    fn invalidate_statement_children(&mut self, connection: ConnectionHandle) {
        for slot in &mut self.statement_slots {
            if slot.owner == Some(connection) {
                slot.owner = None;
                if let Some(statement) = slot.statement.take() {
                    statement
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .take();
                }
                retire_statement_slot(slot);
            }
        }
    }

    /// Closes a connection exactly once; stale and repeated handles are errors.
    pub fn close(&mut self, handle: ConnectionHandle) -> Result<(), Error> {
        let database = self.detach(handle)?;
        let mut connection = database
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        drop(connection.take());
        Ok(())
    }

    fn detach(&mut self, handle: ConnectionHandle) -> Result<Arc<Mutex<Option<Database>>>, Error> {
        let database = self.database_shared(handle)?;
        if self.slot(handle)?.active_transaction.is_some() {
            let mut connection = database
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if let Some(database) = connection.as_mut()
                && !database.connection.is_autocommit()
            {
                let _ = database.rollback_source_transaction();
            }
        }
        self.invalidate_statement_children(handle);
        self.invalidate_transaction_child(handle);
        let slot = self.slot_mut(handle)?;
        if !slot
            .database
            .as_ref()
            .is_some_and(|current| Arc::ptr_eq(current, &database))
        {
            return Err(invalid_handle());
        }
        slot.database.take();
        retire_connection_slot(slot);
        self.live -= 1;
        Ok(database)
    }

    pub fn execute(
        &self,
        handle: ConnectionHandle,
        sql: &str,
        parameters: &[Value],
    ) -> Result<usize, Error> {
        let database = self.database_shared(handle)?;
        let database = database
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        database
            .as_ref()
            .ok_or_else(invalid_handle)?
            .execute(sql, parameters)
    }

    /// Runs a bounded, read-only prepared query through a live handle.
    pub fn query(
        &self,
        handle: ConnectionHandle,
        sql: &str,
        parameters: &[Value],
    ) -> Result<QueryResult, Error> {
        let database = self.database_shared(handle)?;
        let database = database
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        database
            .as_ref()
            .ok_or_else(invalid_handle)?
            .query(sql, parameters)
    }

    /// Runs an adapter-owned transaction through a live handle.
    pub fn transaction<T>(
        &mut self,
        handle: ConnectionHandle,
        operation: impl FnOnce(&mut Transaction<'_>) -> Result<T, Error>,
    ) -> Result<T, Error> {
        let database = self.database_shared(handle)?;
        let mut database = database
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        database
            .as_mut()
            .ok_or_else(invalid_handle)?
            .transaction(operation)
    }

    /// Returns the number of currently registered connections.
    pub fn live_connections(&self) -> usize {
        self.live
    }

    fn database_shared(
        &self,
        handle: ConnectionHandle,
    ) -> Result<Arc<Mutex<Option<Database>>>, Error> {
        let slot = self.slot(handle)?;
        slot.database.as_ref().cloned().ok_or_else(invalid_handle)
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

fn closed_handle() -> Error {
    Error::new(ErrorKind::Closed, "SQLite statement has been closed")
}

fn closed_transaction_handle() -> Error {
    Error::new(ErrorKind::Closed, "SQLite transaction has been closed")
}

fn transaction_already_active() -> Error {
    Error::new(
        ErrorKind::Sqlite,
        "SQLite connection already has an active transaction",
    )
}

fn retire_connection_slot(slot: &mut ConnectionSlot) {
    if slot.generation == u32::MAX {
        slot.retired = true;
    } else {
        slot.generation += 1;
    }
}

fn retire_statement_slot(slot: &mut StatementSlot) {
    if slot.generation == u32::MAX {
        slot.retired = true;
    } else {
        slot.generation += 1;
    }
}

fn retire_transaction_slot(slot: &mut TransactionSlot) {
    if slot.generation == u32::MAX {
        slot.retired = true;
    } else {
        slot.generation += 1;
    }
}

static FFI_REGISTRY: OnceLock<Mutex<Option<ConnectionRegistry>>> = OnceLock::new();
static FFI_HANDLE_CACHE_ENABLED: OnceLock<bool> = OnceLock::new();
type SharedDatabase = Arc<Mutex<Option<Database>>>;
type CachedFfiHandle = (scatto_abi::sqlite::SqliteHandle, SharedDatabase);

thread_local! {
    /// Retains only the generation-tagged handle and its shared slot. Closing
    /// a connection still takes the slot mutex and sets its database to None.
    static FFI_HANDLE_CACHE: RefCell<Option<CachedFfiHandle>> = const { RefCell::new(None) };
}

#[cfg(test)]
thread_local! {
    static FFI_TRANSACTION_PANIC_STAGE: std::cell::Cell<u8> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
fn maybe_panic_at_transaction_test_stage(stage: u8) {
    FFI_TRANSACTION_PANIC_STAGE.with(|configured| {
        if configured.replace(0) == stage {
            panic!("injected SQLite transaction FFI panic");
        }
    });
}

#[cfg(not(test))]
fn maybe_panic_at_transaction_test_stage(_: u8) {}

fn ffi_handle_cache_enabled() -> bool {
    *FFI_HANDLE_CACHE_ENABLED.get_or_init(|| {
        ffi_handle_cache_enabled_from(std::env::var("SCATTO_SQLITE_HANDLE_CACHE").ok().as_deref())
    })
}

fn ffi_handle_cache_enabled_from(value: Option<&str>) -> bool {
    value.is_some_and(|value| {
        matches!(
            value.trim().to_ascii_lowercase().as_str(),
            "1" | "on" | "true"
        )
    })
}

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

fn retire_ffi_connection_after_panic(handle: scatto_abi::sqlite::SqliteHandle) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        let _ = with_ffi_registry(|registry| {
            let connection = registry.decode_abi_handle(handle)?;
            registry.retire_connection_after_panic(connection);
            Ok(())
        });
    }));
}

fn retire_ffi_transaction_parent_after_panic(handle: scatto_abi::sqlite::SqliteTransactionHandle) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        let _ = with_ffi_registry(|registry| {
            let transaction = registry.decode_abi_transaction_handle(handle)?;
            registry.retire_transaction_parent_after_panic(transaction);
            Ok(())
        });
    }));
}

fn ffi_connection(
    handle: scatto_abi::sqlite::SqliteHandle,
) -> Result<Arc<Mutex<Option<Database>>>, Error> {
    cached_ffi_connection(handle, ffi_handle_cache_enabled(), || {
        ffi_connection_from_registry(handle)
    })
}

fn cached_ffi_connection(
    handle: scatto_abi::sqlite::SqliteHandle,
    cache_enabled: bool,
    resolve: impl FnOnce() -> Result<Arc<Mutex<Option<Database>>>, Error>,
) -> Result<Arc<Mutex<Option<Database>>>, Error> {
    if !cache_enabled {
        return resolve();
    }

    FFI_HANDLE_CACHE.with(|cache| {
        if let Some((cached_handle, connection)) = cache.borrow().as_ref()
            && *cached_handle == handle
        {
            return Ok(Arc::clone(connection));
        }

        // Resolve and validate before replacing the entry, so failed stale or
        // foreign handles cannot poison the cache.
        let connection = resolve()?;
        *cache.borrow_mut() = Some((handle, Arc::clone(&connection)));
        Ok(connection)
    })
}

fn ffi_connection_from_registry(
    handle: scatto_abi::sqlite::SqliteHandle,
) -> Result<Arc<Mutex<Option<Database>>>, Error> {
    let registry = FFI_REGISTRY.get_or_init(|| Mutex::new(None));
    let mut guard = registry
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if guard.is_none() {
        *guard = Some(ConnectionRegistry::new()?);
    }
    let registry = guard.as_ref().expect("registry initialized");
    registry.database_shared(registry.decode_abi_handle(handle)?)
}

fn with_ffi_database<T>(
    handle: scatto_abi::sqlite::SqliteHandle,
    operation: impl FnOnce(&Database) -> Result<T, Error>,
) -> Result<T, Error> {
    let connection = ffi_connection(handle)?;
    with_locked_ffi_database(connection, operation)
}

fn with_ffi_statement<T>(
    handle: scatto_abi::sqlite::SqliteStatementHandle,
    operation: impl FnOnce(&Database, &str) -> Result<T, Error>,
) -> Result<T, Error> {
    let statement = with_ffi_registry(|registry| {
        registry.statement(registry.decode_abi_statement_handle(handle)?)
    })?;
    let statement = statement
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let entry = statement.as_ref().ok_or_else(closed_handle)?;
    let database = entry
        .database
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    operation(database.as_ref().ok_or_else(closed_handle)?, &entry.sql)
}

fn with_locked_ffi_database<T>(
    connection: Arc<Mutex<Option<Database>>>,
    operation: impl FnOnce(&Database) -> Result<T, Error>,
) -> Result<T, Error> {
    let connection = connection
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let database = connection.as_ref().ok_or_else(invalid_handle)?;
    operation(database)
}

fn ffi_status(result: Result<(), Error>) -> u32 {
    use scatto_abi::sqlite::*;
    match result {
        Ok(()) => SQLITE_STATUS_OK,
        Err(error) => match error.kind() {
            ErrorKind::InvalidHandle => SQLITE_STATUS_INVALID_HANDLE,
            ErrorKind::Closed => SQLITE_STATUS_CLOSED,
            ErrorKind::InvalidLimit | ErrorKind::HandleLimit | ErrorKind::ResultLimit => {
                SQLITE_STATUS_LIMIT
            }
            ErrorKind::TypeMismatch => SQLITE_STATUS_TYPE,
            ErrorKind::InvalidUtf8 => SQLITE_STATUS_INVALID_UTF8,
            ErrorKind::NotFound => SQLITE_STATUS_NOT_FOUND,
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
        let database =
            with_ffi_registry(|registry| registry.detach(registry.decode_abi_handle(handle)?))?;
        let mut connection = database
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        drop(connection.take());
        Ok(())
    }));
    match result {
        Ok(result) => ffi_status(result),
        Err(_) => scatto_abi::sqlite::SQLITE_STATUS_PANIC,
    }
}

/// Begins a transaction owned by `connection` and writes its token on success.
///
/// # Safety
///
/// `output` must be non-null, properly aligned, and point to one writable
/// [`scatto_abi::sqlite::SqliteTransactionHandle`] for the duration of the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn scatto_sqlite_adapter_transaction_begin(
    connection: scatto_abi::sqlite::SqliteHandle,
    output: *mut scatto_abi::sqlite::SqliteTransactionHandle,
) -> u32 {
    use scatto_abi::sqlite::*;
    if output.is_null() {
        return SQLITE_STATUS_INVALID_ARGUMENT;
    }
    let result = catch_unwind(AssertUnwindSafe(|| {
        with_ffi_registry(|registry| {
            let connection = registry.decode_abi_handle(connection)?;
            let transaction = registry.begin_transaction(connection)?;
            maybe_panic_at_transaction_test_stage(1);
            // SAFETY: required by this function's ABI contract.
            unsafe { output.write(transaction.to_abi()) };
            Ok(())
        })
    }));
    match result {
        Ok(result) => ffi_status(result),
        Err(_) => {
            retire_ffi_connection_after_panic(connection);
            SQLITE_STATUS_PANIC
        }
    }
}

/// Commits and consumes a transaction token. Repeated/stale tokens fail closed.
#[unsafe(no_mangle)]
pub extern "C" fn scatto_sqlite_adapter_transaction_commit(
    handle: scatto_abi::sqlite::SqliteTransactionHandle,
) -> u32 {
    use scatto_abi::sqlite::*;
    let result = catch_unwind(AssertUnwindSafe(|| {
        with_ffi_registry(|registry| {
            let transaction = registry.decode_abi_transaction_handle(handle)?;
            maybe_panic_at_transaction_test_stage(2);
            registry.commit_transaction(transaction)
        })
    }));
    match result {
        Ok(result) => ffi_status(result),
        Err(_) => {
            retire_ffi_transaction_parent_after_panic(handle);
            SQLITE_STATUS_PANIC
        }
    }
}

/// Rolls back and consumes a transaction token. Repeated/stale tokens fail closed.
#[unsafe(no_mangle)]
pub extern "C" fn scatto_sqlite_adapter_transaction_rollback(
    handle: scatto_abi::sqlite::SqliteTransactionHandle,
) -> u32 {
    use scatto_abi::sqlite::*;
    let result = catch_unwind(AssertUnwindSafe(|| {
        with_ffi_registry(|registry| {
            let transaction = registry.decode_abi_transaction_handle(handle)?;
            maybe_panic_at_transaction_test_stage(3);
            registry.rollback_transaction(transaction)
        })
    }));
    match result {
        Ok(result) => ffi_status(result),
        Err(_) => {
            retire_ffi_transaction_parent_after_panic(handle);
            SQLITE_STATUS_PANIC
        }
    }
}

/// Prepares and registers one reusable SQL template for a live connection.
///
/// # Safety
///
/// `sql` must be non-null and point to `sql_len` readable bytes for this call.
/// `output` must be writable. SQL is copied into adapter-owned storage before
/// the statement handle is returned.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn scatto_sqlite_adapter_prepare(
    handle: scatto_abi::sqlite::SqliteHandle,
    sql: *const u8,
    sql_len: usize,
    output: *mut scatto_abi::sqlite::SqliteStatementHandle,
) -> u32 {
    use scatto_abi::sqlite::*;
    if handle.0 == 0 || sql.is_null() || output.is_null() {
        return SQLITE_STATUS_INVALID_ARGUMENT;
    }
    if sql_len == 0 || sql_len > SQLITE_MAX_SQL_BYTES {
        return SQLITE_STATUS_LIMIT;
    }
    // SAFETY: the C contract guarantees this bounded input slice is readable
    // for the duration of this synchronous call. The registry owns a copy.
    let sql = unsafe { slice::from_raw_parts(sql, sql_len) };
    let sql = match str::from_utf8(sql) {
        Ok(sql) => sql,
        Err(_) => return SQLITE_STATUS_INVALID_UTF8,
    };
    match catch_unwind(AssertUnwindSafe(|| {
        with_ffi_registry(|registry| {
            let connection = registry.decode_abi_handle(handle)?;
            let statement = registry.prepare(connection, sql)?;
            // SAFETY: output is non-null and writable by the ABI contract.
            unsafe { output.write(statement.to_abi()) };
            Ok(())
        })
    })) {
        Ok(result) => ffi_status(result),
        Err(_) => SQLITE_STATUS_PANIC,
    }
}

/// Closes one reusable statement handle. Connection close invalidates children.
#[unsafe(no_mangle)]
pub extern "C" fn scatto_sqlite_adapter_statement_close(
    handle: scatto_abi::sqlite::SqliteStatementHandle,
) -> u32 {
    use scatto_abi::sqlite::*;
    if handle.0 == 0 {
        return SQLITE_STATUS_INVALID_HANDLE;
    }
    match catch_unwind(AssertUnwindSafe(|| {
        with_ffi_registry(|registry| {
            let statement = registry.decode_abi_statement_handle(handle)?;
            registry.close_statement(statement)
        })
    })) {
        Ok(result) => ffi_status(result),
        Err(_) => SQLITE_STATUS_PANIC,
    }
}

/// Executes one registered statement with copied, typed parameters.
///
/// # Safety
///
/// For nonzero `parameters_len`, `parameters` must point to a readable slice
/// for this synchronous call. `changes_out` must be writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn scatto_sqlite_adapter_statement_execute(
    handle: scatto_abi::sqlite::SqliteStatementHandle,
    parameters: *const u8,
    parameters_len: usize,
    changes_out: *mut u64,
) -> u32 {
    use scatto_abi::sqlite::*;
    if handle.0 == 0 {
        return SQLITE_STATUS_INVALID_HANDLE;
    }
    if changes_out.is_null() || (parameters_len != 0 && parameters.is_null()) {
        return SQLITE_STATUS_INVALID_ARGUMENT;
    }
    if parameters_len > SQLITE_MAX_TRANSFER_BYTES {
        return SQLITE_STATUS_LIMIT;
    }
    // SAFETY: pointer and bounded length are validated. The decoder owns the
    // resulting values before any SQLite operation begins.
    let bytes = if parameters_len == 0 {
        Vec::new()
    } else {
        unsafe { slice::from_raw_parts(parameters, parameters_len) }.to_vec()
    };
    let values = match decode_values(&bytes) {
        Ok(values) => values,
        Err(status) => return status,
    };
    match catch_unwind(AssertUnwindSafe(|| {
        with_ffi_statement(handle, |database, sql| {
            database.statement_execute(sql, &values)
        })
        .map(|changes| {
            // SAFETY: output is non-null and writable by the ABI contract.
            unsafe { changes_out.write(u64::try_from(changes).unwrap_or(u64::MAX)) };
        })
    })) {
        Ok(result) => ffi_status(result),
        Err(_) => SQLITE_STATUS_PANIC,
    }
}

/// Queries one registered read-only statement into an adapter-owned buffer.
///
/// # Safety
///
/// For nonzero `parameters_len`, `parameters` must point to a readable slice
/// for this synchronous call. Both output pointers must be writable. On
/// success the buffer must be released with `scatto_sqlite_adapter_free_buffer`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn scatto_sqlite_adapter_statement_query(
    handle: scatto_abi::sqlite::SqliteStatementHandle,
    parameters: *const u8,
    parameters_len: usize,
    buffer_out: *mut *mut u8,
    length_out: *mut usize,
) -> u32 {
    use scatto_abi::sqlite::*;
    if handle.0 == 0 {
        return SQLITE_STATUS_INVALID_HANDLE;
    }
    if buffer_out.is_null() || length_out.is_null() || (parameters_len != 0 && parameters.is_null())
    {
        return SQLITE_STATUS_INVALID_ARGUMENT;
    }
    if parameters_len > SQLITE_MAX_TRANSFER_BYTES {
        return SQLITE_STATUS_LIMIT;
    }
    // SAFETY: pointer and bounded length are validated. The decoder owns the
    // resulting values before any SQLite operation begins.
    let bytes = if parameters_len == 0 {
        Vec::new()
    } else {
        unsafe { slice::from_raw_parts(parameters, parameters_len) }.to_vec()
    };
    let values = match decode_values(&bytes) {
        Ok(values) => values,
        Err(status) => return status,
    };
    match catch_unwind(AssertUnwindSafe(|| {
        let query = with_ffi_statement(handle, |database, sql| database.query(sql, &values))?;
        let encoded = encode_query_result(&query)?;
        let mut boxed = encoded.into_boxed_slice();
        let length = boxed.len();
        let pointer = boxed.as_mut_ptr();
        std::mem::forget(boxed);
        // SAFETY: output pointers are non-null and writable by the caller.
        unsafe {
            buffer_out.write(pointer);
            length_out.write(length);
        }
        Ok(())
    })) {
        Ok(result) => ffi_status(result),
        Err(_) => SQLITE_STATUS_PANIC,
    }
}

/// Queries a registered statement for one integer cell using two integer
/// bindings, returning the scalar directly without an adapter-owned row buffer.
///
/// # Safety
/// A null `value_out` is rejected. Otherwise it must point to properly aligned,
/// writable storage for one `i64` for the duration of the call. The opaque
/// handle is checked against the registry before SQLite is accessed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn scatto_sqlite_adapter_statement_query_int2(
    handle: scatto_abi::sqlite::SqliteStatementHandle,
    first: i64,
    second: i64,
    value_out: *mut i64,
) -> u32 {
    use scatto_abi::sqlite::*;
    if handle.0 == 0 {
        return SQLITE_STATUS_INVALID_HANDLE;
    }
    if value_out.is_null() {
        return SQLITE_STATUS_INVALID_ARGUMENT;
    }
    match catch_unwind(AssertUnwindSafe(|| {
        with_ffi_statement(handle, |database, sql| {
            database.query_int2(sql, first, second)
        })
        .map(|value| {
            // SAFETY: output pointer is non-null and writable by ABI contract.
            unsafe { value_out.write(value) };
        })
    })) {
        Ok(result) => ffi_status(result),
        Err(_) => SQLITE_STATUS_PANIC,
    }
}

/// Executes one prepared SQL statement using copied, typed parameters.
///
/// # Safety
///
/// For nonzero lengths, SQL and parameter pointers must each reference a live
/// byte range of the stated size. `changes_out` must be writable. Inputs are
/// fully copied before SQLite is called.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn scatto_sqlite_adapter_execute(
    handle: scatto_abi::sqlite::SqliteHandle,
    sql: *const u8,
    sql_len: usize,
    parameters: *const u8,
    parameters_len: usize,
    changes_out: *mut u64,
) -> u32 {
    use scatto_abi::sqlite::*;
    if sql.is_null() || changes_out.is_null() || (parameters_len != 0 && parameters.is_null()) {
        return SQLITE_STATUS_INVALID_ARGUMENT;
    }
    if sql_len == 0 || sql_len > SQLITE_MAX_SQL_BYTES || parameters_len > SQLITE_MAX_TRANSFER_BYTES
    {
        return SQLITE_STATUS_LIMIT;
    }
    // SAFETY: non-null pointers and bounded lengths were checked above;
    // these slices are immediately copied and never retained.
    let sql_bytes = unsafe { slice::from_raw_parts(sql, sql_len) }.to_vec();
    let parameter_bytes = if parameters_len == 0 {
        Vec::new()
    } else {
        // SAFETY: checked above with the same bounded slice contract.
        unsafe { slice::from_raw_parts(parameters, parameters_len) }.to_vec()
    };
    let sql = match str::from_utf8(&sql_bytes) {
        Ok(sql) => sql.to_owned(),
        Err(_) => return SQLITE_STATUS_INVALID_UTF8,
    };
    let values = match decode_values(&parameter_bytes) {
        Ok(values) => values,
        Err(status) => return status,
    };
    let result = catch_unwind(AssertUnwindSafe(|| {
        with_ffi_database(handle, |database| {
            let changes = database.execute(&sql, &values)?;
            // SAFETY: output pointer is non-null and writable by caller contract.
            unsafe { changes_out.write(u64::try_from(changes).unwrap_or(u64::MAX)) };
            Ok(())
        })
    }));
    match result {
        Ok(result) => ffi_status(result),
        Err(_) => SQLITE_STATUS_PANIC,
    }
}

/// Runs a prepared read-only query and returns one adapter-owned copied buffer.
///
/// # Safety
///
/// `sql` must be non-null and point to `sql_len` readable bytes that remain
/// alive and immutable for the duration of this call. `sql_len` must be in
/// `1..=SQLITE_MAX_SQL_BYTES`. When `parameters_len` is nonzero, `parameters`
/// must point to that many readable bytes, alive and immutable for this call;
/// otherwise it may be null. `parameters_len` must not exceed
/// `SQLITE_MAX_TRANSFER_BYTES`. `buffer_out` and `length_out` must be writable.
/// On success the returned buffer must be released with
/// `scatto_sqlite_adapter_free_buffer`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn scatto_sqlite_adapter_query(
    handle: scatto_abi::sqlite::SqliteHandle,
    sql: *const u8,
    sql_len: usize,
    parameters: *const u8,
    parameters_len: usize,
    buffer_out: *mut *mut u8,
    length_out: *mut usize,
) -> u32 {
    use scatto_abi::sqlite::*;
    if sql.is_null()
        || buffer_out.is_null()
        || length_out.is_null()
        || (parameters_len != 0 && parameters.is_null())
    {
        return SQLITE_STATUS_INVALID_ARGUMENT;
    }
    if sql_len == 0 || sql_len > SQLITE_MAX_SQL_BYTES || parameters_len > SQLITE_MAX_TRANSFER_BYTES
    {
        return SQLITE_STATUS_LIMIT;
    }
    // SAFETY: non-null pointer and bounded length were checked above; the C
    // caller guarantees the SQL bytes stay readable and immutable through
    // this synchronous call. The borrowed string is never retained.
    let sql_bytes = unsafe { slice::from_raw_parts(sql, sql_len) };
    let parameter_bytes = if parameters_len == 0 {
        Vec::new()
    } else {
        // SAFETY: checked above with the same bounded slice contract.
        unsafe { slice::from_raw_parts(parameters, parameters_len) }.to_vec()
    };
    let sql = match str::from_utf8(sql_bytes) {
        Ok(sql) => sql,
        Err(_) => return SQLITE_STATUS_INVALID_UTF8,
    };
    let values = match decode_values(&parameter_bytes) {
        Ok(values) => values,
        Err(status) => return status,
    };
    let result = catch_unwind(AssertUnwindSafe(|| {
        let query = with_ffi_database(handle, |database| database.query(sql, &values))?;
        let encoded = encode_query_result(&query)?;
        let mut boxed = encoded.into_boxed_slice();
        let length = boxed.len();
        let pointer = boxed.as_mut_ptr();
        std::mem::forget(boxed);
        // SAFETY: outputs are non-null and writable by caller contract.
        unsafe {
            buffer_out.write(pointer);
            length_out.write(length);
        }
        Ok(())
    }));
    match result {
        Ok(result) => ffi_status(result),
        Err(_) => SQLITE_STATUS_PANIC,
    }
}

/// Returns the first row's single INTEGER column without encoding a result buffer.
///
/// # Safety
///
/// `sql` must be non-null and point to `sql_len` readable bytes that remain
/// alive and immutable for the duration of this call. `sql_len` must be in
/// `1..=SQLITE_MAX_SQL_BYTES`. When `parameters_len` is nonzero, `parameters`
/// must point to that many readable bytes, alive and immutable for this call;
/// otherwise it may be null. `parameters_len` must not exceed
/// `SQLITE_MAX_TRANSFER_BYTES`. `value_out` must be writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn scatto_sqlite_adapter_query_int(
    handle: scatto_abi::sqlite::SqliteHandle,
    sql: *const u8,
    sql_len: usize,
    parameters: *const u8,
    parameters_len: usize,
    value_out: *mut i64,
) -> u32 {
    use scatto_abi::sqlite::*;
    if sql.is_null() || value_out.is_null() || (parameters_len != 0 && parameters.is_null()) {
        return SQLITE_STATUS_INVALID_ARGUMENT;
    }
    if sql_len == 0 || sql_len > SQLITE_MAX_SQL_BYTES || parameters_len > SQLITE_MAX_TRANSFER_BYTES
    {
        return SQLITE_STATUS_LIMIT;
    }
    // SAFETY: non-null pointer and bounded length were checked above; the C
    // caller guarantees the SQL bytes stay readable and immutable through
    // this synchronous call. The borrowed string is never retained.
    let sql_bytes = unsafe { slice::from_raw_parts(sql, sql_len) };
    let parameter_bytes = if parameters_len == 0 {
        Vec::new()
    } else {
        // SAFETY: checked above with the same bounded slice contract.
        unsafe { slice::from_raw_parts(parameters, parameters_len) }.to_vec()
    };
    let sql = match str::from_utf8(sql_bytes) {
        Ok(sql) => sql,
        Err(_) => return SQLITE_STATUS_INVALID_UTF8,
    };
    let values = match decode_values(&parameter_bytes) {
        Ok(values) => values,
        Err(status) => return status,
    };
    let result = catch_unwind(AssertUnwindSafe(|| {
        let value = with_ffi_database(handle, |database| database.query_int(sql, &values))?;
        // SAFETY: output is non-null and writable by caller contract.
        unsafe { value_out.write(value) };
        Ok(())
    }));
    match result {
        Ok(result) => ffi_status(result),
        Err(_) => SQLITE_STATUS_PANIC,
    }
}

/// Returns the first row's single INTEGER column, binding two INTEGER values
/// directly without encoding a parameter array.
///
/// # Safety
///
/// `sql` must be non-null and point to `sql_len` readable bytes that remain
/// alive and immutable for the duration of this call. `sql_len` must be in
/// `1..=SQLITE_MAX_SQL_BYTES`. `value_out` must be writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn scatto_sqlite_adapter_query_int2(
    handle: scatto_abi::sqlite::SqliteHandle,
    sql: *const u8,
    sql_len: usize,
    first: i64,
    second: i64,
    value_out: *mut i64,
) -> u32 {
    use scatto_abi::sqlite::*;
    if sql.is_null() || value_out.is_null() {
        return SQLITE_STATUS_INVALID_ARGUMENT;
    }
    if sql_len == 0 || sql_len > SQLITE_MAX_SQL_BYTES {
        return SQLITE_STATUS_LIMIT;
    }
    // SAFETY: pointer is non-null and SQL size is bounded; the caller keeps the
    // byte range immutable and live for this synchronous call. The adapter
    // does not retain a pointer into the caller's buffer.
    let sql_bytes = unsafe { slice::from_raw_parts(sql, sql_len) };
    let sql = match str::from_utf8(sql_bytes) {
        Ok(sql) => sql,
        Err(_) => return SQLITE_STATUS_INVALID_UTF8,
    };
    let result = catch_unwind(AssertUnwindSafe(|| {
        let value = with_ffi_database(handle, |database| database.query_int2(sql, first, second))?;
        // SAFETY: output is non-null and writable by caller contract.
        unsafe { value_out.write(value) };
        Ok(())
    }));
    match result {
        Ok(result) => ffi_status(result),
        Err(_) => SQLITE_STATUS_PANIC,
    }
}

/// Frees a buffer returned by the query ABI, requiring its exact length.
///
/// # Safety
///
/// `buffer` must be a live pointer returned by this adapter's query function
/// with the same `length`, and it must not have been freed already.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn scatto_sqlite_adapter_free_buffer(buffer: *mut u8, length: usize) {
    if buffer.is_null() || length > scatto_abi::sqlite::SQLITE_MAX_TRANSFER_BYTES {
        return;
    }
    // SAFETY: only query returns this pointer; it was allocated from a boxed
    // slice whose length is returned unchanged. Double-free is caller UB.
    unsafe {
        drop(Box::from_raw(std::ptr::slice_from_raw_parts_mut(
            buffer, length,
        )))
    };
}

fn decode_values(bytes: &[u8]) -> Result<Vec<Value>, u32> {
    use scatto_abi::sqlite::*;
    let mut cursor = 0usize;
    let mut values = Vec::new();
    while cursor < bytes.len() {
        if values.len() >= SQLITE_MAX_PARAMETERS {
            return Err(SQLITE_STATUS_LIMIT);
        }
        let header_end = cursor
            .checked_add(SQLITE_VALUE_RECORD_HEADER_SIZE)
            .ok_or(SQLITE_STATUS_INVALID_ARGUMENT)?;
        let header = bytes
            .get(cursor..header_end)
            .ok_or(SQLITE_STATUS_INVALID_ARGUMENT)?;
        let tag = u32::from_le_bytes(
            header[0..4]
                .try_into()
                .map_err(|_| SQLITE_STATUS_INVALID_ARGUMENT)?,
        );
        let length = usize::try_from(u32::from_le_bytes(
            header[4..8]
                .try_into()
                .map_err(|_| SQLITE_STATUS_INVALID_ARGUMENT)?,
        ))
        .map_err(|_| SQLITE_STATUS_INVALID_ARGUMENT)?;
        if length > SQLITE_MAX_CELL_BYTES {
            return Err(SQLITE_STATUS_LIMIT);
        }
        let end = header_end
            .checked_add(length)
            .ok_or(SQLITE_STATUS_INVALID_ARGUMENT)?;
        let payload = bytes
            .get(header_end..end)
            .ok_or(SQLITE_STATUS_INVALID_ARGUMENT)?;
        let value = match tag {
            SQLITE_VALUE_NULL if length == 0 => Value::Null,
            SQLITE_VALUE_INT if length == 8 => Value::Int(i64::from_le_bytes(
                payload
                    .try_into()
                    .map_err(|_| SQLITE_STATUS_INVALID_ARGUMENT)?,
            )),
            SQLITE_VALUE_FLOAT if length == 8 => {
                let value = f64::from_le_bytes(
                    payload
                        .try_into()
                        .map_err(|_| SQLITE_STATUS_INVALID_ARGUMENT)?,
                );
                if !value.is_finite() {
                    return Err(SQLITE_STATUS_TYPE);
                }
                Value::Float(value)
            }
            SQLITE_VALUE_TEXT => Value::Text(
                str::from_utf8(payload)
                    .map_err(|_| SQLITE_STATUS_INVALID_UTF8)?
                    .to_owned(),
            ),
            SQLITE_VALUE_BLOB => Value::Blob(payload.to_vec()),
            SQLITE_VALUE_BOOL if length == 1 => match payload[0] {
                0 => Value::Bool(false),
                1 => Value::Bool(true),
                _ => return Err(SQLITE_STATUS_TYPE),
            },
            _ => return Err(SQLITE_STATUS_INVALID_ARGUMENT),
        };
        values.push(value);
        cursor = end;
    }
    Ok(values)
}

fn encode_value(value: &Value, output: &mut Vec<u8>) -> Result<(), Error> {
    use scatto_abi::sqlite::*;
    let (tag, payload) = match value {
        Value::Null => (SQLITE_VALUE_NULL, Vec::new()),
        Value::Int(value) => (SQLITE_VALUE_INT, value.to_le_bytes().to_vec()),
        Value::Float(value) if value.is_finite() => {
            (SQLITE_VALUE_FLOAT, value.to_le_bytes().to_vec())
        }
        Value::Float(_) => {
            return Err(Error::new(
                ErrorKind::TypeMismatch,
                "non-finite SQLite float",
            ));
        }
        Value::Text(value) => (SQLITE_VALUE_TEXT, value.as_bytes().to_vec()),
        Value::Blob(value) => (SQLITE_VALUE_BLOB, value.clone()),
        Value::Bool(value) => (SQLITE_VALUE_BOOL, vec![u8::from(*value)]),
    };
    let length = u32::try_from(payload.len()).map_err(|_| {
        Error::new(
            ErrorKind::ResultLimit,
            "SQLite value exceeds ABI record limit",
        )
    })?;
    let record_len = SQLITE_VALUE_RECORD_HEADER_SIZE
        .checked_add(payload.len())
        .and_then(|length| output.len().checked_add(length))
        .ok_or_else(|| Error::new(ErrorKind::ResultLimit, "SQLite result size overflow"))?;
    if record_len > SQLITE_MAX_TRANSFER_BYTES {
        return Err(Error::new(
            ErrorKind::ResultLimit,
            "SQLite query result exceeds ABI transfer limit",
        ));
    }
    output.extend_from_slice(&tag.to_le_bytes());
    output.extend_from_slice(&length.to_le_bytes());
    output.extend_from_slice(&payload);
    Ok(())
}

fn encode_query_result(result: &QueryResult) -> Result<Vec<u8>, Error> {
    use scatto_abi::sqlite::*;
    if result.columns.len() > SQLITE_MAX_COLUMNS || result.rows.len() > SQLITE_MAX_ROWS {
        return Err(Error::new(
            ErrorKind::ResultLimit,
            "SQLite query shape exceeds ABI limits",
        ));
    }
    let mut output = Vec::new();
    output.extend_from_slice(
        &u32::try_from(result.columns.len())
            .map_err(|_| Error::new(ErrorKind::ResultLimit, "too many SQLite columns"))?
            .to_le_bytes(),
    );
    output.extend_from_slice(
        &u32::try_from(result.rows.len())
            .map_err(|_| Error::new(ErrorKind::ResultLimit, "too many SQLite rows"))?
            .to_le_bytes(),
    );
    for column in &result.columns {
        if column.len() > SQLITE_MAX_CELL_BYTES {
            return Err(Error::new(
                ErrorKind::ResultLimit,
                "SQLite column name too large",
            ));
        }
        let length = u32::try_from(column.len())
            .map_err(|_| Error::new(ErrorKind::ResultLimit, "SQLite column name too large"))?;
        let next_len = output
            .len()
            .checked_add(4)
            .and_then(|len| len.checked_add(column.len()))
            .ok_or_else(|| Error::new(ErrorKind::ResultLimit, "SQLite result size overflow"))?;
        if next_len > SQLITE_MAX_TRANSFER_BYTES {
            return Err(Error::new(
                ErrorKind::ResultLimit,
                "SQLite query result exceeds ABI transfer limit",
            ));
        }
        output.extend_from_slice(&length.to_le_bytes());
        output.extend_from_slice(column.as_bytes());
    }
    for row in &result.rows {
        if row.len() != result.columns.len() {
            return Err(Error::new(
                ErrorKind::Sqlite,
                "SQLite result row width mismatch",
            ));
        }
        for value in row {
            encode_value(value, &mut output)?;
        }
    }
    if output.len() > SQLITE_MAX_TRANSFER_BYTES {
        return Err(Error::new(
            ErrorKind::ResultLimit,
            "SQLite query result exceeds ABI transfer limit",
        ));
    }
    Ok(output)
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
            OpenMode::ReadOnly => {
                OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW
            }
            OpenMode::ReadWrite => {
                OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW
            }
            OpenMode::Create => {
                OpenFlags::SQLITE_OPEN_READ_WRITE
                    | OpenFlags::SQLITE_OPEN_CREATE
                    | OpenFlags::SQLITE_OPEN_NOFOLLOW
            }
        };
        let mut connection = SqliteConnection::open_with_flags(path, flags)?;
        connection.set_prepared_statement_cache_capacity(STATEMENT_CACHE_CAPACITY);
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
        let changed = if sql == sql.trim() {
            self.connection
                .prepare_cached(sql)?
                .execute(rusqlite::params_from_iter(values))?
        } else {
            self.connection
                .prepare(sql)?
                .execute(rusqlite::params_from_iter(values))?
        };
        Ok(changed)
    }

    fn statement_execute(&self, sql: &str, parameters: &[Value]) -> Result<usize, Error> {
        validate_request(sql, parameters)?;
        if sql == sql.trim() {
            let mut statement = self.connection.prepare_cached(sql)?;
            execute_with_statement(&mut statement, parameters)
        } else {
            let mut statement = self.connection.prepare(sql)?;
            execute_with_statement(&mut statement, parameters)
        }
    }

    fn validate_statement(&self, sql: &str) -> Result<(), Error> {
        validate_request(sql, &[])?;
        if sql == sql.trim() {
            drop(self.connection.prepare_cached(sql)?);
        } else {
            drop(self.connection.prepare(sql)?);
        }
        Ok(())
    }

    pub fn query(&self, sql: &str, parameters: &[Value]) -> Result<QueryResult, Error> {
        validate_request(sql, parameters)?;
        query_on(&self.connection, sql, parameters)
    }

    /// Returns the first row's single INTEGER column without materializing a
    /// query-result buffer. Further rows are intentionally ignored.
    pub fn query_int(&self, sql: &str, parameters: &[Value]) -> Result<i64, Error> {
        validate_request(sql, parameters)?;
        query_int_on(&self.connection, sql, parameters)
    }

    /// Returns one integer cell using two integer bindings without a temporary
    /// `Value` array or encoded parameter buffer.
    pub fn query_int2(&self, sql: &str, first: i64, second: i64) -> Result<i64, Error> {
        validate_request(sql, &[])?;
        query_int2_on(&self.connection, sql, first, second)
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

    fn begin_source_transaction(&mut self) -> Result<(), Error> {
        if !self.connection.is_autocommit() {
            return Err(transaction_already_active());
        }
        let _permit = TransactionControlPermit::new(Arc::clone(&self.transaction_control_allowed));
        self.connection.execute_batch("BEGIN DEFERRED")?;
        if self.connection.is_autocommit() {
            return Err(Error::new(
                ErrorKind::Sqlite,
                "SQLite did not enter transaction mode",
            ));
        }
        Ok(())
    }

    fn commit_source_transaction(&mut self) -> Result<(), Error> {
        if self.connection.is_autocommit() {
            return Err(transaction_finished());
        }
        let _permit = TransactionControlPermit::new(Arc::clone(&self.transaction_control_allowed));
        self.connection.execute_batch("COMMIT")?;
        if !self.connection.is_autocommit() {
            return Err(Error::new(
                ErrorKind::Sqlite,
                "SQLite commit left the transaction active",
            ));
        }
        Ok(())
    }

    fn rollback_source_transaction(&mut self) -> Result<(), Error> {
        if self.connection.is_autocommit() {
            return Err(transaction_finished());
        }
        let _permit = TransactionControlPermit::new(Arc::clone(&self.transaction_control_allowed));
        self.connection.execute_batch("ROLLBACK")?;
        if !self.connection.is_autocommit() {
            return Err(Error::new(
                ErrorKind::Sqlite,
                "SQLite rollback left the transaction active",
            ));
        }
        Ok(())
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

fn execute_with_statement(
    statement: &mut rusqlite::Statement<'_>,
    parameters: &[Value],
) -> Result<usize, Error> {
    if statement.parameter_count() != parameters.len() {
        return Err(Error::new(
            ErrorKind::InvalidLimit,
            "statement parameter count is invalid",
        ));
    }
    let values = bind_values(parameters);
    Ok(statement.execute(rusqlite::params_from_iter(values))?)
}

fn query_on(
    connection: &SqliteConnection,
    sql: &str,
    parameters: &[Value],
) -> Result<QueryResult, Error> {
    if sql == sql.trim() {
        let mut statement = connection.prepare_cached(sql)?;
        query_with_statement(&mut statement, parameters)
    } else {
        let mut statement = connection.prepare(sql)?;
        query_with_statement(&mut statement, parameters)
    }
}

fn query_with_statement(
    statement: &mut rusqlite::Statement<'_>,
    parameters: &[Value],
) -> Result<QueryResult, Error> {
    let values = bind_values(parameters);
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

    let mut rows = statement.query(rusqlite::params_from_iter(values))?;
    // SQLite may auto-reprepare a cached statement on the first step after a
    // schema change. Read metadata after stepping so the output buffer matches
    // the actual row width rather than the stale pre-step column count.
    let first_row = rows.next()?;
    let (columns, first_row) = match first_row {
        Some(row) => {
            let active_statement = row.as_ref();
            if active_statement.column_count() > MAX_COLUMNS {
                return Err(Error::new(
                    ErrorKind::InvalidLimit,
                    "query column count is invalid",
                ));
            }
            let columns = active_statement
                .column_names()
                .map(str::to_owned)
                .collect::<Vec<_>>();
            (columns, Some(row))
        }
        None => {
            // rusqlite resets Rows and clears its statement reference at DONE.
            // The prepared Statement retains refreshed metadata after the step.
            drop(rows);
            if statement.column_count() > MAX_COLUMNS {
                return Err(Error::new(
                    ErrorKind::InvalidLimit,
                    "query column count is invalid",
                ));
            }
            let columns = statement
                .column_names()
                .map(str::to_owned)
                .collect::<Vec<_>>();
            let transfer_bytes = columns.iter().map(String::len).sum::<usize>();
            if transfer_bytes > MAX_TRANSFER_BYTES {
                return Err(Error::new(
                    ErrorKind::ResultLimit,
                    "query column names exceed 64 MiB in total",
                ));
            }
            return Ok(QueryResult {
                columns,
                rows: Vec::new(),
            });
        }
    };
    if columns.len() > MAX_COLUMNS {
        return Err(Error::new(
            ErrorKind::InvalidLimit,
            "query column count is invalid",
        ));
    }
    let mut transfer_bytes = columns.iter().map(String::len).sum::<usize>();
    if transfer_bytes > MAX_TRANSFER_BYTES {
        return Err(Error::new(
            ErrorKind::ResultLimit,
            "query column names exceed 64 MiB in total",
        ));
    }
    let mut result = QueryResult {
        columns,
        rows: Vec::new(),
    };
    if let Some(row) = first_row {
        result
            .rows
            .push(read_query_row(row, &result.columns, &mut transfer_bytes)?);
    }
    while let Some(row) = rows.next()? {
        if result.rows.len() == MAX_ROWS {
            return Err(Error::new(
                ErrorKind::ResultLimit,
                "query exceeds 10000 rows",
            ));
        }
        result
            .rows
            .push(read_query_row(row, &result.columns, &mut transfer_bytes)?);
    }
    Ok(result)
}

fn read_query_row(
    row: &rusqlite::Row<'_>,
    columns: &[String],
    transfer_bytes: &mut usize,
) -> Result<Vec<Value>, Error> {
    let mut values = Vec::with_capacity(columns.len());
    for index in 0..columns.len() {
        let raw = row.get_ref(index)?;
        *transfer_bytes = transfer_bytes.saturating_add(value_ref_size(raw));
        if *transfer_bytes > MAX_TRANSFER_BYTES {
            return Err(Error::new(
                ErrorKind::ResultLimit,
                "query result exceeds 64 MiB in total",
            ));
        }
        values.push(read_value(raw)?);
    }
    Ok(values)
}

fn query_int_on(
    connection: &SqliteConnection,
    sql: &str,
    parameters: &[Value],
) -> Result<i64, Error> {
    let values = bind_values(parameters);
    // rusqlite keys cached statements by `sql.trim()`. Only cache already-
    // trimmed input so distinct SQL strings never alias in the cache.
    if sql == sql.trim() {
        let mut statement = connection.prepare_cached(sql)?;
        query_int_with_statement(&mut statement, parameters, values)
    } else {
        let mut statement = connection.prepare(sql)?;
        query_int_with_statement(&mut statement, parameters, values)
    }
}

fn query_int2_on(
    connection: &SqliteConnection,
    sql: &str,
    first: i64,
    second: i64,
) -> Result<i64, Error> {
    // Keep the exact-SQL cache policy used by query_int. rusqlite trims cache
    // keys, so only already-trimmed SQL can use the cache without aliasing.
    if sql == sql.trim() {
        let mut statement = connection.prepare_cached(sql)?;
        query_int2_with_statement(&mut statement, first, second)
    } else {
        let mut statement = connection.prepare(sql)?;
        query_int2_with_statement(&mut statement, first, second)
    }
}

fn query_int2_with_statement(
    statement: &mut rusqlite::Statement<'_>,
    first: i64,
    second: i64,
) -> Result<i64, Error> {
    if !statement.readonly() {
        return Err(Error::new(
            ErrorKind::Sqlite,
            "query_int2 accepts read-only SQL statements",
        ));
    }
    if statement.column_count() != 1 {
        return Err(Error::new(
            ErrorKind::TypeMismatch,
            "query_int2 requires exactly one output column",
        ));
    }
    if statement.parameter_count() != 2 {
        return Err(Error::new(
            ErrorKind::InvalidLimit,
            "query_int2 requires exactly two parameters",
        ));
    }
    let mut rows = statement.query(rusqlite::params![first, second])?;
    match rows.next()? {
        Some(row) => {
            if row.as_ref().column_count() != 1 {
                return Err(Error::new(
                    ErrorKind::TypeMismatch,
                    "query_int2 requires exactly one output column",
                ));
            }
            match row.get_ref(0)? {
                ValueRef::Integer(value) => Ok(value),
                _ => Err(Error::new(
                    ErrorKind::TypeMismatch,
                    "query_int2 result column must have SQLite INTEGER storage class",
                )),
            }
        }
        None => {
            // Rows clears its statement reference on SQLITE_DONE; inspect the
            // statement itself, whose metadata reflects any auto-reprepare.
            drop(rows);
            if statement.column_count() != 1 {
                return Err(Error::new(
                    ErrorKind::TypeMismatch,
                    "query_int2 requires exactly one output column",
                ));
            }
            Err(Error::new(
                ErrorKind::NotFound,
                "query_int2 returned no rows",
            ))
        }
    }
}

fn query_int_with_statement(
    statement: &mut rusqlite::Statement<'_>,
    parameters: &[Value],
    values: Vec<SqliteValue>,
) -> Result<i64, Error> {
    if !statement.readonly() {
        return Err(Error::new(
            ErrorKind::Sqlite,
            "query_int accepts read-only SQL statements",
        ));
    }
    if statement.column_count() != 1 {
        return Err(Error::new(
            ErrorKind::TypeMismatch,
            "query_int requires exactly one output column",
        ));
    }
    if statement.parameter_count() != parameters.len() {
        return Err(Error::new(
            ErrorKind::InvalidLimit,
            "query_int parameter count is invalid",
        ));
    }
    let mut rows = statement.query(rusqlite::params_from_iter(values))?;
    match rows.next()? {
        Some(row) => {
            if row.as_ref().column_count() != 1 {
                return Err(Error::new(
                    ErrorKind::TypeMismatch,
                    "query_int requires exactly one output column",
                ));
            }
            match row.get_ref(0)? {
                ValueRef::Integer(value) => Ok(value),
                _ => Err(Error::new(
                    ErrorKind::TypeMismatch,
                    "query_int result column must have SQLite INTEGER storage class",
                )),
            }
        }
        None => {
            // Rows clears its statement reference on SQLITE_DONE; inspect the
            // statement itself, whose metadata reflects any auto-reprepare.
            drop(rows);
            if statement.column_count() != 1 {
                return Err(Error::new(
                    ErrorKind::TypeMismatch,
                    "query_int requires exactly one output column",
                ));
            }
            Err(Error::new(
                ErrorKind::NotFound,
                "query_int returned no rows",
            ))
        }
    }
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
    use std::cell::Cell;
    use std::fs;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    fn clear_thread_handle_cache() {
        FFI_HANDLE_CACHE.with(|cache| *cache.borrow_mut() = None);
    }

    #[test]
    fn ffi_handle_cache_toggle_defaults_off_and_requires_explicit_opt_in() {
        for value in [None, Some(""), Some("0"), Some(" OFF "), Some("False")] {
            assert!(!ffi_handle_cache_enabled_from(value), "value {value:?}");
        }
        for value in [Some("on"), Some("1"), Some("true")] {
            assert!(ffi_handle_cache_enabled_from(value), "value {value:?}");
        }
    }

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

    fn insert_test_connection(
        registry: &mut ConnectionRegistry,
    ) -> (TestDatabase, ConnectionHandle) {
        let mut fixture = TestDatabase::new();
        let database = fixture.database.take().expect("fixture database");
        let handle = registry
            .insert(database)
            .expect("register fixture database");
        (fixture, handle)
    }

    #[test]
    fn ffi_handle_cache_hits_same_handle_and_misses_different_handle() {
        clear_thread_handle_cache();
        let mut registry = ConnectionRegistry::new().expect("create registry");
        let (_first_fixture, first) = insert_test_connection(&mut registry);
        let (_second_fixture, second) = insert_test_connection(&mut registry);
        let first = first.to_abi();
        let second = second.to_abi();
        let lookups = Cell::new(0);

        for handle in [first, first, second, second] {
            let _connection = cached_ffi_connection(handle, true, || {
                lookups.set(lookups.get() + 1);
                let decoded = registry.decode_abi_handle(handle)?;
                registry.database_shared(decoded)
            })
            .expect("resolve cached connection");
        }

        assert_eq!(lookups.get(), 2);
        clear_thread_handle_cache();
    }

    #[test]
    fn ffi_handle_cache_rejects_closed_stale_and_reused_generation() {
        clear_thread_handle_cache();
        let mut registry = ConnectionRegistry::new().expect("create registry");
        let (_first_fixture, first) = insert_test_connection(&mut registry);
        let stale = first.to_abi();
        let lookups = Cell::new(0);

        let cached = cached_ffi_connection(stale, true, || {
            lookups.set(lookups.get() + 1);
            registry.database_shared(first)
        })
        .expect("prime cache");
        registry.close(first).expect("close cached handle");
        assert_eq!(
            with_locked_ffi_database(cached, |_| Ok(()))
                .unwrap_err()
                .kind(),
            ErrorKind::InvalidHandle
        );

        let (_second_fixture, second) = insert_test_connection(&mut registry);
        assert_eq!(first.slot, second.slot, "slot should be reused");
        assert_ne!(first.generation, second.generation);
        let current = second.to_abi();
        let _current_connection = cached_ffi_connection(current, true, || {
            lookups.set(lookups.get() + 1);
            registry.database_shared(second)
        })
        .expect("new generation resolves on cache miss");

        let stale_result = cached_ffi_connection(stale, true, || {
            lookups.set(lookups.get() + 1);
            registry.database_shared(first)
        });
        assert_eq!(
            stale_result.err().expect("stale handle is rejected").kind(),
            ErrorKind::InvalidHandle
        );
        assert_eq!(lookups.get(), 3);
        clear_thread_handle_cache();
    }

    #[test]
    fn disabled_ffi_handle_cache_always_uses_registry_resolver() {
        clear_thread_handle_cache();
        let mut registry = ConnectionRegistry::new().expect("create registry");
        let (_fixture, handle) = insert_test_connection(&mut registry);
        let handle = handle.to_abi();
        let lookups = Cell::new(0);

        for _ in 0..2 {
            let _connection = cached_ffi_connection(handle, false, || {
                lookups.set(lookups.get() + 1);
                registry.database_shared(registry.decode_abi_handle(handle)?)
            })
            .expect("resolve with cache disabled");
        }

        assert_eq!(lookups.get(), 2);
        clear_thread_handle_cache();
    }

    #[test]
    fn ffi_handle_cache_is_cold_on_each_thread() {
        clear_thread_handle_cache();
        let mut registry = ConnectionRegistry::new().expect("create registry");
        let (_fixture, handle) = insert_test_connection(&mut registry);
        let handle = handle.to_abi();
        let connection = cached_ffi_connection(handle, true, || {
            registry.database_shared(registry.decode_abi_handle(handle)?)
        })
        .expect("prime main-thread cache");
        let lookups = Arc::new(AtomicU64::new(0));
        let thread_lookups = Arc::clone(&lookups);

        std::thread::spawn(move || {
            let _connection = cached_ffi_connection(handle, true, || {
                thread_lookups.fetch_add(1, Ordering::Relaxed);
                Ok(connection)
            })
            .expect("resolve on second thread");
        })
        .join()
        .expect("worker thread");

        assert_eq!(lookups.load(Ordering::Relaxed), 1);
        clear_thread_handle_cache();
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
    fn cached_queries_refresh_column_width_after_schema_change() {
        let fixture = TestDatabase::new();
        fixture
            .database()
            .execute("CREATE TABLE records (id INTEGER NOT NULL)", &[])
            .expect("create table");
        fixture
            .database()
            .execute("INSERT INTO records VALUES (7)", &[])
            .expect("insert row");

        let before = fixture
            .database()
            .query("SELECT * FROM records", &[])
            .expect("initial cached query");
        assert_eq!(before.columns, ["id"]);
        assert_eq!(before.rows, [[Value::Int(7)]]);
        assert_eq!(
            fixture
                .database()
                .query_int("SELECT * FROM records WHERE id = ?1", &[Value::Int(7)])
                .expect("initial scalar query"),
            7
        );
        assert_eq!(
            fixture
                .database()
                .query_int2("SELECT * FROM records WHERE id = ?1 AND ?2 = ?2", 7, 7)
                .expect("initial two-parameter scalar query"),
            7
        );

        fixture
            .database()
            .execute(
                "ALTER TABLE records ADD COLUMN label TEXT DEFAULT 'new'",
                &[],
            )
            .expect("alter table");
        let after = fixture
            .database()
            .query("SELECT * FROM records", &[])
            .expect("query after cached-statement reprepare");
        assert_eq!(after.columns, ["id", "label"]);
        assert_eq!(after.rows, [[Value::Int(7), Value::Text("new".into())]]);

        fixture
            .database()
            .query_int("SELECT * FROM records WHERE id = ?1", &[Value::Int(7)])
            .expect_err("query_int rejects width after reprepare");
        fixture
            .database()
            .query_int2("SELECT * FROM records WHERE id = ?1 AND ?2 = ?2", 7, 7)
            .expect_err("query_int2 rejects width after reprepare");
    }

    #[test]
    fn cached_scalar_queries_refresh_width_after_schema_change_with_no_rows() {
        let fixture = TestDatabase::new();
        fixture
            .database()
            .execute("CREATE TABLE records (id INTEGER NOT NULL)", &[])
            .expect("create table");
        let query_int_sql = "SELECT * FROM records WHERE id = ?1";
        let query_int2_sql = "SELECT * FROM records WHERE id = ?1 AND ?2 = ?2";
        assert_eq!(
            fixture
                .database()
                .query_int(query_int_sql, &[Value::Int(7)])
                .expect_err("no matching initial row")
                .kind(),
            ErrorKind::NotFound
        );
        assert_eq!(
            fixture
                .database()
                .query_int2(query_int2_sql, 7, 7)
                .expect_err("no matching initial row")
                .kind(),
            ErrorKind::NotFound
        );

        fixture
            .database()
            .execute("ALTER TABLE records ADD COLUMN label TEXT", &[])
            .expect("alter table");
        assert_eq!(
            fixture
                .database()
                .query_int(query_int_sql, &[Value::Int(7)])
                .expect_err("query_int checks refreshed width with no rows")
                .kind(),
            ErrorKind::TypeMismatch
        );
        assert_eq!(
            fixture
                .database()
                .query_int2(query_int2_sql, 7, 7)
                .expect_err("query_int2 checks refreshed width with no rows")
                .kind(),
            ErrorKind::TypeMismatch
        );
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
    fn prepared_statement_reuses_bindings_and_connection_close_invalidates_children() {
        let mut registry = ConnectionRegistry::new().expect("create registry");
        let (_fixture, connection) = insert_test_connection(&mut registry);
        registry
            .execute(
                connection,
                "CREATE TABLE records (id INTEGER NOT NULL, label TEXT NOT NULL)",
                &[],
            )
            .expect("create records table");

        let insert = registry
            .prepare(
                connection,
                "INSERT INTO records (id, label) VALUES (?1, ?2)",
            )
            .expect("prepare insert");
        assert_eq!(
            registry
                .statement_execute(insert, &[])
                .expect_err("wrong parameter count")
                .kind(),
            ErrorKind::InvalidLimit
        );
        for id in 0..4_i64 {
            let label = Value::Text(format!("record-{id}"));
            assert_eq!(
                registry
                    .statement_execute(insert, &[Value::Int(id), label])
                    .expect("reuse prepared insert"),
                1
            );
        }

        let select = registry
            .prepare(connection, "SELECT id, label FROM records WHERE id = ?1")
            .expect("prepare select");
        for id in 0..4_i64 {
            let rows = registry
                .statement_query(select, &[Value::Int(id)])
                .expect("reuse prepared select");
            assert_eq!(
                rows.rows,
                [[Value::Int(id), Value::Text(format!("record-{id}"))]]
            );
        }
        registry
            .close_statement(select)
            .expect("close select statement");
        assert_eq!(
            registry
                .statement_query(select, &[Value::Int(0)])
                .expect_err("closed statement is stale")
                .kind(),
            ErrorKind::Closed
        );

        let child = registry
            .prepare(connection, "SELECT ?1")
            .expect("prepare child statement");
        assert_eq!(child.slot, select.slot, "closed slot should be reused");
        assert_ne!(child.generation, select.generation);
        assert_eq!(
            registry
                .statement_query(select, &[Value::Int(1)])
                .expect_err("old generation remains closed after slot reuse")
                .kind(),
            ErrorKind::Closed
        );
        registry.close(connection).expect("close parent connection");
        assert_eq!(
            registry
                .statement_query(child, &[Value::Int(1)])
                .expect_err("parent close invalidates child statement")
                .kind(),
            ErrorKind::Closed
        );
    }

    #[test]
    fn prepared_statement_query_int2_preserves_scalar_contract_and_ownership() {
        let mut registry = ConnectionRegistry::new().expect("create registry");
        let (_fixture, connection) = insert_test_connection(&mut registry);
        let scalar = registry
            .prepare(connection, "SELECT ?1 + ?2 UNION ALL SELECT 99")
            .expect("prepare scalar query");
        assert_eq!(
            registry
                .statement_query_int2(scalar, 40, 2)
                .expect("first scalar row"),
            42
        );
        let no_rows = registry
            .prepare(connection, "SELECT ?1 + ?2 WHERE 0")
            .expect("prepare empty scalar query");
        assert_eq!(
            registry
                .statement_query_int2(no_rows, 1, 2)
                .expect_err("empty result")
                .kind(),
            ErrorKind::NotFound
        );
        let wrong_type = registry
            .prepare(connection, "SELECT CAST(?1 AS TEXT) || ?2")
            .expect("prepare text scalar query");
        assert_eq!(
            registry
                .statement_query_int2(wrong_type, 1, 2)
                .expect_err("non-integer result")
                .kind(),
            ErrorKind::TypeMismatch
        );
        let wrong_columns = registry
            .prepare(connection, "SELECT ?1, ?2")
            .expect("prepare two-column query");
        assert_eq!(
            registry
                .statement_query_int2(wrong_columns, 1, 2)
                .expect_err("two output columns")
                .kind(),
            ErrorKind::TypeMismatch
        );
        let wrong_bindings = registry
            .prepare(connection, "SELECT ?1")
            .expect("prepare one-binding query");
        assert_eq!(
            registry
                .statement_query_int2(wrong_bindings, 1, 2)
                .expect_err("wrong parameter count")
                .kind(),
            ErrorKind::InvalidLimit
        );
        registry
            .execute(
                connection,
                "CREATE TABLE scalar_writes (value INTEGER NOT NULL)",
                &[],
            )
            .expect("create write probe table");
        let write_statement = registry
            .prepare(connection, "INSERT INTO scalar_writes VALUES (?1), (?2)")
            .expect("prepare write probe");
        assert_eq!(
            registry
                .statement_query_int2(write_statement, 1, 2)
                .expect_err("scalar query rejects writes")
                .kind(),
            ErrorKind::Sqlite
        );
        assert_eq!(
            registry
                .query(connection, "SELECT count(*) FROM scalar_writes", &[])
                .expect("write query remains untouched")
                .rows,
            [[Value::Int(0)]]
        );
        registry.close_statement(scalar).expect("close scalar");
        registry
            .close_statement(write_statement)
            .expect("close write probe");
        assert_eq!(
            registry
                .statement_query_int2(scalar, 1, 2)
                .expect_err("closed statement")
                .kind(),
            ErrorKind::Closed
        );
        registry.close(connection).expect("close parent");
        assert_eq!(
            registry
                .statement_query_int2(no_rows, 1, 2)
                .expect_err("closed parent")
                .kind(),
            ErrorKind::Closed
        );
    }

    #[test]
    fn prepared_statement_resets_bindings_after_sqlite_execution_failure() {
        let mut registry = ConnectionRegistry::new().expect("create registry");
        let (_fixture, connection) = insert_test_connection(&mut registry);
        registry
            .execute(
                connection,
                "CREATE TABLE records (id INTEGER NOT NULL UNIQUE)",
                &[],
            )
            .expect("create unique records table");
        registry
            .execute(connection, "INSERT INTO records (id) VALUES (1)", &[])
            .expect("insert duplicate candidate");

        let insert = registry
            .prepare(connection, "INSERT INTO records (id) VALUES (?1)")
            .expect("prepare insert");
        assert_eq!(
            registry
                .statement_execute(insert, &[Value::Int(1)])
                .expect_err("duplicate value violates UNIQUE")
                .kind(),
            ErrorKind::Sqlite
        );
        assert_eq!(
            registry
                .statement_execute(insert, &[Value::Int(2)])
                .expect("reuse statement after SQLite error"),
            1
        );
        assert_eq!(
            registry
                .query(connection, "SELECT id FROM records ORDER BY id", &[])
                .expect("read inserted rows")
                .rows,
            [[Value::Int(1)], [Value::Int(2)]]
        );

        registry
            .close_statement(insert)
            .expect("close insert statement");
        registry.close(connection).expect("close connection");
    }

    #[test]
    fn prepare_validates_one_statement_without_executing_it() {
        let mut registry = ConnectionRegistry::new().expect("create registry");
        let (_fixture, connection) = insert_test_connection(&mut registry);
        registry
            .execute(
                connection,
                "CREATE TABLE records (id INTEGER PRIMARY KEY)",
                &[],
            )
            .expect("create records table");

        let insert = registry
            .prepare(connection, "INSERT INTO records (id) VALUES (?1)")
            .expect("prepare must validate a statement");
        let before = registry
            .query(connection, "SELECT COUNT(*) FROM records", &[])
            .expect("query before execution");
        assert_eq!(before.rows, [[Value::Int(0)]]);

        assert!(
            registry.prepare(connection, "SELECT 1; SELECT 2").is_err(),
            "one prepare call must reject SQL with a second statement"
        );
        assert_eq!(
            registry
                .statement_execute(insert, &[Value::Int(9)])
                .expect("explicit execution after prepare"),
            1
        );
        let after = registry
            .query(connection, "SELECT id FROM records", &[])
            .expect("query after explicit execution");
        assert_eq!(after.rows, [[Value::Int(9)]]);
        registry
            .close_statement(insert)
            .expect("close insert statement");
        registry.close(connection).expect("close connection");
    }

    #[test]
    fn prepared_statement_query_rejects_write_statements() {
        let mut registry = ConnectionRegistry::new().expect("create registry");
        let (_fixture, connection) = insert_test_connection(&mut registry);
        registry
            .execute(
                connection,
                "CREATE TABLE records (id INTEGER NOT NULL)",
                &[],
            )
            .expect("create records table");
        let insert = registry
            .prepare(connection, "INSERT INTO records (id) VALUES (?1)")
            .expect("prepare write statement");

        assert_eq!(
            registry
                .statement_query(insert, &[Value::Int(1)])
                .expect_err("query rejects write statement")
                .kind(),
            ErrorKind::Sqlite
        );
        registry
            .close_statement(insert)
            .expect("close write statement");
        registry.close(connection).expect("close connection");
    }

    #[test]
    fn prepared_statement_survives_sql_cache_eviction() {
        let mut registry = ConnectionRegistry::new().expect("create registry");
        let (_fixture, connection) = insert_test_connection(&mut registry);
        let statement = registry
            .prepare(connection, "SELECT ?1")
            .expect("prepare logical statement");

        for value in 0..=STATEMENT_CACHE_CAPACITY {
            let sql = format!("SELECT {value}");
            assert_eq!(
                registry
                    .query(connection, &sql, &[])
                    .expect("fill bounded rusqlite cache")
                    .rows[0][0],
                Value::Int(value as i64)
            );
        }

        assert_eq!(
            registry
                .statement_query(statement, &[Value::Int(42)])
                .expect("logical statement remains reusable after cache eviction")
                .rows,
            [[Value::Int(42)]]
        );
        registry
            .close_statement(statement)
            .expect("close logical statement");
        registry.close(connection).expect("close connection");
    }

    #[test]
    fn prepared_statement_limit_is_per_connection() {
        let mut registry = ConnectionRegistry::new().expect("create registry");
        let (_fixture, connection) = insert_test_connection(&mut registry);
        let mut statements = Vec::new();
        for _ in 0..MAX_STATEMENTS_PER_CONNECTION {
            statements.push(
                registry
                    .prepare(connection, "SELECT ?1")
                    .expect("prepare within per-connection cap"),
            );
        }
        assert_eq!(
            registry
                .prepare(connection, "SELECT ?1")
                .expect_err("enforce per-connection statement cap")
                .kind(),
            ErrorKind::HandleLimit
        );
        registry
            .close_statement(statements.remove(0))
            .expect("free one statement slot");
        let reused = registry
            .prepare(connection, "SELECT ?1")
            .expect("reuse a closed statement slot");
        assert!(statements.iter().all(|old| old.slot != reused.slot));
        for statement in statements.into_iter().chain([reused]) {
            registry
                .close_statement(statement)
                .expect("close all statement handles");
        }
        registry.close(connection).expect("close connection");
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
        let first_statement = first_registry
            .prepare(first, "SELECT 1")
            .expect("prepare owner statement");
        assert_eq!(
            second_registry
                .statement_query(first_statement, &[])
                .expect_err("foreign statement handle")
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
        first_registry
            .close_statement(first_statement)
            .expect("close owner statement");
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
                active_transaction: None,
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
        assert_eq!(
            scatto_sqlite_adapter_abi(),
            scatto_abi::sqlite::SQLITE_ADAPTER_ABI_VERSION
        );
        assert_eq!(status, scatto_abi::sqlite::SQLITE_STATUS_OK);
        assert_ne!(handle.0, 0);
        assert_ne!(handle.0 >> 32, 0);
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
    fn c_abi_distinguishes_closed_statements_from_invalid_tokens() {
        use scatto_abi::sqlite::*;

        let zero = SqliteStatementHandle::default();
        assert_eq!(
            scatto_sqlite_adapter_statement_close(zero),
            SQLITE_STATUS_INVALID_HANDLE
        );
        let mut zero_changes = 0_u64;
        // SAFETY: zero parameters are represented by null and changes is writable.
        assert_eq!(
            unsafe {
                scatto_sqlite_adapter_statement_execute(
                    zero,
                    std::ptr::null(),
                    0,
                    &mut zero_changes,
                )
            },
            SQLITE_STATUS_INVALID_HANDLE
        );
        let mut zero_buffer = std::ptr::null_mut();
        let mut zero_length = 0_usize;
        // SAFETY: zero parameters are represented by null and both outputs are writable.
        assert_eq!(
            unsafe {
                scatto_sqlite_adapter_statement_query(
                    zero,
                    std::ptr::null(),
                    0,
                    &mut zero_buffer,
                    &mut zero_length,
                )
            },
            SQLITE_STATUS_INVALID_HANDLE
        );

        let fixture = TestDatabase::new();
        let path = fixture
            .path
            .to_str()
            .expect("UTF-8 fixture path")
            .as_bytes();
        let mut connection = SqliteHandle::default();
        // SAFETY: path is a readable slice and connection is writable output.
        assert_eq!(
            unsafe {
                scatto_sqlite_adapter_open(
                    path.as_ptr(),
                    path.len(),
                    SQLITE_OPEN_READ_WRITE,
                    0,
                    &mut connection,
                )
            },
            SQLITE_STATUS_OK
        );
        let sql = b"SELECT ?1";
        let mut statement = SqliteStatementHandle::default();
        // SAFETY: SQL is readable and statement is writable output.
        assert_eq!(
            unsafe {
                scatto_sqlite_adapter_prepare(connection, sql.as_ptr(), sql.len(), &mut statement)
            },
            SQLITE_STATUS_OK
        );

        let mut changes = 0_u64;
        // SAFETY: zero parameters are represented by null and changes is writable.
        assert_eq!(
            unsafe {
                scatto_sqlite_adapter_statement_execute(
                    statement,
                    std::ptr::null(),
                    0,
                    &mut changes,
                )
            },
            SQLITE_STATUS_LIMIT
        );
        let mut wrong_arity_buffer = std::ptr::null_mut();
        let mut wrong_arity_length = 0_usize;
        // SAFETY: zero parameters are represented by null and both outputs are writable.
        assert_eq!(
            unsafe {
                scatto_sqlite_adapter_statement_query(
                    statement,
                    std::ptr::null(),
                    0,
                    &mut wrong_arity_buffer,
                    &mut wrong_arity_length,
                )
            },
            SQLITE_STATUS_LIMIT
        );
        assert_eq!(scatto_sqlite_adapter_close(connection), SQLITE_STATUS_OK);

        let mut buffer = std::ptr::null_mut();
        let mut length = 0;
        // SAFETY: zero parameters are represented by a null pointer and both
        // output slots are writable.
        assert_eq!(
            unsafe {
                scatto_sqlite_adapter_statement_query(
                    statement,
                    std::ptr::null(),
                    0,
                    &mut buffer,
                    &mut length,
                )
            },
            SQLITE_STATUS_CLOSED
        );
        assert_eq!(
            scatto_sqlite_adapter_statement_close(statement),
            SQLITE_STATUS_CLOSED
        );

        let malformed = SqliteStatementHandle(1_u64 << 32);
        assert_eq!(
            scatto_sqlite_adapter_statement_close(malformed),
            SQLITE_STATUS_INVALID_HANDLE
        );
    }

    #[test]
    fn c_abi_query_int_is_scalar_parameterized_and_maps_failures() {
        use scatto_abi::sqlite::*;
        let fixture = TestDatabase::new();
        let path = fixture
            .path
            .to_str()
            .expect("UTF-8 fixture path")
            .as_bytes();
        let mut handle = SqliteHandle::default();
        // SAFETY: path is a live byte slice and handle is writable output.
        assert_eq!(
            unsafe {
                scatto_sqlite_adapter_open(
                    path.as_ptr(),
                    path.len(),
                    SQLITE_OPEN_READ_WRITE,
                    0,
                    &mut handle,
                )
            },
            SQLITE_STATUS_OK
        );

        let mut result = -1_i64;
        let sql = b"SELECT 42 UNION ALL SELECT 99";
        // SAFETY: SQL slice and output satisfy query_int's ABI contract.
        assert_eq!(
            unsafe {
                scatto_sqlite_adapter_query_int(
                    handle,
                    sql.as_ptr(),
                    sql.len(),
                    std::ptr::null(),
                    0,
                    &mut result,
                )
            },
            SQLITE_STATUS_OK
        );
        assert_eq!(result, 42);

        let sql = b"SELECT ?1";
        let mut parameters = Vec::new();
        parameters.extend_from_slice(&SQLITE_VALUE_INT.to_le_bytes());
        parameters.extend_from_slice(&8_u32.to_le_bytes());
        parameters.extend_from_slice(&73_i64.to_le_bytes());
        // SAFETY: bounded wire data and scalar output live through the call.
        assert_eq!(
            unsafe {
                scatto_sqlite_adapter_query_int(
                    handle,
                    sql.as_ptr(),
                    sql.len(),
                    parameters.as_ptr(),
                    parameters.len(),
                    &mut result,
                )
            },
            SQLITE_STATUS_OK
        );
        assert_eq!(result, 73);

        for (sql, expected) in [
            (&b"SELECT 1 WHERE 0"[..], SQLITE_STATUS_NOT_FOUND),
            (&b"SELECT 1.0"[..], SQLITE_STATUS_TYPE),
            (&b"SELECT 1, 2"[..], SQLITE_STATUS_TYPE),
            (
                &b"CREATE TABLE blocked (id INTEGER)"[..],
                SQLITE_STATUS_SQLITE,
            ),
        ] {
            let before = result;
            // SAFETY: SQL slice and output are valid for each bounded call.
            assert_eq!(
                unsafe {
                    scatto_sqlite_adapter_query_int(
                        handle,
                        sql.as_ptr(),
                        sql.len(),
                        std::ptr::null(),
                        0,
                        &mut result,
                    )
                },
                expected
            );
            assert_eq!(result, before, "failed query must not mutate output");
        }
        assert_eq!(scatto_sqlite_adapter_close(handle), SQLITE_STATUS_OK);
    }

    #[test]
    fn c_abi_query_int2_binds_two_fixed_integer_arguments() {
        use scatto_abi::sqlite::*;
        let fixture = TestDatabase::new();
        let path = fixture
            .path
            .to_str()
            .expect("UTF-8 fixture path")
            .as_bytes();
        let mut handle = SqliteHandle::default();
        // SAFETY: path is a live byte slice and handle is writable output.
        assert_eq!(
            unsafe {
                scatto_sqlite_adapter_open(
                    path.as_ptr(),
                    path.len(),
                    SQLITE_OPEN_READ_WRITE,
                    0,
                    &mut handle,
                )
            },
            SQLITE_STATUS_OK
        );
        let sql = b"SELECT ?1 + ?2";
        let mut value = -1_i64;
        // SAFETY: SQL slice and output satisfy query_int2's ABI contract.
        assert_eq!(
            unsafe {
                scatto_sqlite_adapter_query_int2(handle, sql.as_ptr(), sql.len(), 40, 2, &mut value)
            },
            SQLITE_STATUS_OK
        );
        assert_eq!(value, 42);
        assert_eq!(scatto_sqlite_adapter_close(handle), SQLITE_STATUS_OK);
    }

    #[test]
    fn c_abi_prepared_statement_query_int2_returns_scalar_without_buffer() {
        use scatto_abi::sqlite::*;
        let fixture = TestDatabase::new();
        let setup = rusqlite::Connection::open(&fixture.path).expect("open setup database");
        setup
            .execute_batch("CREATE TABLE scalar_writes (value INTEGER NOT NULL)")
            .expect("create write-probe table");
        drop(setup);
        let path = fixture.path.to_str().expect("UTF-8 path").as_bytes();
        let mut connection = SqliteHandle::default();
        // SAFETY: path is a readable slice and output is writable.
        assert_eq!(
            unsafe {
                scatto_sqlite_adapter_open(
                    path.as_ptr(),
                    path.len(),
                    SQLITE_OPEN_READ_WRITE,
                    0,
                    &mut connection,
                )
            },
            SQLITE_STATUS_OK
        );
        let sql = b"SELECT ?1 + ?2 UNION ALL SELECT 99";
        let mut statement = SqliteStatementHandle::default();
        // SAFETY: SQL is readable and the output handle is writable.
        assert_eq!(
            unsafe {
                scatto_sqlite_adapter_prepare(connection, sql.as_ptr(), sql.len(), &mut statement)
            },
            SQLITE_STATUS_OK
        );
        let mut value = -1_i64;
        // SAFETY: `value` is writable output; the opaque statement is registry validated.
        assert_eq!(
            unsafe { scatto_sqlite_adapter_statement_query_int2(statement, 40, 2, &mut value) },
            SQLITE_STATUS_OK
        );
        assert_eq!(value, 42);
        // SAFETY: null output is intentionally passed; the entry point checks
        // it and returns before any dereference.
        assert_eq!(
            unsafe {
                scatto_sqlite_adapter_statement_query_int2(statement, 40, 2, std::ptr::null_mut())
            },
            SQLITE_STATUS_INVALID_ARGUMENT
        );

        value = 0x5a5a_i64;
        // SAFETY: `value` is aligned writable storage; the zero token is a
        // valid opaque value for this ABI call and is rejected before use.
        assert_eq!(
            unsafe {
                scatto_sqlite_adapter_statement_query_int2(
                    SqliteStatementHandle::default(),
                    40,
                    2,
                    &mut value,
                )
            },
            SQLITE_STATUS_INVALID_HANDLE
        );
        assert_eq!(value, 0x5a5a_i64, "invalid token must preserve output");
        // SAFETY: `value` is aligned writable storage; the fabricated opaque
        // token is rejected by the adapter's generation-checked registry.
        assert_eq!(
            unsafe {
                scatto_sqlite_adapter_statement_query_int2(
                    SqliteStatementHandle(u64::MAX),
                    40,
                    2,
                    &mut value,
                )
            },
            SQLITE_STATUS_INVALID_HANDLE
        );
        assert_eq!(value, 0x5a5a_i64, "stale token must preserve output");

        let empty_sql = b"SELECT ?1 + ?2 WHERE 0";
        let mut empty_statement = SqliteStatementHandle::default();
        // SAFETY: SQL is readable and the output handle is writable.
        assert_eq!(
            unsafe {
                scatto_sqlite_adapter_prepare(
                    connection,
                    empty_sql.as_ptr(),
                    empty_sql.len(),
                    &mut empty_statement,
                )
            },
            SQLITE_STATUS_OK
        );
        // SAFETY: the statement token was returned by prepare and `value` is
        // aligned writable storage for the duration of this synchronous call.
        assert_eq!(
            unsafe {
                scatto_sqlite_adapter_statement_query_int2(empty_statement, 40, 2, &mut value)
            },
            SQLITE_STATUS_NOT_FOUND
        );
        assert_eq!(value, 0x5a5a_i64, "NotFound must preserve output");
        assert_eq!(
            scatto_sqlite_adapter_statement_close(empty_statement),
            SQLITE_STATUS_OK
        );

        let text_sql = b"SELECT CAST(?1 AS TEXT) || ?2";
        let mut text_statement = SqliteStatementHandle::default();
        // SAFETY: SQL is readable and the output handle is writable.
        assert_eq!(
            unsafe {
                scatto_sqlite_adapter_prepare(
                    connection,
                    text_sql.as_ptr(),
                    text_sql.len(),
                    &mut text_statement,
                )
            },
            SQLITE_STATUS_OK
        );
        // SAFETY: the statement token was returned by prepare and `value` is
        // aligned writable storage for the duration of this synchronous call.
        assert_eq!(
            unsafe {
                scatto_sqlite_adapter_statement_query_int2(text_statement, 40, 2, &mut value)
            },
            SQLITE_STATUS_TYPE
        );
        assert_eq!(value, 0x5a5a_i64, "type failure must preserve output");
        assert_eq!(
            scatto_sqlite_adapter_statement_close(text_statement),
            SQLITE_STATUS_OK
        );

        let columns_sql = b"SELECT ?1, ?2";
        let mut columns_statement = SqliteStatementHandle::default();
        // SAFETY: SQL is readable and the output handle is writable.
        assert_eq!(
            unsafe {
                scatto_sqlite_adapter_prepare(
                    connection,
                    columns_sql.as_ptr(),
                    columns_sql.len(),
                    &mut columns_statement,
                )
            },
            SQLITE_STATUS_OK
        );
        // SAFETY: the statement token was returned by prepare and `value` is
        // aligned writable storage for the duration of this synchronous call.
        assert_eq!(
            unsafe {
                scatto_sqlite_adapter_statement_query_int2(columns_statement, 40, 2, &mut value)
            },
            SQLITE_STATUS_TYPE
        );
        assert_eq!(value, 0x5a5a_i64, "column mismatch must preserve output");
        assert_eq!(
            scatto_sqlite_adapter_statement_close(columns_statement),
            SQLITE_STATUS_OK
        );

        let arity_sql = b"SELECT ?1";
        let mut arity_statement = SqliteStatementHandle::default();
        // SAFETY: SQL is readable and the output handle is writable.
        assert_eq!(
            unsafe {
                scatto_sqlite_adapter_prepare(
                    connection,
                    arity_sql.as_ptr(),
                    arity_sql.len(),
                    &mut arity_statement,
                )
            },
            SQLITE_STATUS_OK
        );
        // SAFETY: the statement token was returned by prepare and `value` is
        // aligned writable storage for the duration of this synchronous call.
        assert_eq!(
            unsafe {
                scatto_sqlite_adapter_statement_query_int2(arity_statement, 40, 2, &mut value)
            },
            SQLITE_STATUS_LIMIT
        );
        assert_eq!(value, 0x5a5a_i64, "arity mismatch must preserve output");
        assert_eq!(
            scatto_sqlite_adapter_statement_close(arity_statement),
            SQLITE_STATUS_OK
        );

        let write_sql = b"INSERT INTO scalar_writes(value) VALUES (?1) RETURNING ?2";
        let mut write_statement = SqliteStatementHandle::default();
        // SAFETY: SQL is readable and the output handle is writable.
        assert_eq!(
            unsafe {
                scatto_sqlite_adapter_prepare(
                    connection,
                    write_sql.as_ptr(),
                    write_sql.len(),
                    &mut write_statement,
                )
            },
            SQLITE_STATUS_OK
        );
        // SAFETY: `value` is aligned writable storage and the statement token
        // was returned by prepare; the adapter rejects this write query before
        // executing it.
        assert_eq!(
            unsafe {
                scatto_sqlite_adapter_statement_query_int2(write_statement, 7, 42, &mut value)
            },
            SQLITE_STATUS_SQLITE
        );
        assert_eq!(value, 0x5a5a_i64, "write rejection must preserve output");
        assert_eq!(
            scatto_sqlite_adapter_statement_close(write_statement),
            SQLITE_STATUS_OK
        );

        assert_eq!(
            scatto_sqlite_adapter_statement_close(statement),
            SQLITE_STATUS_OK
        );
        value = -1;
        // SAFETY: the statement token was returned by prepare and `value` is
        // aligned writable storage; the closed token is rejected before use.
        assert_eq!(
            unsafe { scatto_sqlite_adapter_statement_query_int2(statement, 40, 2, &mut value) },
            SQLITE_STATUS_CLOSED
        );
        assert_eq!(value, -1, "errors must not mutate output");
        assert_eq!(scatto_sqlite_adapter_close(connection), SQLITE_STATUS_OK);
    }

    #[test]
    fn c_abi_borrowed_sql_paths_reject_invalid_pointer_utf8_and_lengths() {
        use scatto_abi::sqlite::*;
        let fixture = TestDatabase::new();
        let path = fixture
            .path
            .to_str()
            .expect("UTF-8 fixture path")
            .as_bytes();
        let mut handle = SqliteHandle::default();
        // SAFETY: path is a live byte slice and handle is writable output.
        assert_eq!(
            unsafe {
                scatto_sqlite_adapter_open(
                    path.as_ptr(),
                    path.len(),
                    SQLITE_OPEN_READ_WRITE,
                    0,
                    &mut handle,
                )
            },
            SQLITE_STATUS_OK
        );

        let invalid_utf8 = [0xff_u8];
        let too_long = vec![b' '; SQLITE_MAX_SQL_BYTES + 1];
        macro_rules! invoke {
            ($operation:expr, $sql:expr, $sql_len:expr) => {{
                let mut query_buffer = std::ptr::null_mut();
                let mut query_length = usize::MAX;
                let mut scalar = -17_i64;
                // SAFETY: SQL is a valid test buffer or null and rejected
                // before dereference; output storage is writable.
                let status = unsafe {
                    match $operation {
                        "query" => scatto_sqlite_adapter_query(
                            handle,
                            $sql,
                            $sql_len,
                            std::ptr::null(),
                            0,
                            &mut query_buffer,
                            &mut query_length,
                        ),
                        "query_int" => scatto_sqlite_adapter_query_int(
                            handle,
                            $sql,
                            $sql_len,
                            std::ptr::null(),
                            0,
                            &mut scalar,
                        ),
                        "query_int2" => scatto_sqlite_adapter_query_int2(
                            handle,
                            $sql,
                            $sql_len,
                            20,
                            22,
                            &mut scalar,
                        ),
                        _ => unreachable!(),
                    }
                };
                assert!(query_buffer.is_null());
                assert_eq!(query_length, usize::MAX);
                assert_eq!(scalar, -17);
                status
            }};
        }
        for operation in ["query", "query_int", "query_int2"] {
            assert_eq!(
                invoke!(operation, std::ptr::null(), 1),
                SQLITE_STATUS_INVALID_ARGUMENT,
                "{operation} rejects null SQL"
            );
            assert_eq!(
                invoke!(operation, b"SELECT 1".as_ptr(), 0),
                SQLITE_STATUS_LIMIT,
                "{operation} rejects empty SQL"
            );
            assert_eq!(
                invoke!(operation, too_long.as_ptr(), too_long.len()),
                SQLITE_STATUS_LIMIT,
                "{operation} rejects oversized SQL"
            );
            assert_eq!(
                invoke!(operation, invalid_utf8.as_ptr(), invalid_utf8.len()),
                SQLITE_STATUS_INVALID_UTF8,
                "{operation} rejects malformed UTF-8"
            );
        }
        assert_eq!(scatto_sqlite_adapter_close(handle), SQLITE_STATUS_OK);
    }

    #[test]
    fn c_abi_rejects_bad_open_arguments_without_mutating_output() {
        let mut handle = scatto_abi::sqlite::SqliteHandle(17);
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
        assert_eq!(handle.0, 17);
    }

    #[test]
    fn c_abi_copies_typed_query_parameters_and_result_buffers() {
        use scatto_abi::sqlite::*;
        let fixture = TestDatabase::new();
        let path = fixture
            .path
            .to_str()
            .expect("UTF-8 fixture path")
            .as_bytes();
        let mut handle = SqliteHandle::default();
        // SAFETY: all pointers refer to live byte slices or writable outputs.
        assert_eq!(
            unsafe {
                scatto_sqlite_adapter_open(
                    path.as_ptr(),
                    path.len(),
                    SQLITE_OPEN_READ_WRITE,
                    0,
                    &mut handle,
                )
            },
            SQLITE_STATUS_OK
        );
        let sql = b"CREATE TABLE values_table (value TEXT NOT NULL)";
        let mut changes = 99u64;
        // SAFETY: inputs and output satisfy the ABI byte-slice contract.
        assert_eq!(
            unsafe {
                scatto_sqlite_adapter_execute(
                    handle,
                    sql.as_ptr(),
                    sql.len(),
                    std::ptr::null(),
                    0,
                    &mut changes,
                )
            },
            SQLITE_STATUS_OK
        );

        let literal = b"quoted '); DROP TABLE values_table; --";
        let mut parameters = Vec::new();
        parameters.extend_from_slice(&SQLITE_VALUE_TEXT.to_le_bytes());
        parameters.extend_from_slice(&(literal.len() as u32).to_le_bytes());
        parameters.extend_from_slice(literal);
        let sql = b"INSERT INTO values_table VALUES (?1)";
        // SAFETY: bounded wire data and output are live until the call returns.
        assert_eq!(
            unsafe {
                scatto_sqlite_adapter_execute(
                    handle,
                    sql.as_ptr(),
                    sql.len(),
                    parameters.as_ptr(),
                    parameters.len(),
                    &mut changes,
                )
            },
            SQLITE_STATUS_OK
        );
        assert_eq!(changes, 1);

        let sql = b"SELECT value FROM values_table";
        let mut output = std::ptr::null_mut();
        let mut output_len = 0usize;
        // SAFETY: SQL and output pointers satisfy the ABI contract.
        assert_eq!(
            unsafe {
                scatto_sqlite_adapter_query(
                    handle,
                    sql.as_ptr(),
                    sql.len(),
                    std::ptr::null(),
                    0,
                    &mut output,
                    &mut output_len,
                )
            },
            SQLITE_STATUS_OK
        );
        // SAFETY: successful query returned an owned buffer with this length.
        let bytes = unsafe { slice::from_raw_parts(output, output_len) };
        assert_eq!(u32::from_le_bytes(bytes[0..4].try_into().unwrap()), 1);
        assert_eq!(u32::from_le_bytes(bytes[4..8].try_into().unwrap()), 1);
        let name_len = u32::from_le_bytes(bytes[8..12].try_into().unwrap()) as usize;
        assert_eq!(&bytes[12..12 + name_len], b"value");
        assert_eq!(
            decode_values(&bytes[12 + name_len..]).expect("decode value"),
            [Value::Text(String::from_utf8(literal.to_vec()).unwrap())]
        );
        // SAFETY: output was returned by query and exact length is preserved.
        unsafe { scatto_sqlite_adapter_free_buffer(output, output_len) };
        assert_eq!(scatto_sqlite_adapter_close(handle), SQLITE_STATUS_OK);
    }

    #[test]
    fn c_abi_close_waits_per_connection_without_holding_global_registry() {
        use scatto_abi::sqlite::*;
        let first = TestDatabase::new();
        let first_path = first.path.to_str().expect("UTF-8 path").as_bytes();
        let mut first_handle = SqliteHandle::default();
        // SAFETY: path is a live byte slice and output is writable.
        assert_eq!(
            unsafe {
                scatto_sqlite_adapter_open(
                    first_path.as_ptr(),
                    first_path.len(),
                    SQLITE_OPEN_READ_WRITE,
                    0,
                    &mut first_handle,
                )
            },
            SQLITE_STATUS_OK
        );
        let shared = ffi_connection(first_handle).expect("connection lookup");
        let guard = shared
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());

        let closer = std::thread::spawn(move || scatto_sqlite_adapter_close(first_handle));
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        loop {
            let result = ffi_connection_from_registry(first_handle);
            if result.is_err() {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "close did not invalidate handle"
            );
            std::thread::yield_now();
        }

        let second = TestDatabase::new();
        let second_path = second.path.to_str().expect("UTF-8 path").as_bytes();
        let mut second_handle = SqliteHandle::default();
        // SAFETY: independent open succeeds only if the global registry lock is
        // not held while close waits on the first connection mutex.
        assert_eq!(
            unsafe {
                scatto_sqlite_adapter_open(
                    second_path.as_ptr(),
                    second_path.len(),
                    SQLITE_OPEN_READ_WRITE,
                    0,
                    &mut second_handle,
                )
            },
            SQLITE_STATUS_OK
        );
        drop(guard);
        assert_eq!(closer.join().expect("close thread"), SQLITE_STATUS_OK);
        assert_eq!(scatto_sqlite_adapter_close(second_handle), SQLITE_STATUS_OK);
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
    fn source_transaction_commit_and_rollback_are_connection_scoped() {
        let mut registry = ConnectionRegistry::new().expect("create registry");
        let (_fixture, connection) = insert_test_connection(&mut registry);
        registry
            .execute(
                connection,
                "CREATE TABLE records (value INTEGER NOT NULL)",
                &[],
            )
            .expect("create table");
        let insert = registry
            .prepare(connection, "INSERT INTO records VALUES (?1)")
            .expect("prepare insert");

        let committed = registry
            .begin_transaction(connection)
            .expect("begin source transaction");
        assert_eq!(
            registry
                .begin_transaction(connection)
                .expect_err("only one transaction per connection")
                .kind(),
            ErrorKind::Sqlite
        );
        registry
            .statement_execute(insert, &[Value::Int(1)])
            .expect("statement participates in transaction");
        assert_eq!(
            registry
                .query(connection, "SELECT value FROM records", &[])
                .expect("connection query sees transaction writes")
                .rows,
            [[Value::Int(1)]]
        );
        registry
            .commit_transaction(committed)
            .expect("commit source transaction");
        assert_eq!(
            registry
                .commit_transaction(committed)
                .expect_err("commit consumes token exactly once")
                .kind(),
            ErrorKind::Closed
        );

        let rolled_back = registry
            .begin_transaction(connection)
            .expect("begin second source transaction");
        registry
            .execute(connection, "INSERT INTO records VALUES (2)", &[])
            .expect("connection execute participates in transaction");
        registry
            .rollback_transaction(rolled_back)
            .expect("rollback source transaction");
        assert_eq!(
            registry
                .query(connection, "SELECT value FROM records ORDER BY value", &[])
                .expect("read committed state")
                .rows,
            [[Value::Int(1)]]
        );
        registry.close_statement(insert).expect("close statement");
        registry.close(connection).expect("close connection");
    }

    #[test]
    fn source_transaction_commit_failure_rolls_back_and_consumes_handle() {
        let mut registry = ConnectionRegistry::new().expect("create registry");
        let (_fixture, connection) = insert_test_connection(&mut registry);
        let database = registry
            .database_shared(connection)
            .expect("lookup fixture connection");
        database
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .as_ref()
            .expect("live fixture connection")
            .connection
            .set_db_config(
                rusqlite::config::DbConfig::SQLITE_DBCONFIG_ENABLE_FKEY,
                true,
            )
            .expect("enable deferred foreign keys for commit-failure test");
        registry
            .execute(
                connection,
                "CREATE TABLE parents (id INTEGER PRIMARY KEY)",
                &[],
            )
            .expect("create parents table");
        registry
            .execute(
                connection,
                "CREATE TABLE children (parent_id INTEGER REFERENCES parents(id) DEFERRABLE INITIALLY DEFERRED)",
                &[],
            )
            .expect("create deferred foreign key");
        let transaction = registry
            .begin_transaction(connection)
            .expect("begin source transaction");
        registry
            .execute(connection, "INSERT INTO children VALUES (99)", &[])
            .expect("deferred foreign key permits insert until commit");

        assert_eq!(
            registry
                .commit_transaction(transaction)
                .expect_err("deferred constraint rejects commit")
                .kind(),
            ErrorKind::Sqlite
        );
        assert_eq!(
            registry
                .rollback_transaction(transaction)
                .expect_err("failed commit consumes transaction handle")
                .kind(),
            ErrorKind::Closed
        );
        assert_eq!(
            registry
                .query(connection, "SELECT count(*) FROM children", &[])
                .expect("connection remains usable after rollback")
                .rows,
            [[Value::Int(0)]]
        );
        registry.close(connection).expect("close connection");
    }

    #[test]
    fn source_transaction_rollback_error_consumes_token_and_keeps_autocommit_connection_usable() {
        let mut registry = ConnectionRegistry::new().expect("create registry");
        let (_fixture, connection) = insert_test_connection(&mut registry);
        let transaction = registry
            .begin_transaction(connection)
            .expect("begin source transaction");
        let database = registry
            .database_shared(connection)
            .expect("lookup fixture connection");
        {
            let mut database = database
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let database = database.as_mut().expect("live fixture connection");
            // SAFETY: this test simulates SQLite ending a transaction outside
            // the registry, so the rollback-failure cleanup path is exercised.
            let _permit =
                TransactionControlPermit::new(Arc::clone(&database.transaction_control_allowed));
            database
                .connection
                .execute_batch("COMMIT")
                .expect("end SQLite transaction behind the registry");
        }

        assert_eq!(
            registry
                .rollback_transaction(transaction)
                .expect_err("rollback reports an already-ended transaction")
                .kind(),
            ErrorKind::Sqlite
        );
        assert_eq!(
            registry
                .rollback_transaction(transaction)
                .expect_err("rollback error still consumes its token")
                .kind(),
            ErrorKind::Closed
        );
        assert_eq!(
            registry
                .query(connection, "SELECT 1", &[])
                .expect("autocommit connection remains usable")
                .rows,
            [[Value::Int(1)]]
        );
        registry.close(connection).expect("close connection");
    }

    #[test]
    fn source_transaction_rollback_failure_retires_parent_and_discards_changes() {
        let mut registry = ConnectionRegistry::new().expect("create registry");
        let (fixture, connection) = insert_test_connection(&mut registry);
        registry
            .execute(
                connection,
                "CREATE TABLE records (value INTEGER NOT NULL)",
                &[],
            )
            .expect("create table");
        let transaction = registry
            .begin_transaction(connection)
            .expect("begin source transaction");
        registry
            .execute(connection, "INSERT INTO records VALUES (7)", &[])
            .expect("write inside source transaction");

        let database = registry
            .database_shared(connection)
            .expect("lookup fixture connection");
        {
            let mut database = database
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let database = database.as_mut().expect("live fixture connection");
            database
                .connection
                .authorizer(Some(|context: AuthContext<'_>| match context.action {
                    AuthAction::Transaction { .. } => Authorization::Deny,
                    action => authorize_action(action, OpenMode::Create, false),
                }))
                .expect("install a test-only authorizer that rejects rollback");
        }

        assert_eq!(
            registry
                .rollback_transaction(transaction)
                .expect_err("failed rollback reports SQLite error")
                .kind(),
            ErrorKind::Sqlite
        );
        assert_eq!(registry.live, 0, "uncertain transaction retires its parent");
        assert!(
            registry.database_shared(connection).is_err(),
            "retired connection handle is no longer live"
        );
        assert_eq!(
            registry
                .rollback_transaction(transaction)
                .expect_err("rollback failure still consumes the transaction token")
                .kind(),
            ErrorKind::Closed
        );

        let reopened = Database::open(&fixture.path, OpenMode::ReadWrite, Duration::ZERO)
            .expect("reopen after parent retirement");
        assert_eq!(
            reopened
                .query("SELECT value FROM records", &[])
                .expect("read after SQLite rolled back the dropped connection")
                .rows,
            Vec::<Vec<Value>>::new()
        );
    }

    #[test]
    fn parent_close_invalidates_transaction_and_rolls_back() {
        let mut registry = ConnectionRegistry::new().expect("create registry");
        let (fixture, connection) = insert_test_connection(&mut registry);
        registry
            .execute(
                connection,
                "CREATE TABLE records (value INTEGER NOT NULL)",
                &[],
            )
            .expect("create table");
        let path = fixture.path.clone();
        let transaction = registry
            .begin_transaction(connection)
            .expect("begin source transaction");
        registry
            .execute(connection, "INSERT INTO records VALUES (7)", &[])
            .expect("write inside source transaction");
        registry.close(connection).expect("close parent");
        assert_eq!(
            registry
                .rollback_transaction(transaction)
                .expect_err("parent close invalidates transaction token")
                .kind(),
            ErrorKind::Closed
        );

        let reopened = Database::open(path, OpenMode::ReadWrite, Duration::ZERO)
            .expect("reopen after parent close");
        let connection = registry.insert(reopened).expect("register reopened DB");
        assert_eq!(
            registry
                .query(connection, "SELECT value FROM records", &[])
                .expect("read after rollback-on-close")
                .rows,
            Vec::<Vec<Value>>::new()
        );
        registry.close(connection).expect("close reopened DB");
    }

    #[test]
    fn independent_connections_can_each_own_a_transaction() {
        let mut registry = ConnectionRegistry::new().expect("create registry");
        let (_first_fixture, first) = insert_test_connection(&mut registry);
        let (_second_fixture, second) = insert_test_connection(&mut registry);
        let first_transaction = registry
            .begin_transaction(first)
            .expect("begin first connection transaction");
        let second_transaction = registry
            .begin_transaction(second)
            .expect("begin second connection transaction");
        assert_ne!(first_transaction, second_transaction);
        registry
            .rollback_transaction(first_transaction)
            .expect("rollback first connection");
        registry
            .rollback_transaction(second_transaction)
            .expect("rollback second connection");
        registry.close(first).expect("close first connection");
        registry.close(second).expect("close second connection");
    }

    #[test]
    fn c_abi_transaction_tokens_are_generation_checked_and_consumed() {
        use scatto_abi::sqlite::*;

        assert_eq!(
            unsafe {
                scatto_sqlite_adapter_transaction_begin(
                    SqliteHandle::default(),
                    std::ptr::null_mut(),
                )
            },
            SQLITE_STATUS_INVALID_ARGUMENT
        );

        let fixture = TestDatabase::new();
        let path = fixture.path.to_str().expect("UTF-8 path").as_bytes();
        let mut connection = SqliteHandle::default();
        // SAFETY: path is readable and the output has the ABI layout.
        assert_eq!(
            unsafe {
                scatto_sqlite_adapter_open(
                    path.as_ptr(),
                    path.len(),
                    SQLITE_OPEN_READ_WRITE,
                    0,
                    &mut connection,
                )
            },
            SQLITE_STATUS_OK
        );
        let mut transaction = SqliteTransactionHandle::default();
        // SAFETY: transaction points to writable output storage.
        assert_eq!(
            unsafe { scatto_sqlite_adapter_transaction_begin(connection, &mut transaction) },
            SQLITE_STATUS_OK
        );
        assert_ne!(transaction.0, 0);
        assert_ne!(transaction.0 >> 32, 0);
        assert_eq!(
            scatto_sqlite_adapter_transaction_commit(transaction),
            SQLITE_STATUS_OK
        );
        assert_eq!(
            scatto_sqlite_adapter_transaction_commit(transaction),
            SQLITE_STATUS_CLOSED
        );
        let mut next = SqliteTransactionHandle::default();
        // SAFETY: next points to writable output storage.
        assert_eq!(
            unsafe { scatto_sqlite_adapter_transaction_begin(connection, &mut next) },
            SQLITE_STATUS_OK
        );
        assert_eq!(next.0 as u32, transaction.0 as u32);
        assert_ne!(next.0 >> 32, transaction.0 >> 32);
        assert_eq!(
            scatto_sqlite_adapter_transaction_commit(transaction),
            SQLITE_STATUS_CLOSED
        );
        assert_eq!(
            scatto_sqlite_adapter_transaction_rollback(next),
            SQLITE_STATUS_OK
        );
        assert_eq!(
            scatto_sqlite_adapter_transaction_rollback(SqliteTransactionHandle::default()),
            SQLITE_STATUS_INVALID_HANDLE
        );
        let mut parent_closed = SqliteTransactionHandle::default();
        // SAFETY: parent_closed points to writable output storage.
        assert_eq!(
            unsafe { scatto_sqlite_adapter_transaction_begin(connection, &mut parent_closed) },
            SQLITE_STATUS_OK
        );
        assert_eq!(scatto_sqlite_adapter_close(connection), SQLITE_STATUS_OK);
        assert_eq!(
            scatto_sqlite_adapter_transaction_rollback(parent_closed),
            SQLITE_STATUS_CLOSED
        );
    }

    #[test]
    fn transaction_ffi_panics_retire_parent_and_roll_back() {
        use scatto_abi::sqlite::*;

        for panic_stage in [1_u8, 2, 3] {
            let fixture = TestDatabase::new();
            fixture
                .database()
                .execute("CREATE TABLE records (value INTEGER NOT NULL)", &[])
                .expect("create records table");
            let path = fixture.path.to_str().expect("UTF-8 path").as_bytes();
            let mut connection = SqliteHandle::default();
            // SAFETY: path is a live byte slice and connection is writable.
            assert_eq!(
                unsafe {
                    scatto_sqlite_adapter_open(
                        path.as_ptr(),
                        path.len(),
                        SQLITE_OPEN_READ_WRITE,
                        0,
                        &mut connection,
                    )
                },
                SQLITE_STATUS_OK
            );

            let mut transaction = SqliteTransactionHandle::default();
            if panic_stage != 1 {
                // SAFETY: transaction is writable output storage.
                assert_eq!(
                    unsafe {
                        scatto_sqlite_adapter_transaction_begin(connection, &mut transaction)
                    },
                    SQLITE_STATUS_OK
                );
                let mut parameters = Vec::new();
                parameters.extend_from_slice(&SQLITE_VALUE_INT.to_le_bytes());
                parameters.extend_from_slice(&8_u32.to_le_bytes());
                parameters.extend_from_slice(&99_i64.to_le_bytes());
                let sql = b"INSERT INTO records VALUES (?1)";
                let mut changes = 0_u64;
                // SAFETY: SQL, parameters and changes output remain valid for
                // the synchronous copied-buffer ABI call.
                assert_eq!(
                    unsafe {
                        scatto_sqlite_adapter_execute(
                            connection,
                            sql.as_ptr(),
                            sql.len(),
                            parameters.as_ptr(),
                            parameters.len(),
                            &mut changes,
                        )
                    },
                    SQLITE_STATUS_OK
                );
                assert_eq!(changes, 1);
            }

            FFI_TRANSACTION_PANIC_STAGE.with(|configured| configured.set(panic_stage));
            let status = match panic_stage {
                1 => {
                    // SAFETY: transaction is writable output storage.
                    unsafe { scatto_sqlite_adapter_transaction_begin(connection, &mut transaction) }
                }
                2 => scatto_sqlite_adapter_transaction_commit(transaction),
                3 => scatto_sqlite_adapter_transaction_rollback(transaction),
                _ => unreachable!(),
            };
            assert_eq!(status, SQLITE_STATUS_PANIC);
            assert_eq!(
                scatto_sqlite_adapter_close(connection),
                SQLITE_STATUS_INVALID_HANDLE,
                "panic stage {panic_stage} must retire the parent connection"
            );
            assert_eq!(
                fixture
                    .database()
                    .query("SELECT value FROM records", &[])
                    .expect("read after panic recovery")
                    .rows,
                Vec::<Vec<Value>>::new(),
                "panic stage {panic_stage} must not leave uncommitted writes"
            );
        }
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
    fn query_int_returns_first_integer_without_requiring_single_row() {
        let fixture = TestDatabase::new();
        let result = fixture
            .database()
            .query_int(
                "SELECT value FROM (SELECT ?1 AS value UNION ALL SELECT 99)",
                &[Value::Int(42)],
            )
            .expect("first integer row");
        assert_eq!(result, 42);
    }

    #[test]
    fn query_int2_binds_two_integers_directly_and_preserves_scalar_contract() {
        let fixture = TestDatabase::new();
        let database = fixture.database();
        for (first, second) in [(40, 2), (-17, 3), (i64::MAX, 0)] {
            assert_eq!(
                database
                    .query_int2("SELECT ?1 + ?2", first, second)
                    .expect("integer scalar result"),
                first + second
            );
        }
        assert_eq!(
            database
                .query_int2("  SELECT ?1 + ?2  ", 20, 22)
                .expect("padded SQL result"),
            42
        );
        assert_eq!(
            database
                .query_int2("SELECT ?1 + ?2", 19, 23)
                .expect("exact SQL cache entry remains distinct"),
            42
        );
        assert_eq!(
            database
                .query_int2("SELECT ?1 + ?2 UNION ALL SELECT 99", 20, 22)
                .expect("first row only"),
            42
        );
        assert_eq!(
            database
                .query_int2("SELECT ?1 WHERE 0", 1, 2)
                .unwrap_err()
                .kind(),
            ErrorKind::InvalidLimit
        );
        assert_eq!(
            database
                .query_int2("SELECT ?1 + ?2 WHERE 0", 1, 2)
                .unwrap_err()
                .kind(),
            ErrorKind::NotFound
        );
        assert_eq!(
            database.query_int2("SELECT 1, 2", 1, 2).unwrap_err().kind(),
            ErrorKind::TypeMismatch
        );
        assert_eq!(
            database
                .query_int2("SELECT ?1 * 0.0 + ?2", 1, 2)
                .unwrap_err()
                .kind(),
            ErrorKind::TypeMismatch
        );
        assert_eq!(
            database
                .query_int2("SELECT CAST(?1 AS TEXT) || ?2", 1, 2)
                .unwrap_err()
                .kind(),
            ErrorKind::TypeMismatch
        );
        assert_eq!(
            database
                .query_int2("CREATE TABLE should_not_exist (value INTEGER)", 1, 2)
                .unwrap_err()
                .kind(),
            ErrorKind::Sqlite
        );
    }

    #[test]
    fn query_int_reuse_resets_bindings_and_preserves_exact_sql_handling() {
        let fixture = TestDatabase::new();
        let database = fixture.database();

        for value in [7, -4, 19, 0] {
            assert_eq!(
                database
                    .query_int("SELECT ?1", &[Value::Int(value)])
                    .unwrap(),
                value
            );
        }
        // The cached key in rusqlite trims SQL, so padded SQL takes the
        // uncached path and cannot alias the exact `SELECT ?1` key.
        assert_eq!(
            database
                .query_int("  SELECT ?1  ", &[Value::Int(31)])
                .unwrap(),
            31
        );
        assert_eq!(
            database.query_int("SELECT ?1", &[Value::Int(52)]).unwrap(),
            52
        );

        // A rejected write is never executed, even when it is repeated and
        // its prepared statement is returned to rusqlite's bounded cache.
        for _ in 0..2 {
            assert_eq!(
                database
                    .query_int("CREATE TABLE should_not_exist (value INTEGER)", &[])
                    .unwrap_err()
                    .kind(),
                ErrorKind::Sqlite
            );
        }
        assert!(
            database
                .query(
                    "SELECT name FROM sqlite_master WHERE name = 'should_not_exist'",
                    &[]
                )
                .unwrap()
                .rows
                .is_empty()
        );
    }

    #[test]
    fn query_int_requires_one_integer_column_and_a_row() {
        let fixture = TestDatabase::new();
        let database = fixture.database();
        let no_rows = database
            .query_int("SELECT 1 WHERE 0", &[])
            .expect_err("empty result is NotFound");
        let two_columns = database
            .query_int("SELECT 1, 2", &[])
            .expect_err("multiple result columns rejected");
        let wrong_storage_class = database
            .query_int("SELECT 1.0", &[])
            .expect_err("REAL is not INTEGER storage class");
        let parameter_mismatch = database
            .query_int("SELECT ?1", &[])
            .expect_err("all parameters must be supplied");
        let write_statement = database
            .query_int("CREATE TABLE records (value INTEGER)", &[])
            .expect_err("write statement rejected");

        assert_eq!(no_rows.kind(), ErrorKind::NotFound);
        assert_eq!(two_columns.kind(), ErrorKind::TypeMismatch);
        assert_eq!(wrong_storage_class.kind(), ErrorKind::TypeMismatch);
        assert_eq!(parameter_mismatch.kind(), ErrorKind::InvalidLimit);
        assert_eq!(write_statement.kind(), ErrorKind::Sqlite);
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
