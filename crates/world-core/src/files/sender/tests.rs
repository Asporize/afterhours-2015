// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

use super::*;
use crate::files::Receiver;

fn data(size: usize) -> Completed {
    Completed {
        name: b"Items".to_vec(),
        bytes: (0..size).map(|i| i as u8).collect(),
    }
}

#[test]
fn loss_rejection_and_obsolete_receipts_preserve_exact_output() {
    let expected = data(49_860);
    let mut s = Sender::new(expected.clone(), Policy::default(), 0).unwrap();
    let mut r = Receiver::default();
    let start = s.offer(0).unwrap().unwrap();
    s.sent(&start, 1, 0).unwrap();
    // A dropped Start is retried as soon as the peer reports the gap.
    assert_eq!(s.offer(999), Ok(None));
    assert_eq!(s.offer(1000), Ok(None));
    assert!(s.acknowledge(1, false, 1000).unwrap());
    assert_eq!(s.offer(1000), Ok(Some(start.clone())));
    s.sent(&start, 2, 1000).unwrap();
    r.receive(&start).unwrap();
    assert_eq!(s.offer(2750), Ok(None));
    assert_eq!(s.receipts().collect::<Vec<_>>(), [2]);
    assert!(s.acknowledge(2, true, 2751).unwrap());
    assert_eq!(s.receipts().count(), 0);
    assert!(!s.acknowledge(1, true, 2752).unwrap());
    let mut kinds = [0usize; 3];
    let mut now = 2753;
    while let Some(record) = s.offer(now).unwrap() {
        let wire = record.encode(s.size()).unwrap();
        let (decoded, used) = crate::files::decode(wire.span(), r.size()).unwrap();
        assert_eq!(used, wire.len());
        r.receive(&decoded).unwrap();
        kinds[match record {
            Record::Start { .. } => 0,
            Record::Blocks { .. } => 1,
            Record::Finish => 2,
        }] += 1;
        s.sent(&record, now, now).unwrap();
        if matches!(record, Record::Finish) {
            let first = now;
            now += 1000;
            s.sent(&record, now, now).unwrap();
            assert!(s.acknowledge(first, false, now).unwrap());
            assert_eq!(s.offer(now), Ok(None));
        }
        s.acknowledge(now, true, now).unwrap();
        now += 1;
    }
    assert_eq!(kinds, [0, 36, 1]);
    assert!(s.done());
    assert_eq!(s.size(), None);
    assert_eq!(r.take_completed(), Some(expected));
    assert!(!s.acknowledge(1, true, now).unwrap());
}

#[test]
fn deadline_retry_limit_clock_bounds_and_empty_transfer() {
    let policy = Policy {
        retry_ms: 10,
        deadline_ms: 100,
        max_attempts: 2,
        ..Policy::default()
    };
    let mut s = Sender::new(data(128), policy, 20).unwrap();
    assert_eq!(s.offer(19), Err(Error::Clock));
    let start = s.offer(20).unwrap().unwrap();
    assert_eq!(s.sent(&Record::Finish, 1, 20), Err(Error::State));
    s.sent(&start, 1, 20).unwrap();
    assert!(s.acknowledge(1, true, 21).unwrap());
    let blocks = s.offer(22).unwrap().unwrap();
    s.sent(&blocks, 1, 22).unwrap();
    s.sent(&blocks, 2, 32).unwrap();
    assert_eq!(s.offer(42), Err(Error::Attempts));
    assert_eq!((s.size(), s.waiting()), (None, None));
    assert_eq!(s.receipts().collect::<Vec<_>>(), [1, 2]);
    let mut rejected = Sender::new(data(1), policy, 0).unwrap();
    for ticket in 1..=u64::from(policy.max_attempts) {
        let start = rejected.offer(ticket).unwrap().unwrap();
        rejected.sent(&start, ticket, ticket).unwrap();
        assert!(rejected.acknowledge(ticket, false, ticket).unwrap());
    }
    assert_eq!(rejected.offer(3), Err(Error::Attempts));
    assert_eq!(rejected.receipts().count(), 0);
    let mut slow = Sender::<u64>::new(data(1), policy, 0).unwrap();
    assert_eq!(slow.offer(100), Err(Error::Deadline));
    assert_eq!(slow.size(), None);
    assert!(Sender::<u64>::new(data(MAX_BYTES + 1), policy, 0).is_err());
    assert!(
        Sender::<u64>::new(
            data(1),
            Policy {
                retry_ms: 0,
                ..policy
            },
            0
        )
        .is_err()
    );
    let mut empty = Sender::new(data(0), policy, 0).unwrap();
    for (t, record) in [
        (
            1,
            Record::Start {
                name: b"Items".to_vec(),
                bytes: 0,
            },
        ),
        (2, Record::Finish),
    ] {
        assert_eq!(empty.offer(t), Ok(Some(record.clone())));
        empty.sent(&record, t, t).unwrap();
        empty.acknowledge(t, true, t).unwrap();
    }
    assert!(empty.done());
}
