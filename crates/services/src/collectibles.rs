// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! One confirmed spot completion, including its installed reward, in one account batch.
use crate::{inventory, persistent::key, purchase};
use nfs_storage::{
    AccountId, Batch, DefinitionGuid, Error, InventoryRepository, ItemId, ItemRecord, Op,
    Timestamp, tables::Value,
};
use nfs_world_core::items::{self, Guid, InventoryCatalog};

/// An entry from the installed collectible roster. Network callers must first establish completion.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Spot {
    pub key: u32,
    pub part: Option<Guid>,
}

/// Returns true only for the transaction which first marks the spot collected.
pub fn complete(
    repository: &dyn InventoryRepository,
    account: AccountId,
    catalog: &InventoryCatalog,
    spot: Spot,
    now: Timestamp,
) -> Result<bool, inventory::Error> {
    complete_with_message(repository, account, catalog, spot, None, now)
}

/// Save the installed donor message alongside the reward so a failed or
/// repeated pickup cannot publish a second toast or leave a partial award.
pub fn complete_with_message(
    repository: &dyn InventoryRepository,
    account: AccountId,
    catalog: &InventoryCatalog,
    spot: Spot,
    message: Option<u32>,
    now: Timestamp,
) -> Result<bool, inventory::Error> {
    const NAMESPACE: u64 = 1 << 51;
    let table_key = key("CollectiblesTable");
    for _ in 0..8 {
        let snapshot = repository.snapshot(account)?;
        let mut table = snapshot
            .tables
            .get(&table_key)
            .ok_or(Error::Config)?
            .clone();
        let row = table.rows.entry(spot.key.into()).or_default();
        match row.get(&key("Collected")) {
            Some(Value::Int(1)) => return Ok(false),
            None | Some(Value::Int(0)) => {}
            _ => return Err(Error::Config.into()),
        }
        row.insert(key("Collected"), Value::Int(1));
        let mut ops = vec![Op::SetTable(table_key, table)];
        if let Some(guid) = spot.part {
            if let Some(hash) = message
                && let Some(append) =
                    crate::messages::append(&snapshot, crate::messages::UNDERGROUND, hash)?
            {
                ops.extend(append.ops);
            }
            let definition = catalog.definition(&guid)?;
            if !purchase::part_class(definition.class)
                || !definition.sub_items.is_empty()
                || !definition.additional_items.is_empty()
            {
                return Err(Error::Config.into());
            }
            let (first, allocation) = purchase::reserve_ids(&snapshot, 1)?;
            ops.extend([
                allocation,
                Op::Insert(ItemRecord {
                    id: ItemId::new(first).ok_or(Error::Bounds)?,
                    definition: DefinitionGuid(guid),
                    state: items::CLAIMABLE,
                    owner: None,
                    buy_price: definition.buy_price,
                    sell_price: definition.sell_price,
                    default_items: vec![],
                    sub_items: vec![],
                    derived: definition
                        .default_derived
                        .as_ref()
                        .ok_or(Error::Config)?
                        .encode()?,
                }),
            ]);
        }
        if snapshot.generation >= NAMESPACE {
            return Err(Error::Bounds.into());
        }
        match repository.apply(
            account,
            &Batch {
                id: NAMESPACE | snapshot.generation,
                expected_generation: snapshot.generation,
                ops,
            },
            now,
        ) {
            Ok(applied) if !applied.replayed => return Ok(true),
            Ok(_) | Err(Error::Conflict) => continue,
            Err(e) => return Err(e.into()),
        }
    }
    Err(Error::Conflict.into())
}
