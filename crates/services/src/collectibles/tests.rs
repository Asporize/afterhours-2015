// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

use super::*;
use nfs_storage::{GarageSlots, MemoryRepository};
use nfs_world_core::items::{Definition, DefinitionClass, Derived, OwnershipLevel};

fn discount(id: u64, words: usize) -> ItemRecord {
    ItemRecord {
        id: ItemId::new(id).unwrap(),
        definition: DefinitionGuid([1; 16]),
        owner: None,
        state: items::OWNED,
        buy_price: 0,
        sell_price: 0,
        default_items: vec![],
        sub_items: vec![],
        derived: Derived::TimedDiscount {
            discount_percent: 10,
            start_time: [0; 24],
            end_time: [0; 24],
            applicable_item_ids: (0..words as u32).collect(),
            applicable_item_tag_ids: vec![],
        }
        .encode()
        .unwrap(),
    }
}

#[test]
fn donor_reward_must_fit_the_next_load_including_its_envelope() {
    let account = AccountId::from_owned_config([1; 16]).unwrap();
    let repo = MemoryRepository::default();
    repo.open(account).unwrap();
    let reward_guid = [2; 16];
    let reward = Definition {
        class: DefinitionClass::AirFilterItemData,
        buy_price: 20,
        sell_price: 10,
        quantity: 1,
        ownership_level: OwnershipLevel::Claimable,
        flags: Default::default(),
        sub_items: vec![],
        additional_items: vec![],
        default_derived: Some(Derived::Empty),
    };
    let catalog = InventoryCatalog::new(
        [
            (
                [1; 16],
                Definition {
                    class: DefinitionClass::TimedDiscountItemData,
                    default_derived: None,
                    ..reward.clone()
                },
            ),
            (reward_guid, reward),
        ],
        vec![],
    )
    .unwrap();
    // The donor adds 57 bytes. With these variable-length records the body
    // still fits, but the full load including its header would be four bytes over.
    let mut ops: Vec<_> = (1..=258)
        .map(|id| Op::Insert(discount(id, 986 + usize::from(id <= 193))))
        .collect();
    let table = key("CollectiblesTable");
    ops.extend([
        Op::SetGarage(GarageSlots::default()),
        Op::SetTable(table, Default::default()),
    ]);
    repo.apply(
        account,
        &Batch {
            id: 1,
            expected_generation: 0,
            ops,
        },
        Timestamp(1),
    )
    .unwrap();
    let load = || {
        let request = items::Request {
            sequence: 1,
            operation: items::LOAD_INVENTORY,
        }
        .encode();
        inventory::answer_load(&request, &repo, account, &catalog, 1, Timestamp(1))
            .unwrap()
            .unwrap()
            .bytes
    };
    assert_eq!(load().len(), items::MAX_BYTES - 53);
    let before = repo.snapshot(account).unwrap();
    let spot = Spot {
        key: 123,
        part: Some(reward_guid),
    };
    let pickup = || complete_with_message(&repo, account, &catalog, spot, Some(77), Timestamp(3));
    assert_eq!(
        try_pickup(&repo, account, &catalog, spot, Some(77), Timestamp(3)),
        Ok(Pickup::InventoryFull)
    );
    assert_eq!(pickup(), Err(inventory::Error::Wire(items::Error::Bound)));
    assert_eq!(repo.snapshot(account).unwrap(), before);

    // Releasing one word makes the very same grant fit exactly.
    repo.apply(
        account,
        &Batch {
            id: 2,
            expected_generation: before.generation,
            ops: vec![Op::Update(discount(1, 986))],
        },
        Timestamp(2),
    )
    .unwrap();
    assert!(pickup().unwrap());
    assert_eq!(load().len(), items::MAX_BYTES);
    let after = repo.snapshot(account).unwrap();
    assert_eq!(
        after.tables[&table].rows[&123][&key("Collected")],
        Value::Int(1)
    );
    let messages = crate::messages::rows(&after.tables, crate::messages::UNDERGROUND).unwrap();
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0].hash, 77);
    assert_eq!(
        after
            .items
            .values()
            .filter(|item| item.definition.0 == reward_guid && item.state == items::CLAIMABLE)
            .count(),
        1
    );
    assert!(!pickup().unwrap());
    assert_eq!(repo.snapshot(account).unwrap(), after);
}
