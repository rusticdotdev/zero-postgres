use crate::conversion::{FromRow, ToParams};
use crate::error::{Error, Result};
use crate::protocol::backend::DataRow;
use crate::protocol::types::Oid;
use crate::state::copy::{CopyInStateMachine, CopyOutStateMachine, merge_usage_error};

use super::Conn;

pub struct CopyOut<'conn> {
    conn: &'conn mut Conn,
    state_machine: CopyOutStateMachine,
    read_failed: bool,
}

impl<'conn> CopyOut<'conn> {
    pub(crate) fn new(conn: &'conn mut Conn, state_machine: CopyOutStateMachine) -> Self {
        Self {
            conn,
            state_machine,
            read_failed: false,
        }
    }

    pub fn set_oids(&mut self, oids: &[Oid]) -> Result<()> {
        self.state_machine
            .set_oids(&mut self.conn.buffer_set, oids, &self.conn.context)
    }

    pub fn read_row_bytes(&mut self) -> Result<Option<&[u8]>> {
        match self.read_copy_data()? {
            true => Ok(Some(self.conn.buffer_set.payload())),
            false => Ok(None),
        }
    }

    pub fn read_row<'a, T: FromRow<'a>>(&'a mut self) -> Result<Option<T>> {
        let binary_tuple = match self.read_copy_data()? {
            true => self
                .state_machine
                .binary_tuple(self.conn.buffer_set.payload())?,
            false => None,
        };
        match (binary_tuple, self.state_machine.is_finished()) {
            (Some(binary_tuple), _) => {
                let conn: &'a Conn = self.conn;
                let row_description = conn.buffer_set.row_description_buffer.row_description();
                let tuple =
                    conn.buffer_set.payload().get(binary_tuple).ok_or_else(|| {
                        Error::ProtocolBug("binary COPY tuple is truncated".into())
                    })?;
                let row = DataRow::parse(tuple)?;
                Ok(Some(T::from_row_binary(
                    row_description.fields(),
                    row,
                    &conn.context,
                )?))
            }
            (None, true) => Ok(None),
            (None, false) => match self.read_copy_data()? {
                true => Err(Error::InvalidUsage(
                    "CopyData follows the binary COPY trailer".into(),
                )),
                false => Ok(None),
            },
        }
    }

    fn read_copy_data(&mut self) -> Result<bool> {
        match self.state_machine.is_finished() {
            true => Ok(false),
            false => {
                let result = self.drive();
                self.read_failed = result.is_err();
                result?;
                Ok(!self.state_machine.is_finished())
            }
        }
    }

    pub(crate) fn finish(&mut self) -> Result<u64> {
        match (self.read_failed, self.state_machine.is_finished()) {
            (true, _) => Err(Error::InvalidUsage(
                "the closure discarded an error returned by CopyOut".into(),
            )),
            (false, true) => self.rows(),
            (false, false) => {
                self.state_machine.discard_remaining_copy_data();
                self.drive()?;
                self.rows()
            }
        }
    }

    fn drive(&mut self) -> Result<()> {
        let result = self.conn.drive(&mut self.state_machine);
        merge_usage_error(result, self.state_machine.check_copy_out())
    }

    fn rows(&self) -> Result<u64> {
        self.state_machine
            .rows()
            .ok_or_else(|| Error::ProtocolBug("COPY command tag has no row count".into()))
    }
}

pub struct CopyIn<'conn> {
    conn: &'conn mut Conn,
    state_machine: CopyInStateMachine,
    flush_failed: bool,
}

impl<'conn> CopyIn<'conn> {
    pub(crate) fn new(conn: &'conn mut Conn, state_machine: CopyInStateMachine) -> Self {
        Self {
            conn,
            state_machine,
            flush_failed: false,
        }
    }

    pub(crate) fn start(&mut self) -> Result<()> {
        self.drive()
    }

    pub fn push<R: ToParams>(&mut self, row: R) -> Result<()> {
        match self.flush_failed {
            true => Err(Error::ConnectionBroken),
            false => {
                self.state_machine
                    .push(&mut self.conn.buffer_set, &row, &self.conn.context)?;
                match self
                    .state_machine
                    .write_buffer_is_full(&self.conn.buffer_set)
                {
                    true => self.flush(),
                    false => Ok(()),
                }
            }
        }
    }

    pub fn push_bytes(&mut self, bytes: &[u8]) -> Result<()> {
        let mut remaining = bytes;
        while !remaining.is_empty() {
            let accepted = match self.flush_failed {
                true => Err(Error::ConnectionBroken),
                false => self
                    .state_machine
                    .push_bytes(&mut self.conn.buffer_set, remaining),
            }?;
            (_, remaining) = remaining.split_at(accepted);
            if self
                .state_machine
                .write_buffer_is_full(&self.conn.buffer_set)
            {
                self.flush()?;
            }
        }
        Ok(())
    }

    fn flush(&mut self) -> Result<()> {
        self.state_machine.flush(&mut self.conn.buffer_set)?;
        let result = self.drive();
        self.flush_failed = result.is_err();
        result
    }

    pub(crate) fn finish(&mut self, closure_succeeded: bool) -> Result<u64> {
        match (self.flush_failed, closure_succeeded) {
            (true, _) => Err(Error::InvalidUsage(
                "the closure discarded an error returned by CopyIn::push".into(),
            )),
            (false, true) => {
                self.state_machine.copy_done(&mut self.conn.buffer_set)?;
                self.drive()?;
                self.rows()
            }
            (false, false) => {
                self.state_machine.copy_fail(&mut self.conn.buffer_set)?;
                self.drive()?;
                self.rows()
            }
        }
    }

    fn drive(&mut self) -> Result<()> {
        let result = self.conn.drive(&mut self.state_machine);
        merge_usage_error(result, self.state_machine.check_copy_in())
    }

    fn rows(&self) -> Result<u64> {
        self.state_machine
            .rows()
            .ok_or_else(|| Error::ProtocolBug("COPY command tag has no row count".into()))
    }
}
