// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

use super::{Changed, CommandId, Error, Reason, apply, ledger};
use crate::{inventory, purchase::part_class};
use nfs_storage::{AccountId, InventoryRepository, ItemId, ItemRecord, Op, Snapshot, Timestamp};
use nfs_world_core::items::{self, ClaimRequest, DefinitionClass, InventoryCatalog};
use std::collections::BTreeSet;

/// Only unclaimed, standalone part instances can leave the inbox.
pub(super) fn part<'a>(
    snapshot: &'a Snapshot,
    catalog: &InventoryCatalog,
    id: ItemId,
) -> Result<&'a ItemRecord, Error> {
    let record = snapshot
        .items
        .get(&id)
        .ok_or(Error::Rejected(Reason::Owner))?;
    if record.owner.is_some()
        || record.state != items::CLAIMABLE
        || !record.sub_items.is_empty()
        || !record.default_items.is_empty()
        || !part_class(
            catalog
                .bindings()
                .class(&record.definition.0)
                .map_err(inventory::Error::from)?,
        )
        || snapshot
            .items
            .values()
            .any(|other| other.references().any(|r| r == id))
    {
        return Err(Error::Rejected(Reason::Owner));
    }
    Ok(record)
}

pub fn claim(
    repository: &dyn InventoryRepository,
    account: AccountId,
    catalog: &InventoryCatalog,
    command: CommandId,
    request: &ClaimRequest,
    now: Timestamp,
) -> Result<Changed, Error> {
    // The account receipt retains at most 2048 bytes of request data.
    if request.sequence != command.sequence
        || request.items.is_empty()
        || request.items.len() > (2048 - 17) / 8
        || request.items.iter().collect::<BTreeSet<_>>().len() != request.items.len()
    {
        return Err(Error::Rejected(Reason::Shape));
    }
    let bytes = request.encode().map_err(inventory::Error::from)?;
    for _ in 0..8 {
        let snapshot = repository.snapshot(account)?;
        if let Some(items) = ledger::replay(&snapshot, command, &bytes, catalog.bindings())? {
            return Ok(Changed {
                snapshot,
                items,
                replayed: true,
            });
        }
        let vehicle = ItemId::new(request.vehicle)
            .and_then(|id| snapshot.items.get(&id))
            .ok_or(Error::Rejected(Reason::Owner))?;
        if vehicle.owner.is_some()
            || vehicle.state != items::OWNED
            || snapshot
                .garage
                .is_none_or(|slots| !slots.0.contains(&Some(vehicle.id)))
            || catalog
                .bindings()
                .class(&vehicle.definition.0)
                .map_err(inventory::Error::from)?
                != DefinitionClass::RaceVehicleItemData
        {
            return Err(Error::Rejected(Reason::Owner));
        }
        let mut proposed = snapshot.clone();
        let mut ops = Vec::new();
        for &id in &request.items {
            let id = ItemId::new(id).ok_or(Error::Rejected(Reason::Shape))?;
            let mut item = part(&snapshot, catalog, id)?.clone();
            item.state = items::OWNED;
            item.owner = Some(vehicle.id);
            proposed.items.insert(id, item.clone());
            ops.push(Op::Update(item));
        }
        let items = inventory::collection(&proposed, catalog.bindings())?
            .for_roots(request.items.clone())
            .map_err(inventory::Error::from)?;
        ops.extend(ledger::record(
            &snapshot,
            command,
            &bytes,
            &items,
            catalog.bindings(),
        )?);
        if apply(repository, account, &snapshot, ops, now)? {
            return Ok(Changed {
                snapshot: repository.snapshot(account)?,
                items,
                replayed: false,
            });
        }
    }
    Err(nfs_storage::Error::Conflict.into())
}
