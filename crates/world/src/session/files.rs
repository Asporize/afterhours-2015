// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

use super::{Event, Host, Output, Stage, application};
use crate::{
    bits::BitWriter,
    files::{
        Completed, Record,
        sender::{Error, Policy, Sender},
    },
};
use application::delivery::{Status, Ticket};

pub(super) type Outgoing = Sender<Ticket>;

pub(super) fn release_receipts(file: &Outgoing, application: &mut application::Application) {
    for ticket in file.receipts() {
        application.release_delivery(ticket);
    }
}

fn observe_receipts(
    file: &mut Outgoing,
    application: &mut application::Application,
    now: u64,
) -> Result<(), Error> {
    let mut rejected = Vec::new();
    let mut accepted = None;
    for ticket in file.receipts() {
        match application.delivery_status(ticket) {
            Some(Status::Pending) => {}
            Some(Status::Accepted) => accepted = Some(ticket),
            Some(Status::Rejected) => rejected.push(ticket),
            None => return Err(Error::State),
        }
    }
    if let Some(ticket) = accepted {
        // The first acceptance advances the record and invalidates all copies.
        let receipts: Vec<_> = file.receipts().collect();
        file.acknowledge(ticket, true, now)?;
        for receipt in receipts {
            application.release_delivery(receipt);
        }
    } else {
        for ticket in rejected {
            file.acknowledge(ticket, false, now)?;
            application.release_delivery(ticket);
        }
    }
    Ok(())
}

impl Host {
    pub fn queue_file(&mut self, handler: u8, data: &Completed, now: u64) -> Result<(), Error> {
        let index = handler
            .checked_sub(4)
            .filter(|i| *i < 2)
            .ok_or(Error::Bound)? as usize;
        if !matches!(&self.stage, Stage::Running { application, .. }
            if application.phase_name() == application::PhaseName::Sequenced)
            || self.files[index].is_some()
        {
            return Err(Error::State);
        }
        if data.name.len() > crate::files::MAX_NAME || data.bytes.len() > crate::files::MAX_BYTES {
            return Err(Error::Bound);
        }
        self.files[index] = Some(Sender::new(data.clone(), Policy::default(), now)?);
        Ok(())
    }

    pub fn cancel_file(&mut self, handler: u8) -> bool {
        let Some(index) = handler.checked_sub(4).filter(|i| *i < 2) else {
            return false;
        };
        let Some(file) = self.files[index as usize].take() else {
            return false;
        };
        if let Stage::Running { application, .. } = &mut self.stage {
            release_receipts(&file, application);
        }
        true
    }

    pub(super) fn poll_files(
        files: &mut [Option<Outgoing>; 2],
        application: &mut application::Application,
        link: &mut crate::link::Link,
        now: u64,
        out: &mut Output,
    ) {
        for (index, slot) in files.iter_mut().enumerate() {
            let Some(file) = slot else { continue };
            let handler = index as u8 + 4;
            let result = (|| -> Result<(), Error> {
                observe_receipts(file, application, now)?;
                let Some(record) = file.offer(now)? else {
                    return Ok(());
                };
                let body = record.encode(file.size()).map_err(|_| Error::Bound)?;
                let mut bits = BitWriter::new();
                bits.put(1 << handler, 6).put_span(body.span()).align();
                if bits.len() > application::OUTBOUND_FRAME_BITS {
                    return Err(Error::Bound);
                }
                let (ticket, bodies) = match application
                    .send_tracked_frame(bits.span(), super::DEFAULT_FRAGMENT_BITS)
                {
                    Ok(sent) => sent,
                    Err(application::Error::Window) => return Ok(()),
                    Err(error) => {
                        out.events.push(Event::ApplicationError(error));
                        return Err(Error::State);
                    }
                };
                if let Err(error) = file.sent(&record, ticket, now) {
                    application.release_delivery(ticket);
                    return Err(error);
                }
                for body in bodies {
                    match link.send_application(&body, now) {
                        Ok(wire) => out.send.push(wire),
                        Err(error) => out.events.push(Event::Link(error)),
                    }
                }
                let kind = match record {
                    Record::Start { .. } => 1,
                    Record::Blocks { .. } => 2,
                    Record::Finish => 3,
                };
                out.events.push(Event::FileRecord { handler, kind });
                Ok(())
            })();
            if let Err(error) = result {
                release_receipts(file, application);
                *slot = None;
                out.events.push(Event::FileError { handler, error });
            } else if file.done() {
                *slot = None;
                out.events.push(Event::FileComplete { handler });
            }
        }
    }
}
