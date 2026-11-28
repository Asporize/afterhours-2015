// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

use super::{CLAIM_ITEMS, Error, MAX_COLLECTION, Reader, Writer};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ClaimRequest {
    pub sequence: u32,
    pub items: Vec<u64>,
    pub vehicle: u64,
}

impl ClaimRequest {
    pub fn decode(bytes: &[u8]) -> Result<Self, Error> {
        let mut reader = Reader::new(bytes)?;
        let sequence = reader.u32()?;
        if reader.u8()? != CLAIM_ITEMS {
            return Err(Error::Shape);
        }
        let count = reader.u32()? as usize;
        if count > MAX_COLLECTION {
            return Err(Error::Bound);
        }
        let items = (0..count).map(|_| reader.u64()).collect::<Result<_, _>>()?;
        let vehicle = reader.u64()?;
        reader.finish()?;
        Ok(Self {
            sequence,
            items,
            vehicle,
        })
    }
    pub fn encode(&self) -> Result<Vec<u8>, Error> {
        if self.items.len() > MAX_COLLECTION {
            return Err(Error::Bound);
        }
        let mut writer = Writer::default();
        writer.u32(self.sequence)?;
        writer.bytes(&[CLAIM_ITEMS])?;
        writer.u32(self.items.len() as u32)?;
        for &id in &self.items {
            writer.u64(id)?;
        }
        writer.u64(self.vehicle)?;
        Ok(writer.0)
    }
}
