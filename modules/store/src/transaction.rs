//! Several named writes that count as one: all of them are written to disk
//! together, or none happened. Each write keeps its own rules inside, so a
//! change made of several is checked exactly as each part would be alone.

use super::{CoreWriteAuthority, CurrentState, Store, StoreError, persist_state};

/// The state to return to. Every opened transaction must be ended.
#[must_use]
pub struct StoreTransaction {
    previous: CurrentState,
}

impl Store {
    /// Until the transaction ends, writes change only what this Store holds.
    /// Transactions do not nest.
    pub fn begin_transaction(
        &mut self,
        _authority: &CoreWriteAuthority,
    ) -> Result<StoreTransaction, StoreError> {
        if self.in_transaction {
            return Err(StoreError::ConstraintViolation);
        }
        self.in_transaction = true;
        Ok(StoreTransaction {
            previous: self.state.clone(),
        })
    }

    pub fn in_transaction(&self) -> bool {
        self.in_transaction
    }

    /// Writes everything since the transaction began. On an error nothing of
    /// it remains.
    pub fn commit_transaction(
        &mut self,
        _authority: &CoreWriteAuthority,
        transaction: StoreTransaction,
    ) -> Result<u64, StoreError> {
        self.in_transaction = false;
        if self.state.revision == transaction.previous.revision {
            return Ok(self.state.revision);
        }
        match persist_state(&self.path, &self.state, self.persisted_bytes) {
            Ok(bytes) => {
                self.persisted_bytes = bytes;
                Ok(self.state.revision)
            }
            Err(error) => {
                self.state = transaction.previous;
                Err(error)
            }
        }
    }

    /// Forgets everything since the transaction began.
    pub fn roll_back_transaction(
        &mut self,
        _authority: &CoreWriteAuthority,
        transaction: StoreTransaction,
    ) {
        self.in_transaction = false;
        self.state = transaction.previous;
    }
}
