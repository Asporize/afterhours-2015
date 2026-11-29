// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Outgoing File records from owned bytes; no captured runtime templates.
use super::{BLOCK_BYTES, Completed, MAX_BLOCKS, MAX_BYTES, MAX_NAME, Record};

#[cfg(test)]
mod tests;

/// Local transfer policy. Eleven blocks match full record size, while
/// allowing a short final record. Timers are policy, not claimed native values.
#[derive(Clone, Copy, Debug)]
pub struct Policy {
    pub blocks_per_record: usize,
    pub retry_ms: u64,
    pub deadline_ms: u64,
    pub max_attempts: u8,
}
impl Default for Policy {
    fn default() -> Self {
        Self {
            blocks_per_record: 11,
            retry_ms: 1_000,
            deadline_ms: 60_000,
            max_attempts: 8,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Bound,
    Clock,
    Deadline,
    Attempts,
    State,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Phase {
    Start,
    Blocks(usize),
    Finish,
    Done,
}

/// One record is awaiting application acceptance at a time. Each transmission
/// of that record has a fresh receipt from the caller's connection.
pub struct Sender<T> {
    data: Option<Completed>,
    policy: Policy,
    phase: Phase,
    receipts: Vec<T>,
    last_sent: u64,
    attempts: u8,
    started: u64,
    now: u64,
    failed: Option<Error>,
}

impl<T: Copy + Eq> Sender<T> {
    pub fn new(data: Completed, policy: Policy, now: u64) -> Result<Self, Error> {
        if data.name.len() > MAX_NAME
            || data.bytes.len() > MAX_BYTES
            || !(1..=MAX_BLOCKS).contains(&policy.blocks_per_record)
            || policy.retry_ms == 0
            || policy.deadline_ms < policy.retry_ms
            || policy.max_attempts == 0
        {
            return Err(Error::Bound);
        }
        Ok(Self {
            data: Some(data),
            policy,
            phase: Phase::Start,
            receipts: Vec::new(),
            last_sent: now,
            attempts: 0,
            started: now,
            now,
            failed: None,
        })
    }
    fn clock(&mut self, now: u64) -> Result<(), Error> {
        if now < self.now {
            return Err(Error::Clock);
        }
        self.now = now;
        if let Some(error) = self.failed {
            return Err(error);
        }
        if self.phase != Phase::Done && now.saturating_sub(self.started) >= self.policy.deadline_ms
        {
            self.fail(Error::Deadline);
            return Err(Error::Deadline);
        }
        Ok(())
    }
    fn fail(&mut self, error: Error) {
        self.failed = Some(error);
        self.data = None;
    }
    pub fn done(&self) -> bool {
        self.phase == Phase::Done
    }
    pub fn waiting(&self) -> Option<T> {
        self.receipts
            .last()
            .copied()
            .filter(|_| self.failed.is_none())
    }
    /// Connection-owned receipts for the current record, bounded by max_attempts.
    /// On terminal failure these stay available to the caller for cleanup.
    pub fn receipts(&self) -> impl Iterator<Item = T> + '_ {
        self.receipts.iter().copied()
    }
    pub fn size(&self) -> Option<usize> {
        self.data.as_ref().map(|d| d.bytes.len())
    }
    fn record(&self) -> Option<Record> {
        let data = self.data.as_ref()?;
        Some(match self.phase {
            Phase::Start => Record::Start {
                name: data.name.clone(),
                bytes: data.bytes.len(),
            },
            Phase::Blocks(first) => Record::Blocks {
                first,
                blocks: data.bytes[first * BLOCK_BYTES..]
                    .chunks(BLOCK_BYTES)
                    .take(self.policy.blocks_per_record)
                    .map(<[u8]>::to_vec)
                    .collect(),
            },
            Phase::Finish => Record::Finish,
            Phase::Done => return None,
        })
    }
    /// Inspect the next record. Merely offering it does not consume a send or
    /// retry; socket/window backpressure can leave it pending unchanged.
    pub fn offer(&mut self, now: u64) -> Result<Option<Record>, Error> {
        self.clock(now)?;
        // A second Start would open the same receive handler again. Wait for
        // the peer's history to reject the original before reopening it.
        // A silent peer is still bounded by the transfer deadline above.
        if self.done()
            || (!self.receipts.is_empty()
                && (self.phase == Phase::Start || now - self.last_sent < self.policy.retry_ms))
        {
            return Ok(None);
        }
        if self.attempts >= self.policy.max_attempts {
            self.fail(Error::Attempts);
            return Err(Error::Attempts);
        }
        Ok(self.record())
    }
    /// Associate an actually sent record with its application receipt. A stale
    /// or different record cannot advance or overwrite this transfer.
    pub fn sent(&mut self, record: &Record, token: T, now: u64) -> Result<(), Error> {
        if self.offer(now)?.as_ref() != Some(record) || self.receipts.contains(&token) {
            return Err(Error::State);
        }
        self.receipts.push(token);
        self.last_sent = now;
        self.attempts += 1;
        Ok(())
    }
    /// A rejection applies to one attempt. Acceptance of any attempt completes
    /// this record and makes every other receipt for it obsolete.
    pub fn acknowledge(&mut self, token: T, accepted: bool, now: u64) -> Result<bool, Error> {
        self.clock(now)?;
        let Some(index) = self.receipts.iter().position(|&ticket| ticket == token) else {
            return Ok(false);
        };
        if !accepted {
            self.receipts.remove(index);
            return Ok(true);
        }
        let data = self.data.as_ref().ok_or(Error::State)?;
        self.phase = match self.phase {
            Phase::Start => {
                if data.bytes.is_empty() {
                    Phase::Finish
                } else {
                    Phase::Blocks(0)
                }
            }
            Phase::Blocks(first) => {
                let next = first + self.policy.blocks_per_record;
                if next >= data.bytes.len().div_ceil(BLOCK_BYTES) {
                    Phase::Finish
                } else {
                    Phase::Blocks(next)
                }
            }
            Phase::Finish => Phase::Done,
            Phase::Done => return Err(Error::State),
        };
        self.receipts.clear();
        self.attempts = 0;
        if self.done() {
            self.data = None;
        }
        Ok(true)
    }
}
