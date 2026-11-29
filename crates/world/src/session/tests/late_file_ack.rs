// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

use super::*;
use crate::files::{Completed, Receiver, Record, sender::Policy as FilePolicy};

fn offered(client: &Client, output: Output, size: Option<usize>) -> (u16, Record) {
    let mut records = Vec::new();
    for wire in &output.send {
        for (bytes, bits) in host_frames(client, std::slice::from_ref(wire)) {
            let frame = frame::parse_with_files(
                BitSpan::new(&bytes, 0, bits).unwrap(),
                frame::Direction::FromHost,
                [size, None],
            )
            .unwrap();
            for (handler, record) in frame.files {
                assert_eq!(handler, 4);
                let body = client.open(wire).unwrap();
                let sequence = nfs_protocol::world::envelope::ZeroTail::new(1600)
                    .unwrap()
                    .decode(&body)
                    .unwrap()
                    .sequence()
                    .unwrap()
                    .number()
                    .value();
                records.push((sequence, record));
            }
        }
    }
    let [offer] = records.try_into().expect("one outgoing file record");
    offer
}

#[test]
fn delayed_start_ack_after_retry_advances_once_and_allows_next_file() {
    let (mut host, mut client, mut listener, mut now) = established_with_content();
    let mut number = 3;
    let mut acknowledge = |host: &mut Host, client: &mut Client, sequence: u16, now: u64| {
        let mut control = crate::bits::BitWriter::new();
        control.put(1, 1).put(1, 4);
        // Only this host sequence is acknowledged.
        let body = application::sequenced(HOST_SELECTOR, number, sequence, 1, &control);
        number += 1;
        host.receive(&client.app(&body), now, &mut listener);
    };
    let mut receiver = Receiver::default();
    for (delay, name) in [(true, b"First".as_slice()), (false, b"Next".as_slice())] {
        let file = Completed {
            name: name.to_vec(),
            bytes: vec![1, 7, 2, 11],
        };
        host.queue_file(4, &file, now).unwrap();
        now += 1;
        let (first, start) = offered(&client, host.poll(now), receiver.size());
        assert!(matches!(start, Record::Start { .. }));
        receiver.receive(&start).unwrap();
        let retry = if delay {
            now += FilePolicy::default().retry_ms + 1;
            let (retry, repeated) = offered(&client, host.poll(now), receiver.size());
            assert_eq!(repeated, start);
            assert_ne!(retry, first);
            Some(retry)
        } else {
            None
        };

        acknowledge(&mut host, &mut client, first, now + 1);
        now += 2;
        let (block_sequence, blocks) = offered(&client, host.poll(now), receiver.size());
        assert!(matches!(blocks, Record::Blocks { first: 0, .. }));
        receiver.receive(&blocks).unwrap();
        if let Some(retry) = retry {
            // A later acknowledgement of the repeated Start cannot release Blocks.
            acknowledge(&mut host, &mut client, retry, now + 1);
            now += 2;
            let out = host.poll(now);
            assert!(!out.events.iter().any(|e| matches!(
                e,
                Event::FileRecord { .. } | Event::FileComplete { .. } | Event::FileError { .. }
            )));
        }
        acknowledge(&mut host, &mut client, block_sequence, now + 1);
        now += 2;
        let (finish_sequence, finish) = offered(&client, host.poll(now), receiver.size());
        assert_eq!(finish, Record::Finish);
        receiver.receive(&finish).unwrap();
        acknowledge(&mut host, &mut client, finish_sequence, now + 1);
        now += 2;
        assert!(
            host.poll(now)
                .events
                .contains(&Event::FileComplete { handler: 4 })
        );
        assert_eq!(receiver.take_completed(), Some(file));
        assert_eq!(receiver.take_completed(), None);
        assert_eq!(host.files_pending(), 0);
        now += 1;
    }
    assert_eq!(host.failures(), Failures::default());
}
