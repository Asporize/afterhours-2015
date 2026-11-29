// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The intro participant's world volume memberships (career start, E1194).
//! The official host adds the participant to the event start volumes and
//! switches the start areas' map notifications on as each drive starts (leave
//! `opening`: 122317, 572121, 756224 ms); entering `loading_garage` (298018,
//! 1127014 ms) or `relocating` (747725 ms) removes the memberships, and a
//! relocation also switches the notifications off, as the selection exit does
//! (562319 ms). The activity memberships follow `alive` in the same frame,
//! all 30 at every one of its nine transitions, from the first drive
//! (123619 ms) through the garage request (290318 ms) and the movies to the
//! final return (1119119 ms). Spot volumes are joined and left in the first
//! drive's burst only. Starting a drive reserves the entire ordered handoff
//! with the owned mode transaction; the session's FIFO spreads publication
//! over reply-sized frames. Other transitions observe accepted notifications
//! (`rpc_sent`, `entry_sent`) and reconcile their membership changes in batches.
use super::*;
use crate::prologue::volumes::WorldVolumes;
use nfs_content::events::discovery::Endpoint as Site;
use nfs_world::{
    game_mode::Arguments,
    participants::{Call, Notification},
};

/// Calls published per world loop pass (one reply group).
const BATCH: usize = 15;
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum Pulse {
    #[default]
    Never,
    Joining,
    Leaving,
    Done,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
struct Wanted {
    events: bool,
    activities: bool,
    notifications: bool,
    spots: Pulse,
    /// A participant after the intro: the spots stay with the activities
    /// (official E912: joined in the Alive Enter burst, no pulse).
    normal: bool,
}

/// One membership (`Some` participant) or map notification (`None`) change.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::net::players) struct Change {
    pub participant: Option<u16>,
    pub site: Site,
    pub join: bool,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(in crate::net::players) struct State {
    wanted: BTreeMap<u16, Wanted>,
    // Projection of output reserved in the listener's FIFO, not a client ack.
    // A driving transaction commits this together with its complete output.
    published: BTreeSet<(Option<u16>, Site)>,
}

impl State {
    /// Whether the participant's membership of `site` is published.
    pub fn member(&self, participant: u16, site: Site) -> bool {
        self.published.contains(&(Some(participant), site))
    }
    /// Whether a participant after the intro is in free roam with all of
    /// its wanted memberships published (official E912: its presentation
    /// follows them).
    pub fn settled(
        &self,
        participant: u16,
        volumes: &WorldVolumes,
        resolvable: impl Fn(Site) -> bool,
    ) -> bool {
        self.wanted
            .get(&participant)
            .is_some_and(|w| w.normal && w.activities)
            && self
                .desired(volumes)
                .into_iter()
                .filter(|&(who, site)| who == Some(participant) && resolvable(site))
                .all(|key| self.published.contains(&key))
    }
    /// Update what participants should be in from notifications the session
    /// has just accepted, in send order; `following` are the calls queued
    /// after `calls`. A participant after the intro follows Alive with the
    /// activity and spot memberships only (official E912 76.538-77.537 s, in
    /// the Alive Enter frame and the next ones; the release at the Alive
    /// Leave is inferred from the intro). Its event start volumes belong to
    /// the owned events.
    pub fn observe<'a>(
        &mut self,
        participants: &Lifecycle,
        calls: &'a [HostRpc],
        following: impl Iterator<Item = &'a HostRpc> + Clone,
    ) {
        let (Some(intro), Some(lifecycle)) = (
            participants.intro_bindings(),
            participants.lifecycle_bindings(),
        ) else {
            return;
        };
        for (index, call) in calls.iter().enumerate() {
            let HostRpc::Participant(Notification {
                endpoint,
                participant,
                call: kind,
            }) = *call
            else {
                continue;
            };
            let enter = matches!(kind, Call::Enter);
            let leave = matches!(kind, Call::Leave);
            if participants.intro_chapter(participant).is_none() {
                if endpoint == intro.alive
                    && (enter || leave)
                    && participants.stage(participant).is_some()
                {
                    let wanted = self.wanted.entry(participant).or_default();
                    wanted.normal = true;
                    wanted.activities = enter;
                }
                continue;
            }
            let wanted = self.wanted.entry(participant).or_default();
            if endpoint == intro.opening && leave {
                wanted.events = true;
                wanted.notifications = true;
            } else if endpoint == intro.alive {
                wanted.activities = enter;
                if enter && wanted.spots == Pulse::Never {
                    wanted.spots = Pulse::Joining;
                }
            } else if endpoint == lifecycle.loading_garage && enter {
                wanted.events = false;
            } else if endpoint == intro.relocating && enter {
                wanted.events = false;
                wanted.notifications = false;
            } else if endpoint == lifecycle.composite && leave {
                // Toward the first race, not into customization (1247625 ms).
                let next =
                    calls[index + 1..]
                        .iter()
                        .chain(following.clone())
                        .find_map(|c| match c {
                            HostRpc::Participant(n)
                                if n.participant == participant && n.call == Call::Enter =>
                            {
                                Some(n.endpoint)
                            }
                            _ => None,
                        });
                if next != Some(lifecycle.customization) {
                    wanted.notifications = false;
                }
            }
        }
    }

    /// Stage the subscriptions that must precede Alive. The caller works on a
    /// clone and reserves the complete drive transaction before committing it.
    pub(super) fn before_alive(
        &mut self,
        volumes: &WorldVolumes,
        players: &Players,
        participant: u16,
    ) -> Result<Vec<HostRpc>, replication::Error> {
        let wanted = self.wanted.entry(participant).or_default();
        wanted.events = true;
        wanted.notifications = true;
        let mut changes = Vec::new();
        let mut seen = BTreeSet::new();
        for event in &volumes.event_order {
            for &site in &event.notifications {
                let key = (None, site);
                if !self.published.contains(&key) && seen.insert(key) {
                    changes.push(Change {
                        participant: None,
                        site,
                        join: true,
                    });
                }
            }
            let key = (Some(participant), event.volume);
            if !self.published.contains(&key) && seen.insert(key) {
                changes.push(Change {
                    participant: Some(participant),
                    site: event.volume,
                    join: true,
                });
            }
        }
        // A partial catalog must not silently release the downstream state.
        if volumes
            .event_order
            .iter()
            .map(|e| e.volume)
            .collect::<BTreeSet<_>>()
            != volumes.events
            || volumes
                .event_order
                .iter()
                .flat_map(|e| e.notifications.iter().copied())
                .collect::<BTreeSet<_>>()
                != volumes.notifications
        {
            return Err(replication::Error::Shape);
        }
        self.reserve(players, changes)
    }

    /// Driving subscriptions follow Alive but precede the drive-mode callback.
    pub(super) fn after_alive(
        &mut self,
        volumes: &WorldVolumes,
        players: &Players,
        participant: u16,
    ) -> Result<Vec<HostRpc>, replication::Error> {
        let wanted = self.wanted.entry(participant).or_default();
        wanted.activities = true;
        let pulse = matches!(wanted.spots, Pulse::Never | Pulse::Joining);
        if pulse {
            wanted.spots = Pulse::Leaving;
        }
        let expected: BTreeSet<_> = volumes.activities.union(&volumes.spots).copied().collect();
        if volumes
            .driving_order
            .iter()
            .copied()
            .collect::<BTreeSet<_>>()
            != expected
            || volumes.driving_order.len() != expected.len()
        {
            return Err(replication::Error::Shape);
        }
        let changes = volumes
            .driving_order
            .iter()
            .copied()
            .filter(|site| {
                volumes.activities.contains(site) || pulse && volumes.spots.contains(site)
            })
            .filter(|&site| !self.published.contains(&(Some(participant), site)))
            .map(|site| Change {
                participant: Some(participant),
                site,
                join: true,
            })
            .collect();
        self.reserve(players, changes)
    }

    /// The once-only spot pulse leaves after the drive callback and before the
    /// canceller callback. Repeated chapters retain their completed pulse.
    pub(super) fn after_drive(
        &mut self,
        volumes: &WorldVolumes,
        players: &Players,
        participant: u16,
    ) -> Result<Vec<HostRpc>, replication::Error> {
        if self
            .wanted
            .get(&participant)
            .is_none_or(|w| w.spots != Pulse::Leaving)
        {
            return Ok(Vec::new());
        }
        let changes = volumes
            .driving_order
            .iter()
            .copied()
            .filter(|site| volumes.spots.contains(site))
            .filter(|&site| self.published.contains(&(Some(participant), site)))
            .map(|site| Change {
                participant: Some(participant),
                site,
                join: false,
            })
            .collect();
        let calls = self.reserve(players, changes)?;
        self.wanted
            .get_mut(&participant)
            .expect("existing owner")
            .spots = Pulse::Done;
        Ok(calls)
    }

    fn reserve(
        &mut self,
        players: &Players,
        changes: Vec<Change>,
    ) -> Result<Vec<HostRpc>, replication::Error> {
        if changes.len() > nfs_world::session::MAX_RPC_QUEUE {
            return Err(replication::Error::Bound);
        }
        let calls = changes
            .iter()
            .map(|change| encode_change(players, change))
            .collect::<Result<Vec<_>, _>>()?;
        for change in changes {
            let key = (change.participant, change.site);
            if change.join {
                self.published.insert(key);
            } else {
                self.published.remove(&key);
            }
        }
        Ok(calls)
    }

    /// Drop memberships the world no longer holds, without removal calls:
    /// participants that left (their memberships went with their objects) and
    /// endpoints whose scene is gone.
    pub fn forget(&mut self, gone: impl Fn(u16) -> bool, resolvable: impl Fn(Site) -> bool) {
        self.wanted.retain(|&participant, _| !gone(participant));
        self.published
            .retain(|&(participant, site)| !participant.is_some_and(&gone) && resolvable(site));
    }

    fn desired(&self, volumes: &WorldVolumes) -> BTreeSet<(Option<u16>, Site)> {
        let mut desired = BTreeSet::new();
        for (&participant, wanted) in &self.wanted {
            let who = Some(participant);
            if wanted.events {
                desired.extend(volumes.events.iter().map(|&s| (who, s)));
            }
            if wanted.activities {
                desired.extend(volumes.activities.iter().map(|&s| (who, s)));
            }
            if wanted.spots == Pulse::Joining || (wanted.normal && wanted.activities) {
                desired.extend(volumes.spots.iter().map(|&s| (who, s)));
            }
            if wanted.notifications {
                desired.extend(volumes.notifications.iter().map(|&s| (None, s)));
            }
        }
        desired
    }

    /// The next changes toward what is wanted, at most `budget` (and one
    /// batch): removals first, then joins in the authored driving order
    /// (official E912 76.538 s: the narrative locations in the Alive Enter
    /// frame, the other families after), the rest after them. Endpoints the
    /// world cannot resolve are left out.
    pub fn plan(
        &self,
        volumes: &WorldVolumes,
        budget: usize,
        resolvable: impl Fn(Site) -> bool,
    ) -> Vec<Change> {
        let desired: BTreeSet<_> = self
            .desired(volumes)
            .into_iter()
            .filter(|&(_, site)| resolvable(site))
            .collect();
        let change = |&(participant, site): &(Option<u16>, Site), join| Change {
            participant,
            site,
            join,
        };
        let rank: BTreeMap<Site, usize> = volumes
            .driving_order
            .iter()
            .enumerate()
            .map(|(index, &site)| (site, index))
            .collect();
        let mut joins: Vec<_> = desired.difference(&self.published).collect();
        joins.sort_by_key(|(_, site)| rank.get(site).copied().unwrap_or(usize::MAX));
        self.published
            .difference(&desired)
            .map(|item| change(item, false))
            .chain(joins.into_iter().map(|item| change(item, true)))
            .take(budget.min(BATCH))
            .collect()
    }

    /// Record published changes and move each spot pulse along once its
    /// joins (then its leaves) are all out.
    pub fn commit(
        &mut self,
        volumes: &WorldVolumes,
        changes: &[Change],
        resolvable: impl Fn(Site) -> bool,
    ) {
        for change in changes {
            if change.join {
                self.published.insert((change.participant, change.site));
            } else {
                self.published.remove(&(change.participant, change.site));
            }
        }
        for (&participant, wanted) in &mut self.wanted {
            let mut spots = volumes.spots.iter().filter(|&&s| resolvable(s));
            match wanted.spots {
                Pulse::Joining
                    if spots.all(|&s| self.published.contains(&(Some(participant), s))) =>
                {
                    wanted.spots = Pulse::Leaving;
                }
                Pulse::Leaving
                    if !spots.any(|&s| self.published.contains(&(Some(participant), s))) =>
                {
                    wanted.spots = Pulse::Done;
                }
                _ => {}
            }
        }
    }
}

fn encode_change(players: &Players, change: &Change) -> Result<HostRpc, replication::Error> {
    let world = players.objects();
    let (scene, selector) = world
        .scene_endpoint(change.site.scene_key, change.site.serializer)
        .ok_or(replication::Error::UnknownObject)?;
    let arguments = if change.join && change.participant.is_some() {
        Arguments::VolumeEntry {
            value: 0,
            flag: false,
        }
    } else {
        Arguments::None
    };
    Ok(HostRpc::GameMode(crate::event_logic::call(
        world,
        scene,
        selector,
        u32::from(!change.join),
        change.participant,
        arguments,
    )?))
}

impl PlayerListener {
    /// The session accepted the front queued RPC. Every notification passes
    /// here once, whichever producer queued it.
    pub(in crate::net) fn rpc_sent(&mut self, (published, queued): (usize, usize)) {
        let Some(sent) = self.pending_rpcs.pop_front() else {
            return;
        };
        if let Some(vista) = &mut self.vista {
            vista.admitted(
                sent,
                vista::Publication::Rpc(published.saturating_add(queued)),
            );
        }
        self.world_volumes
            .observe(&self.participants, &[sent], self.pending_rpcs.iter());
    }

    /// The session accepted the front transition entry with its calls.
    pub(in crate::net) fn entry_sent(&mut self, (published, queued): (usize, usize)) {
        let Some((_, calls)) = self.pending_entries.pop_front() else {
            return;
        };
        if let Some(vista) = &mut self.vista {
            for &call in &calls {
                vista.admitted(
                    call,
                    vista::Publication::Entry(published.saturating_add(queued)),
                );
            }
        }
        self.world_volumes
            .observe(&self.participants, &calls, std::iter::empty());
    }

    /// Publish the next batch of intro world volume changes. Transition
    /// entries go first; a full RPC queue defers the batch.
    pub(in crate::net::players) fn advance_world_volumes(
        &mut self,
        now_ms: u64,
    ) -> Result<(), replication::Error> {
        if !self.pending_entries.is_empty() {
            return Ok(());
        }
        // Starting a drive reserves its whole causal publication in
        // advance_prologue. Do not race that transaction with partial sweeps.
        if self
            .participants
            .intro_participants()
            .any(|p| self.participants.stage(p) == Some(Stage::IntroStartingDrive))
        {
            return Ok(());
        }
        let Some(content) = self.prologue.clone() else {
            return Ok(());
        };
        let world = self.players.objects();
        self.world_volumes.forget(
            |participant| world.get(participant).is_none(),
            |site| {
                world
                    .scene_endpoint(site.scene_key, site.serializer)
                    .is_some()
            },
        );
        let budget = nfs_world::session::MAX_RPC_QUEUE
            .saturating_sub(self.pending_rpcs.len())
            .saturating_sub(BATCH);
        let resolvable = |site: Site| {
            world
                .scene_endpoint(site.scene_key, site.serializer)
                .is_some()
        };
        let changes = self
            .world_volumes
            .plan(&content.volumes, budget, resolvable);
        if changes.is_empty() {
            return Ok(());
        }
        let mut calls = Vec::with_capacity(changes.len());
        for change in &changes {
            calls.push(encode_change(&self.players, change)?);
        }
        let count = |member: bool, join: bool| {
            changes
                .iter()
                .filter(|c| c.participant.is_some() == member && c.join == join)
                .count()
        };
        tracing::info!(
            now_ms,
            joins = count(true, true),
            leaves = count(true, false),
            shown = count(false, true),
            hidden = count(false, false),
            "world volume batch"
        );
        self.pending_rpcs.extend(calls);
        for change in &changes {
            if !change.join
                && let Some(participant) = change.participant
                && let Some(presence) = self.activity_inside.get_mut(&(participant, change.site))
            {
                presence.inside = false;
            }
        }
        let world = self.players.objects();
        self.world_volumes
            .commit(&content.volumes, &changes, |site| {
                world
                    .scene_endpoint(site.scene_key, site.serializer)
                    .is_some()
            });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nfs_protocol::world::rpc::{Envelope, Limits, RouteProfile};
    use std::sync::Arc;

    mod map_counts;
    mod urbex;

    fn site(serializer: usize) -> Site {
        Site {
            scene_key: 909,
            serializer,
        }
    }

    fn ordered_volumes() -> WorldVolumes {
        use crate::prologue::volumes::EventVolume;
        WorldVolumes {
            events: (1..=20).map(site).collect(),
            activities: [site(70)].into(),
            spots: [site(71), site(72)].into(),
            notifications: (31..=50).map(site).collect(),
            event_order: (1..=20)
                .rev()
                .map(|i| EventVolume {
                    volume: site(i),
                    notifications: vec![site(i + 30)],
                })
                .collect(),
            driving_order: vec![site(71), site(70), site(72)],
            collectibles: Vec::new(),
            vista_views: Vec::new(),
            cop_patrols: BTreeSet::new(),
        }
    }

    fn decoded(call: HostRpc) -> (Vec<u16>, u16, u32) {
        let wire = call.encode().unwrap();
        let envelope = Envelope::decode(
            wire.span(),
            Limits {
                max_input_bits: 512,
                max_references: 2,
                max_payload_bytes: 16,
            },
        )
        .unwrap();
        let route = envelope.route(RouteProfile::ClientReceive).unwrap();
        (
            envelope.references().to_vec(),
            route.selector(),
            route.method_index(),
        )
    }

    fn at_drive_boundary() -> (PlayerListener, u16, HostRpc) {
        let (mut listener, participant, _) = super::super::tests::setup();
        let intro = listener.participants.intro_bindings().unwrap();
        assert!(matches!(
            listener.participants.intro_teleport_begin(participant),
            Outcome::Advanced(_)
        ));
        for (endpoint, method) in [(intro.teleport, 3), (intro.render_ready, 0)] {
            let mut payload = nfs_world::bits::BitWriter::new();
            payload
                .put(endpoint.selector.into(), 9)
                .put(method, 32)
                .align();
            let mut request = nfs_world::bits::BitWriter::new();
            request
                .put(0, 32)
                .put(0, 32)
                .put(2, 8)
                .put(endpoint.scene.into(), 13)
                .put(participant.into(), 13)
                .put(payload.bytes().len() as u64, 9)
                .put_span(payload.span());
            assert!(matches!(
                listener
                    .participants
                    .receive_intro(request.span(), |_| true)
                    .unwrap(),
                Some(Outcome::Advanced(_))
            ));
        }
        let Outcome::Advanced(leave) = listener.participants.intro_opening_complete(participant)
        else {
            panic!()
        };
        Arc::make_mut(listener.prologue.as_mut().unwrap()).volumes = ordered_volumes();
        (listener, participant, HostRpc::Participant(leave[0]))
    }

    #[test]
    fn drive_publication_reservation_rolls_back_under_pressure_then_queues_once() {
        let (mut listener, participant, leave) = at_drive_boundary();
        let mut host = crate::net::players::test_wire::session_host();
        for section in split_scenes(
            listener.players.objects().snapshot(),
            nfs_world::application::OUTBOUND_FRAME_BITS - 96,
        )
        .unwrap()
        {
            host.queue_replication(section).unwrap();
        }
        listener
            .pending_rpcs
            .resize(nfs_world::session::MAX_RPC_QUEUE - 1, leave);
        let before = listener.players.objects().snapshot();
        let volumes = listener.world_volumes.clone();
        listener.advance_prologue().unwrap();
        assert_eq!(listener.players.objects().snapshot(), before);
        assert_eq!(listener.world_volumes, volumes);
        assert!(listener.intro_modes.is_empty());
        assert_eq!(
            listener.participants.stage(participant),
            Some(Stage::IntroStartingDrive)
        );
        assert!(listener.pending.is_empty());
        // Relieve listener pressure through actual session acceptance. The
        // host now has only one RPC slot, exercising partial admission too.
        crate::net::players::test_wire::flush(&mut listener, &mut host).unwrap();
        assert!(listener.pending_rpcs.is_empty());
        listener.advance_prologue().unwrap();
        assert_eq!(
            listener.participants.stage(participant),
            Some(Stage::FreeRoam)
        );
        let calls: Vec<_> = listener.pending_rpcs.iter().copied().collect();
        let alive = calls.iter().position(|c| matches!(c, HostRpc::Participant(n)
            if n.endpoint == listener.participants.intro_bindings().unwrap().alive && n.call == Call::Enter)).unwrap();
        assert_eq!(
            alive, 40,
            "twenty notification/membership pairs precede Alive"
        );
        let (drive, canceller, _) = &listener.intro_modes[&participant];
        let joined = |ghost| {
            calls
                .iter()
                .position(|c| {
                    matches!(c, HostRpc::GameMode(g)
            if g.method == 4 && g.reference == Some(ghost))
                })
                .unwrap()
        };
        assert!(alive + 3 < joined(drive.ghost));
        assert!(joined(drive.ghost) + 2 < joined(canceller.ghost));
        let created: BTreeSet<_> = listener
            .pending
            .iter()
            .flat_map(|s| s.records.iter().map(|r| r.id))
            .collect();
        assert!(created.contains(&drive.ghost) && created.contains(&canceller.ghost));
        crate::net::players::test_wire::flush(&mut listener, &mut host).unwrap();
        assert_eq!(
            listener.pending_rpcs.iter().copied().collect::<Vec<_>>(),
            calls[1..]
        );
        let retained = listener.pending_rpcs.clone();
        let objects = listener.players.objects().snapshot();
        let volumes = listener.world_volumes.clone();
        listener.advance_prologue().unwrap();
        crate::net::players::test_wire::flush(&mut listener, &mut host).unwrap();
        assert_eq!(listener.pending_rpcs, retained);
        assert_eq!(listener.players.objects().snapshot(), objects);
        assert_eq!(listener.world_volumes, volumes);
    }

    #[test]
    fn an_unresolvable_required_subscription_does_not_release_alive_or_create_modes() {
        let (mut listener, participant, _) = at_drive_boundary();
        let content = Arc::make_mut(listener.prologue.as_mut().unwrap());
        content.volumes.events.insert(site(500));
        content
            .volumes
            .event_order
            .push(crate::prologue::volumes::EventVolume {
                volume: site(500),
                notifications: vec![],
            });
        let before = listener.players.objects().snapshot();
        let volumes = listener.world_volumes.clone();
        assert_eq!(
            listener.advance_prologue(),
            Err(replication::Error::UnknownObject)
        );
        assert_eq!(listener.players.objects().snapshot(), before);
        assert_eq!(listener.world_volumes, volumes);
        assert_eq!(
            listener.participants.stage(participant),
            Some(Stage::IntroStartingDrive)
        );
        assert!(listener.pending.is_empty() && listener.pending_rpcs.is_empty());
        assert!(listener.intro_modes.is_empty());
    }

    #[test]
    fn staged_handoff_preserves_pairs_and_pulse_order_and_shared_notification_ownership() {
        let (mut listener, participant, _) = super::super::tests::setup();
        let volumes = ordered_volumes();
        let mut state = State::default();
        let before = state
            .before_alive(&volumes, &listener.players, participant)
            .unwrap();
        let after = state
            .after_alive(&volumes, &listener.players, participant)
            .unwrap();
        let leaves = state
            .after_drive(&volumes, &listener.players, participant)
            .unwrap();
        let (scene, _) = listener.players.objects().scene_endpoint(909, 1).unwrap();
        let expected: Vec<_> = (1..=20)
            .rev()
            .flat_map(|i| {
                [
                    (vec![scene], (i + 29) as u16, 0),
                    (vec![scene, participant], (i - 1) as u16, 0),
                ]
            })
            .collect();
        assert_eq!(
            before.iter().copied().map(decoded).collect::<Vec<_>>(),
            expected
        );
        assert_eq!(
            after.iter().copied().map(decoded).collect::<Vec<_>>(),
            [70, 69, 71].map(|s| (vec![scene, participant], s, 0))
        );
        assert_eq!(
            leaves.iter().copied().map(decoded).collect::<Vec<_>>(),
            [70, 71].map(|s| (vec![scene, participant], s, 1))
        );
        let member_calls: Vec<_> = after
            .iter()
            .map(|c| match c {
                HostRpc::GameMode(call) => *call,
                _ => panic!("membership expected"),
            })
            .collect();
        assert_eq!(counts(&member_calls, participant), [3, 0, 0, 0]);

        // Real session admission, with the fixture's actual creation bindings:
        // no clearing queues or pretending an RPC has been accepted.
        let mut host = crate::net::players::test_wire::session_host();
        for section in split_scenes(
            listener.players.objects().snapshot(),
            nfs_world::application::OUTBOUND_FRAME_BITS - 96,
        )
        .unwrap()
        {
            host.queue_replication(section).unwrap();
        }
        listener
            .pending_rpcs
            .extend(before.iter().chain(&after).chain(&leaves).copied());
        crate::net::players::test_wire::flush(&mut listener, &mut host).unwrap();
        assert!(listener.pending_rpcs.is_empty());

        // A repeated chapter emits neither another spot pulse nor duplicate
        // subscriptions. A second owner still needs its own subscriptions;
        // scene-wide notifications remain shared until the last owner leaves.
        assert!(
            state
                .before_alive(&volumes, &listener.players, participant)
                .unwrap()
                .is_empty()
        );
        assert!(
            state
                .after_alive(&volumes, &listener.players, participant)
                .unwrap()
                .is_empty()
        );
        assert!(
            state
                .after_drive(&volumes, &listener.players, participant)
                .unwrap()
                .is_empty()
        );
        let player = listener
            .players
            .create(
                HOST_SELECTOR as u8,
                listener.persona + 1,
                Request {
                    name: b"Second owner".to_vec(),
                    flag: false,
                    slot: 1,
                },
            )
            .unwrap()
            .unwrap();
        let other = listener
            .players
            .join(HOST_SELECTOR as u8, listener.persona + 1, player.id)
            .unwrap()
            .unwrap()
            .id;
        let calls = state
            .before_alive(&volumes, &listener.players, other)
            .unwrap();
        assert_eq!(calls.len(), 20);
        assert!(calls.into_iter().all(|c| decoded(c).0 == [scene, other]));
        state.wanted.get_mut(&participant).unwrap().notifications = false;
        assert!(
            state
                .plan(&volumes, BATCH, |_| true)
                .iter()
                .all(|c| c.participant.is_some())
        );
    }

    /// Queue the notifications and send them the way the world loop does.
    fn observe(listener: &mut PlayerListener, calls: Vec<HostRpc>) {
        listener.pending_rpcs.extend(calls);
        while !listener.pending_rpcs.is_empty() {
            listener.rpc_sent((0, 1));
        }
    }

    /// Every batch the world loop would publish until nothing changes.
    fn drain(listener: &mut PlayerListener) -> Vec<nfs_world::game_mode::Call> {
        let mut all = Vec::new();
        loop {
            let before = listener.pending_rpcs.len();
            listener.advance_world_volumes(0).unwrap();
            let added: Vec<_> = listener.pending_rpcs.drain(before..).collect();
            if added.is_empty() {
                return all;
            }
            assert!(added.len() <= BATCH, "one reply group per pass");
            all.extend(added.into_iter().map(|call| match call {
                HostRpc::GameMode(call) => call,
                other => panic!("unexpected {other:?}"),
            }));
        }
    }

    /// (participant joins, participant leaves, notifications on, notifications off)
    fn counts(calls: &[nfs_world::game_mode::Call], participant: u16) -> [usize; 4] {
        let count = |reference: Option<u16>, method: u32| {
            calls
                .iter()
                .filter(|c| c.reference == reference && c.method == method)
                .count()
        };
        for call in calls {
            let wire = call.encode().unwrap();
            let envelope = Envelope::decode(
                wire.span(),
                Limits {
                    max_input_bits: 512,
                    max_references: 2,
                    max_payload_bytes: 16,
                },
            )
            .unwrap();
            let route = envelope.route(RouteProfile::ClientReceive).unwrap();
            let arguments = route.arguments();
            if call.reference.is_some() && call.method == 0 {
                // The client reads a full word and then one boolean. Check
                // those wire fields rather than the producer's enum value.
                assert_eq!(envelope.references(), &[call.target, participant]);
                assert_eq!(arguments.len(), 37);
                assert_eq!(arguments.read_u32(0, 32).unwrap(), 0);
                assert_eq!(arguments.read_u32(32, 1).unwrap(), 0);
                assert_eq!(arguments.read_u32(33, 4).unwrap(), 0);
            } else {
                assert_eq!(arguments.len(), 5);
                assert_eq!(arguments.read_u32(0, 5).unwrap(), 0);
            }
        }
        [
            count(Some(participant), 0),
            count(Some(participant), 1),
            count(None, 0),
            count(None, 1),
        ]
    }

    #[test]
    fn intro_transitions_publish_world_volume_memberships_in_batches() {
        let (mut listener, participant, _) = super::super::tests::setup();
        let mut content = (*listener.prologue.clone().unwrap()).clone();
        content.volumes = WorldVolumes {
            events: (1..=20).map(site).chain([site(500)]).collect(),
            activities: (21..=25).map(site).collect(),
            spots: (26..=30).map(site).collect(),
            notifications: (31..=33).map(site).collect(),
            ..WorldVolumes::default()
        };
        listener.prologue = Some(Arc::new(content));
        let intro = listener.participants.intro_bindings().unwrap();
        let life = listener.participants.lifecycle_bindings().unwrap();
        let note = |endpoint, participant, call| {
            HostRpc::Participant(Notification {
                endpoint,
                participant,
                call,
            })
        };
        let drive = vec![
            note(intro.opening, participant, Call::Leave),
            note(intro.alive, participant, Call::Enter),
        ];
        // The drive starts: events and activities join (the unresolvable
        // serializer 500 is left out), the spots join and leave once, and the
        // start areas' notifications switch on.
        observe(&mut listener, drive.clone());
        let calls = drain(&mut listener);
        assert_eq!(counts(&calls, participant), [30, 5, 3, 0]);
        let (scene, _) = listener.players.objects().scene_endpoint(909, 1).unwrap();
        assert!(calls.iter().all(|c| c.target == scene));
        // A batch waits while transition entries are queued.
        listener
            .pending_entries
            .push_back((returning::empty_section(), Vec::new()));
        observe(
            &mut listener,
            vec![note(intro.alive, participant, Call::Leave)],
        );
        listener.advance_world_volumes(0).unwrap();
        assert!(listener.pending_rpcs.is_empty());
        listener.pending_entries.clear();
        // The garage request leaves the activities, the garage loading the
        // events; the map stays on.
        assert_eq!(counts(&drain(&mut listener), participant), [0, 5, 0, 0]);
        observe(
            &mut listener,
            vec![note(life.loading_garage, participant, Call::Enter)],
        );
        assert_eq!(counts(&drain(&mut listener), participant), [0, 20, 0, 0]);
        // The next drive joins again, without a second spot pulse.
        observe(&mut listener, drive.clone());
        assert_eq!(counts(&drain(&mut listener), participant), [25, 0, 0, 0]);
        // A relocation leaves both and switches the map off.
        observe(
            &mut listener,
            vec![
                note(intro.alive, participant, Call::Leave),
                note(intro.relocating, participant, Call::Enter),
            ],
        );
        assert_eq!(counts(&drain(&mut listener), participant), [0, 25, 0, 3]);
        // Toward a race the composite exit switches the map off; into
        // customization it does not.
        observe(
            &mut listener,
            vec![note(intro.opening, participant, Call::Leave)],
        );
        assert_eq!(counts(&drain(&mut listener), participant), [20, 0, 3, 0]);
        observe(
            &mut listener,
            vec![
                note(life.composite, participant, Call::Leave),
                note(life.customization, participant, Call::Enter),
            ],
        );
        assert!(drain(&mut listener).is_empty());
        observe(
            &mut listener,
            vec![
                note(life.composite, participant, Call::Leave),
                note(life.initial_teleport, participant, Call::Enter),
            ],
        );
        assert_eq!(counts(&drain(&mut listener), participant), [0, 0, 0, 3]);
        // Another participant's identical notifications change nothing.
        observe(
            &mut listener,
            drive
                .iter()
                .map(|c| match *c {
                    HostRpc::Participant(n) => note(n.endpoint, participant + 1, n.call),
                    other => other,
                })
                .collect(),
        );
        assert!(drain(&mut listener).is_empty());
    }

    #[test]
    fn departed_participants_are_forgotten_without_leave_calls() {
        let volumes = WorldVolumes {
            events: BTreeSet::from([site(1)]),
            notifications: BTreeSet::from([site(2)]),
            ..WorldVolumes::default()
        };
        let mut state = State::default();
        for participant in [5, 6] {
            state.wanted.insert(
                participant,
                Wanted {
                    events: true,
                    notifications: true,
                    ..Wanted::default()
                },
            );
        }
        let changes = state.plan(&volumes, BATCH, |_| true);
        state.commit(&volumes, &changes, |_| true);
        assert_eq!(state.published.len(), 3);
        // Nothing is sent for the departed participant; the map stays on.
        state.forget(|participant| participant == 5, |_| true);
        assert!(state.plan(&volumes, BATCH, |_| true).is_empty());
        state.forget(|participant| participant == 6, |_| true);
        assert_eq!(
            state.plan(&volumes, BATCH, |_| true),
            vec![Change {
                participant: None,
                site: site(2),
                join: false,
            }]
        );
    }

    #[test]
    fn a_participant_after_the_intro_holds_activities_and_spots_while_alive() {
        // E912: after a normal garage exit the narrative, mission and spot
        // volumes join in the Alive Enter burst and stay (no spot pulse).
        let volumes = WorldVolumes {
            events: BTreeSet::from([site(1)]),
            activities: BTreeSet::from([site(70)]),
            spots: BTreeSet::from([site(71)]),
            driving_order: vec![site(71), site(70)],
            ..WorldVolumes::default()
        };
        let mut state = State::default();
        let alive = |activities| Wanted {
            normal: true,
            activities,
            ..Wanted::default()
        };
        state.wanted.insert(5, alive(true));
        let changes = state.plan(&volumes, BATCH, |_| true);
        let joined: BTreeSet<_> = changes
            .iter()
            .map(|c| (c.participant, c.site, c.join))
            .collect();
        assert_eq!(
            joined,
            BTreeSet::from([(Some(5), site(70), true), (Some(5), site(71), true)]),
            "no event volume: the owned events subscribe those"
        );
        assert_eq!(
            changes.iter().map(|c| c.site).collect::<Vec<_>>(),
            [site(71), site(70)],
            "joins follow the driving order, not the endpoint order"
        );
        // The budget takes the front of that order.
        assert_eq!(state.plan(&volumes, 1, |_| true)[0].site, site(71));
        assert!(!state.settled(5, &volumes, |_| true), "joins outstanding");
        state.commit(&volumes, &changes, |_| true);
        assert!(
            state.plan(&volumes, BATCH, |_| true).is_empty(),
            "spots stay"
        );
        assert!(state.settled(5, &volumes, |_| true));
        assert!(!state.settled(6, &volumes, |_| true), "no Alive seen");
        state.wanted.insert(5, alive(false));
        let left = state.plan(&volumes, BATCH, |_| true);
        assert_eq!(left.len(), 2);
        assert!(left.iter().all(|c| !c.join));
    }

    #[test]
    fn memberships_of_a_vanished_scene_are_forgotten_without_removal_calls() {
        let volumes = WorldVolumes {
            events: BTreeSet::from([site(1), site(2)]),
            ..WorldVolumes::default()
        };
        let mut state = State::default();
        state.wanted.insert(
            5,
            Wanted {
                events: true,
                ..Wanted::default()
            },
        );
        let changes = state.plan(&volumes, BATCH, |_| true);
        state.commit(&volumes, &changes, |_| true);
        assert_eq!(state.published.len(), 2);
        // Serializer 1's scene is gone: no call can name it, so none is planned.
        let resolvable = |s: Site| s != site(1);
        state.forget(|_| false, resolvable);
        assert_eq!(state.published, BTreeSet::from([(Some(5), site(2))]));
        assert!(state.plan(&volumes, BATCH, resolvable).is_empty());
    }

    #[test]
    fn the_world_tick_drops_an_unresolvable_membership_instead_of_failing() {
        let (mut listener, participant, _) = super::super::tests::setup();
        listener
            .world_volumes
            .published
            .insert((Some(participant), site(500)));
        listener.advance_world_volumes(0).unwrap();
        assert!(listener.pending_rpcs.is_empty());
        assert!(listener.world_volumes.published.is_empty());
    }

    /// A client crossing report `[scene, participant]` m2/m3 a103: the f64
    /// clock high word first, the token, seven pad bits.
    fn crossing(
        scene: u16,
        selector: u16,
        participant: u16,
        method: u32,
        token: u32,
    ) -> nfs_world::bits::BitWriter {
        let bits = 125.5f64.to_bits();
        let mut payload = nfs_world::bits::BitWriter::new();
        payload
            .put(selector.into(), 9)
            .put(method.into(), 32)
            .put(bits >> 32, 32)
            .put(bits & 0xffff_ffff, 32)
            .put(token.into(), 32)
            .put(0, 7)
            .align();
        let mut body = nfs_world::bits::BitWriter::new();
        body.put(0, 32)
            .put(0, 32)
            .put(2, 8)
            .put(scene.into(), 13)
            .put(participant.into(), 13)
            .put(payload.bytes().len() as u64, 9)
            .put_span(payload.span());
        body
    }

    #[test]
    fn assigned_volume_reports_are_consumed_late_ones_dropped_and_bad_tokens_refused() {
        use super::super::tests::send;
        let (mut listener, participant, _) = at_drive_boundary();
        listener.advance_prologue().unwrap();
        let activity = site(70);
        assert!(listener.world_volumes.member(participant, activity));
        let (scene, selector) = listener.players.objects().scene_endpoint(909, 70).unwrap();
        let unsupported = listener.unsupported_rpcs;
        let entered = crossing(scene, selector, participant, 2, 0);
        assert!(send(&mut listener, 1, 47, entered.span()));
        assert_eq!(
            listener
                .activity_inside
                .get(&(participant, activity))
                .map(|v| v.inside),
            Some(true)
        );
        // A repeat changes nothing; the exit is recorded.
        assert!(send(&mut listener, 2, 47, entered.span()));
        let left = crossing(scene, selector, participant, 3, 0);
        assert!(send(&mut listener, 3, 47, left.span()));
        assert_eq!(
            listener
                .activity_inside
                .get(&(participant, activity))
                .map(|v| v.inside),
            Some(false)
        );
        assert_eq!(listener.unsupported_rpcs, unsupported);
        // A token the host never assigned is malformed.
        let wrong = crossing(scene, selector, participant, 2, 1);
        assert!(!send(&mut listener, 4, 47, wrong.span()));
        // After the membership left, a report is late and dropped.
        listener
            .world_volumes
            .published
            .remove(&(Some(participant), activity));
        let before = listener.activity_inside.clone();
        assert!(send(&mut listener, 4, 47, entered.span()));
        assert_eq!(listener.activity_inside, before);
        assert_eq!(listener.unsupported_rpcs, unsupported);
    }

    #[test]
    fn restored_vista_prompt_switches_once_per_crossing_and_rearms_on_return() {
        use super::super::tests::send;
        let (mut listener, participant, _) = at_drive_boundary();
        listener.advance_prologue().unwrap();
        super::super::tests::send_all(&mut listener);
        let (car, bounds) = car_outside_spot(&mut listener, participant);
        listener.world_cars.insert(car, (participant, true));
        install_collectible_total_scene(&mut listener);
        let volume = site(70);
        let prompt = site(31);
        restore_collected(&mut listener, "Vista_Test");
        Arc::make_mut(listener.prologue.as_mut().unwrap())
            .volumes
            .collectibles
            .push(nfs_content::collectibles::Placement {
                id: "Vista_Test".into(),
                volume,
                prompt: Some(prompt),
                accept: Some(site(30)),
                bounds,
                hud: fixture_hud(),
                donut: None,
                donor: None,
                launcher: site(32),
                collected: site(33),
            });
        let (scene, selector) = listener
            .players
            .objects()
            .scene_endpoint(volume.scene_key, volume.serializer)
            .unwrap();
        let (target, index) = listener
            .players
            .objects()
            .scene_endpoint(prompt.scene_key, prompt.serializer)
            .unwrap();
        let buttons = |listener: &mut PlayerListener| {
            listener.advance_collectible_huds().unwrap();
            super::super::tests::send_all(listener)
                .into_iter()
                .filter_map(|rpc| {
                    let HostRpc::GameMode(c) = rpc else {
                        return None;
                    };
                    ((c.target, c.selector) == (target, index)).then_some(c.method)
                })
                .collect::<Vec<_>>()
        };
        let cross = |listener: &mut PlayerListener, frame, method| {
            assert!(send(
                listener,
                frame,
                47,
                crossing(scene, selector, participant, method, 0).span()
            ));
        };
        cross(&mut listener, 1, 2);
        assert!(buttons(&mut listener).is_empty());
        assert!(listener.collectible_huds.is_empty());
        let edge = [
            bounds.center[0],
            bounds.center[1],
            bounds.center[2] + bounds.half_extents[0] + 1.75,
        ];
        park_car(&mut listener, car, edge);
        assert!(buttons(&mut listener).is_empty());
        assert!(listener.collectible_huds.is_empty());
        let just_inside = [
            edge[0],
            edge[1],
            bounds.center[2] + bounds.half_extents[0] - 0.125,
        ];
        park_car(&mut listener, car, just_inside);
        assert_eq!(buttons(&mut listener), [0]);
        assert!(listener.collectible_huds.contains_key(&participant));
        cross(&mut listener, 2, 2);
        assert!(buttons(&mut listener).is_empty());
        park_car(&mut listener, car, edge);
        assert_eq!(buttons(&mut listener), [1]);
        assert!(listener.collectible_huds.is_empty());
        park_car(&mut listener, car, just_inside);
        assert_eq!(buttons(&mut listener), [0]);
        cross(&mut listener, 3, 3);
        assert_eq!(buttons(&mut listener), [1]);
        cross(&mut listener, 4, 2);
        assert_eq!(buttons(&mut listener), [0]);
    }

    fn test_bounds(center: [f32; 3]) -> nfs_content::collectibles::Bounds {
        nfs_content::collectibles::Bounds {
            center,
            axes: [[0., 0., 1.], [0., 1., 0.], [-1., 0., 0.]],
            half_extents: [4., 2., 7.],
        }
    }

    fn restore_collected(listener: &mut PlayerListener, id: &str) {
        use crate::persistent::key;
        let (_, _, mut snapshot) = crate::progression::tests::local();
        snapshot
            .tables
            .get_mut(&key("CollectiblesTable"))
            .unwrap()
            .rows
            .entry(key(&id.to_ascii_lowercase()).into())
            .or_default()
            .insert(key("Collected"), nfs_storage::tables::Value::Int(1));
        let catalog = crate::progression::tests::tables();
        listener.persistent = Some(Arc::new(catalog.view(&snapshot).unwrap()));
    }

    fn vista_placement(
        view: &nfs_content::events::vista::View,
        bounds: nfs_content::collectibles::Bounds,
    ) -> nfs_content::collectibles::Placement {
        nfs_content::collectibles::Placement {
            id: view.id.clone(),
            volume: view.volume,
            accept: Some(view.accept),
            launcher: view.launcher,
            collected: site(33),
            donor: None,
            prompt: Some(site(31)),
            bounds,
            hud: fixture_hud(),
            donut: None,
        }
    }

    fn fixture_view() -> nfs_content::events::vista::View {
        use nfs_content::events::{Binding, Field, Layout, vista::View};
        use nfs_world::replication::entity::{Kind, creation::Asset};
        let layout = |type_id, kinds: Vec<(Kind, Option<Binding>)>| Layout {
            blueprint: format!("fixture{type_id}"),
            asset: Asset {
                bundle: 77,
                type_id,
                local_index: 0,
            },
            catalog: vec![(1, 1), (2, 1), (4, 1)],
            bus_count: 1,
            sub_id: 1,
            occurrence: 0,
            fields: kinds
                .into_iter()
                .enumerate()
                .map(|(object, (kind, binding))| Field {
                    object,
                    kind,
                    binding,
                    class: String::new(),
                    asset: String::new(),
                    mirrors: None,
                })
                .collect(),
        };
        View {
            id: "test".into(),
            kind: nfs_content::collectibles::Kind::Vista,
            volume: site(70),
            launcher: site(32),
            accept: site(30),
            mode: layout(
                1,
                vec![
                    (Kind::GameModeRoot, None),
                    (Kind::RpcReferences, None),
                    (Kind::Rpc, None),
                ],
            ),
            camera: layout(
                2,
                vec![
                    (Kind::SequenceRoot, None),
                    (
                        Kind::RpcReference,
                        Some(Binding::GameMode { serializer: 2 }),
                    ),
                ],
            ),
            photo: nfs_content::events::vista::Photo {
                layout: layout(
                    4,
                    vec![
                        (Kind::Root, None),
                        (
                            Kind::RpcReference,
                            Some(Binding::Scene {
                                content_key: 909,
                                serializer: 5,
                            }),
                        ),
                        (
                            Kind::RpcReference,
                            Some(Binding::Scene {
                                content_key: 909,
                                serializer: 6,
                            }),
                        ),
                    ],
                ),
                event_id: site(117),
                hold_ms: 500,
            },
            managers: [(909, 1), (909, 2), (909, 3)],
            sequence_manager: (909, 4),
            state: 1,
            duration_ms: 2000,
            finish_events: vec![(1, 2)],
        }
    }

    fn publish_vista(listener: &mut PlayerListener) {
        listener
            .vista
            .as_mut()
            .unwrap()
            .observe_sent(listener.world_ms, |_| true, 1, 1);
    }

    fn play_to_stop(listener: &mut PlayerListener, view: &nfs_content::events::vista::View) -> u16 {
        super::super::tests::send_all(listener);
        publish_vista(listener);
        listener.world_ms += view.duration_ms - view.photo.hold_ms;
        listener.advance_vistas(listener.world_ms).unwrap();
        let photos: Vec<_> = listener.pending.iter().flat_map(|s| &s.records).filter_map(|r| {
            matches!(&r.initial, Some(replication::Initial::Entity { prefix, .. }) if prefix.asset == view.photo.layout.asset).then_some(r.id)
        }).collect();
        let [photo] = photos.as_slice() else {
            panic!("one photo per playing camera");
        };
        super::super::tests::send_all(listener);
        publish_vista(listener);
        listener.world_ms += view.photo.hold_ms;
        listener.advance_vistas(listener.world_ms).unwrap();
        assert!(listener.players.objects().retired(*photo));
        *photo
    }

    fn publish_vista_stop(listener: &mut PlayerListener) {
        let camera = listener.vista.as_ref().unwrap().camera;
        let calls = super::super::tests::send_all(listener);
        assert_eq!(
            calls
                .iter()
                .filter(|call| matches!(call, HostRpc::SequenceStop(s) if s.sequence == camera))
                .count(),
            1
        );
        publish_vista(listener);
    }

    #[test]
    fn vista_timeout_releases_only_its_entities_and_accepts_a_new_view() {
        use super::super::tests::{fixture_scene_roles, native_completion, send};
        let (mut listener, participant, _) = at_drive_boundary();
        listener.advance_prologue().unwrap();
        super::super::tests::send_all(&mut listener);
        listener.roles = Some(fixture_scene_roles(&listener));
        listener.progression = Some(Arc::new(
            crate::progression::Content::from_json(&crate::progression::tests::combined()).unwrap(),
        ));
        let (car, bounds) = car_outside_spot(&mut listener, participant);
        listener.world_cars.insert(car, (participant, true));
        install_collectible_total_scene(&mut listener);
        restore_collected(&mut listener, "Unrelated");
        let view = fixture_view();
        let volumes = &mut Arc::make_mut(listener.prologue.as_mut().unwrap()).volumes;
        volumes.collectibles.push(vista_placement(&view, bounds));
        volumes.vista_views.push(view.clone());
        let (scene, selector) = listener
            .players
            .objects()
            .scene_endpoint(view.volume.scene_key, view.volume.serializer)
            .unwrap();
        assert!(send(
            &mut listener,
            1,
            47,
            crossing(scene, selector, participant, 2, 0).span()
        ));
        let (scene, selector) = listener
            .players
            .objects()
            .scene_endpoint(view.accept.scene_key, view.accept.serializer)
            .unwrap();
        let press = participant_event(scene, selector, participant, 0b1010101);
        assert!(send(&mut listener, 2, 47, press.span()));
        assert!(listener.vista.is_none());
        let edge = [
            bounds.center[0],
            bounds.center[1],
            bounds.center[2] + bounds.half_extents[0] - 0.125,
        ];
        park_car(&mut listener, car, edge);
        listener.advance_collectible_huds().unwrap();
        let shown = super::super::tests::send_all(&mut listener);
        let oversized = participant_event_with_payload(scene, selector, participant, 0, &[1]);
        assert!(!send(&mut listener, 3, 47, oversized.span()));
        assert!(listener.vista.is_none());
        assert!(send(&mut listener, 3, 47, press.span()));
        let first = listener.vista.clone().unwrap();
        let prompt = listener.players.objects().scene_endpoint(909, 31).unwrap();
        let prompt_methods = |calls: &[HostRpc]| {
            calls
                .iter()
                .filter_map(|rpc| match rpc {
                    HostRpc::GameMode(c) if (c.target, c.selector) == prompt => Some(c.method),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(prompt_methods(&shown), [0]);
        listener.advance_collectible_huds().unwrap();
        assert_eq!(
            prompt_methods(&super::super::tests::send_all(&mut listener)),
            [1]
        );
        let mut photos = BTreeSet::new();
        assert!(photos.insert(play_to_stop(&mut listener, &view)));
        listener.world_ms += 60_000;
        listener.advance_vistas(listener.world_ms).unwrap();
        assert!(listener.vista.is_some(), "unsent stop must not expire");
        publish_vista_stop(&mut listener);
        let until = listener.world_ms + crate::net::players::vista::ACK_TIMEOUT_MS;
        listener.advance_vistas(until - 1).unwrap();
        assert!(listener.vista.is_some());
        let done = |camera| {
            native_completion(nfs_world::sequences::Completed {
                sequence: camera,
                participant,
            })
        };
        listener.world_ms = until;
        assert!(send(&mut listener, 4, 47, done(first.camera).span()));
        assert!(listener.story_pending.is_empty());
        listener
            .pending
            .resize(MAX_PENDING, returning::empty_section());
        listener.advance_vistas(until).unwrap();
        assert!(listener.players.objects().get(first.camera).is_some());
        listener.pending.clear();
        listener.advance_vistas(until).unwrap();
        assert!(listener.vista.is_none());
        assert_eq!(
            listener.pending.back().unwrap().deleted,
            [first.camera, first.mode]
        );
        assert!(listener.players.objects().retired(first.camera));
        assert!(listener.players.objects().retired(first.mode));
        assert!(listener.story_pending.is_empty());
        listener.advance_collectible_huds().unwrap();
        assert_eq!(
            prompt_methods(&super::super::tests::send_all(&mut listener)),
            [0]
        );
        assert!(send(&mut listener, 5, 47, press.span()));
        let second = listener.vista.clone().unwrap();
        assert_ne!(first.camera, second.camera);
        listener.advance_collectible_huds().unwrap();
        assert_eq!(
            prompt_methods(&super::super::tests::send_all(&mut listener)),
            [1]
        );
        assert!(send(&mut listener, 6, 47, done(first.camera).span()));
        assert!(listener.story_pending.is_empty());
        assert!(photos.insert(play_to_stop(&mut listener, &view)));
        publish_vista_stop(&mut listener);
        assert!(send(&mut listener, 7, 47, done(second.camera).span()));
        assert!(listener.vista.is_none());
        assert_eq!(listener.story_pending.len(), 1);
        listener.advance_collectible_huds().unwrap();
        assert_eq!(
            prompt_methods(&super::super::tests::send_all(&mut listener)),
            [0]
        );

        // Replay in the same visit with the first credit queued, then in flight,
        // then restored from storage. Each camera gets its own acknowledgement.
        let mut last_camera = second.camera;
        let mut frame = 8;
        for phase in 0..3 {
            if phase == 1 {
                let job = listener.take_story().unwrap();
                assert_eq!(
                    job.collectible_key(),
                    Some(crate::persistent::key(&view.id))
                );
            } else if phase == 2 {
                restore_collected(&mut listener, &view.id);
                listener.collectible_in_flight = None;
            }
            assert!(send(&mut listener, frame, 47, press.span()));
            frame += 1;
            let camera = listener.vista.as_ref().unwrap().camera;
            assert_ne!(camera, last_camera);
            listener.advance_collectible_huds().unwrap();
            assert_eq!(
                prompt_methods(&super::super::tests::send_all(&mut listener)),
                [1]
            );
            assert!(send(&mut listener, frame, 47, press.span()));
            frame += 1;
            assert_eq!(listener.vista.as_ref().unwrap().camera, camera);
            // A departure during the last playback must not re-enable a remote prompt.
            if phase == 2 {
                let (scene, selector) = listener
                    .players
                    .objects()
                    .scene_endpoint(909, view.volume.serializer)
                    .unwrap();
                assert!(send(
                    &mut listener,
                    frame,
                    47,
                    crossing(scene, selector, participant, 3, 0).span()
                ));
                frame += 1;
            }
            assert!(photos.insert(play_to_stop(&mut listener, &view)));
            publish_vista_stop(&mut listener);
            assert!(send(&mut listener, frame, 47, done(camera).span()));
            frame += 1;
            assert!(listener.vista.is_none());
            listener.advance_collectible_huds().unwrap();
            let methods = prompt_methods(&super::super::tests::send_all(&mut listener));
            assert_eq!(methods, if phase < 2 { vec![0] } else { vec![] });
            assert_eq!(listener.story_pending.len(), usize::from(phase == 0));
            last_camera = camera;
        }
        // The expired acknowledgement also showed a photo, but awarded nothing.
        assert_eq!(photos.len(), 5);
        assert!(
            photos
                .into_iter()
                .all(|ghost| listener.players.objects().retired(ghost))
        );
    }

    #[test]
    fn vista_and_urbex_cameras_keep_playing_through_photo_publication_before_stop_and_ack() {
        use nfs_content::collectibles::Kind;
        for kind in [Kind::Vista, Kind::Urbex] {
            for publication_delay in [0, 30_000] {
                check_photo_timing(kind, publication_delay);
            }
        }
    }

    fn check_photo_timing(kind: nfs_content::collectibles::Kind, publication_delay: u64) {
        use crate::net::players::test_wire;
        use nfs_world::replication::{entity, sublevel};
        let (mut listener, participant, _) = at_drive_boundary();
        super::super::tests::send_all(&mut listener);
        let mut view = fixture_view();
        view.kind = kind;
        view.duration_ms = 6_000;
        let key = crate::persistent::key(&view.id);
        let mut host = test_wire::session_host();
        for section in split_scenes(
            listener.players.objects().snapshot(),
            nfs_world::application::OUTBOUND_FRAME_BITS - 96,
        )
        .unwrap()
        {
            host.queue_replication(section).unwrap();
        }
        let (active, created) =
            crate::net::players::vista::start(&mut listener.players, &view, 0, participant, 0)
                .unwrap();
        let camera = active.camera;
        assert_eq!(created.len(), 2);
        assert_eq!((created[0].id, created[1].id), (active.mode, camera));
        let (scene, selector) = listener
            .players
            .objects()
            .scene_endpoint(909, view.launcher.serializer)
            .unwrap();
        let launch = HostRpc::GameMode(
            crate::event_logic::call(
                listener.players.objects(),
                scene,
                selector,
                4,
                Some(active.mode),
                Arguments::None,
            )
            .unwrap(),
        );
        listener.vista = Some(active);
        Arc::make_mut(listener.prologue.as_mut().unwrap())
            .volumes
            .vista_views
            .push(view.clone());
        listener
            .pending
            .extend(split_scenes(created, nfs_world::session::MAX_REPLICATION_FRAME_BITS).unwrap());
        // Exercise a launch queued as an entry behind other world transitions.
        listener.queue_entries([(returning::empty_section(), vec![launch])]);
        test_wire::flush(&mut listener, &mut host).unwrap();
        let launch_entry = host.replication_progress().1;
        let start = 80_000;
        listener.observe_vista_publication(&host, 1);
        listener
            .vista
            .as_mut()
            .unwrap()
            .observe_sent(1000, |_| true, 0, launch_entry - 1);
        listener
            .vista
            .as_mut()
            .unwrap()
            .observe_sent(2000, |_| false, 0, launch_entry);
        listener.advance_vistas(start).unwrap();
        assert!(listener.pending.is_empty() && listener.pending_rpcs.is_empty());
        listener
            .vista
            .as_mut()
            .unwrap()
            .observe_sent(start, |id| id == camera, 0, launch_entry);
        let photo_at = start + 2_000;
        listener.advance_vistas(photo_at - 1).unwrap();
        assert!(listener.pending.is_empty());
        listener
            .pending
            .resize(MAX_PENDING, returning::empty_section());
        listener.advance_vistas(photo_at).unwrap();
        listener.pending.clear();
        listener.advance_vistas(photo_at + 100).unwrap();
        listener.advance_vistas(photo_at + 101).unwrap();
        assert!(listener.pending_rpcs.is_empty());
        let records: Vec<_> = listener
            .pending
            .iter()
            .flat_map(|section| &section.records)
            .collect();
        let [event, photo] = records.as_slice() else {
            panic!("event ID followed by photo expected");
        };
        let scene = listener
            .players
            .objects()
            .scene(view.photo.event_id.scene_key)
            .unwrap();
        assert_eq!(event.id, scene);
        assert!(
            matches!(&event.update,replication::Update::SubLevel {fields,..}
            if fields[view.photo.event_id.serializer] == Some(sublevel::Update::I32Property(Some(key as i32))))
        );
        let Some(replication::Initial::Entity { prefix, fields }) = &photo.initial else {
            panic!("expected photo creation");
        };
        assert_eq!(
            (prefix.asset, prefix.sub_id, prefix.blueprint),
            (view.photo.layout.asset, view.photo.layout.sub_id, scene)
        );
        assert!(matches!(fields[0],entity::Initial::Root{reference,..} if reference==participant));
        for (field, binding) in fields[1..].iter().zip(&view.photo.layout.fields[1..]) {
            let Some(nfs_content::events::Binding::Scene {
                content_key,
                serializer,
            }) = binding.binding
            else {
                panic!("expected scene binding");
            };
            assert!(
                matches!(field,entity::Initial::RpcReference{reference,target_selector,..}
                if Some((*reference,*target_selector)) == listener.players.objects().scene_endpoint(content_key,serializer))
            );
        }
        let ghost = photo.id;
        test_wire::flush(&mut listener, &mut host).unwrap();
        // A full outgoing window holds both finish events and Stop until the
        // photograph has actually been published for its entire native hold.
        let publication = photo_at + 101 + publication_delay;
        listener.observe_vista_publication(&host, publication);
        listener.advance_vistas(publication).unwrap();
        assert!(listener.pending.is_empty() && listener.pending_rpcs.is_empty());
        assert!(listener.players.objects().get(ghost).is_some());
        listener.vista.as_mut().unwrap().observe_sent(
            publication,
            |sent| sent == ghost,
            0,
            launch_entry,
        );
        let stop_at = (start + 6_000).max(publication + view.photo.hold_ms);
        listener.advance_vistas(stop_at - 1).unwrap();
        assert!(listener.pending_rpcs.is_empty());
        assert!(listener.players.objects().get(ghost).is_some());
        listener.advance_vistas(stop_at).unwrap();
        listener.advance_vistas(stop_at + 1).unwrap();
        assert!(listener.players.objects().retired(ghost));
        assert_eq!(listener.pending.back().unwrap().deleted, [ghost]);
        assert!(
            matches!(listener.pending_rpcs.make_contiguous(), [HostRpc::Event(f), HostRpc::SequenceStop(s)] if f.target.ghost == camera && s.sequence == camera)
        );
        test_wire::flush(&mut listener, &mut host).unwrap();
        let stop_rpc = host.rpc_progress().1;
        let stop_sent = publication + 40_000;
        listener.vista.as_mut().unwrap().observe_sent(
            stop_sent - 1,
            |_| true,
            stop_rpc - 1,
            usize::MAX,
        );
        listener.advance_vistas(stop_sent).unwrap();
        assert!(listener.vista.as_ref().unwrap().ack_deadline().is_none());
        assert!(listener.pending.is_empty());
        listener
            .vista
            .as_mut()
            .unwrap()
            .observe_sent(stop_sent, |_| true, stop_rpc, usize::MAX);
        assert_eq!(
            listener.vista.as_ref().unwrap().ack_deadline(),
            Some(stop_sent + vista::ACK_TIMEOUT_MS)
        );
        assert!(listener.story_pending.is_empty());
    }

    #[test]
    fn cached_collectibles_require_the_complete_ordered_roster_and_playable_views() {
        use nfs_content::collectibles::{Kind, Placement};
        use nfs_services::collectibles::Spot;
        let view = fixture_view();
        let mut volumes = WorldVolumes::default();
        let donut = Placement {
            id: "donut".into(),
            volume: site(40),
            launcher: site(41),
            collected: site(42),
            donor: None,
            prompt: None,
            accept: None,
            bounds: test_bounds([0.; 3]),
            hud: fixture_hud_group(912),
            donut: Some(donut_query()),
        };
        let vista = vista_placement(&view, test_bounds([0.; 3]));
        let donor = |id: &str, index: usize, hash| Placement {
            id: id.into(),
            volume: site(index),
            launcher: site(index + 1),
            collected: site(index + 2),
            prompt: Some(site(index + 3)),
            accept: Some(site(index + 4)),
            bounds: test_bounds([0.; 3]),
            hud: fixture_hud_group(911),
            donut: None,
            donor: Some(nfs_content::collectibles::Donor {
                part: [2; 16],
                message_hash: hash,
            }),
        };
        let installed = vec![
            donut,
            vista,
            donor("first", 80, 18),
            donor("second", 90, 19),
        ];
        volumes.spots.extend(installed.iter().map(|p| p.volume));
        let roster = BTreeMap::from([
            ("donut".into(), (Kind::Donut, Spot { key: 1, part: None })),
            (view.id.clone(), (Kind::Vista, Spot { key: 2, part: None })),
            (
                "first".into(),
                (
                    Kind::Donor,
                    Spot {
                        key: 3,
                        part: Some([2; 16]),
                    },
                ),
            ),
            (
                "second".into(),
                (
                    Kind::Donor,
                    Spot {
                        key: 4,
                        part: Some([2; 16]),
                    },
                ),
            ),
        ]);
        volumes.collectibles = installed.clone();
        volumes.vista_views.push(view);
        let load = |v: &WorldVolumes| {
            let bytes = serde_json::to_vec(v).unwrap();
            let decoded: WorldVolumes = serde_json::from_slice(&bytes).unwrap();
            decoded.validate_collectibles(&roster, &installed)
        };
        assert!(load(&volumes).is_ok());
        let mut missing_map_count = serde_json::to_value(&volumes).unwrap();
        missing_map_count["collectibles"][0]["hud"]
            .as_object_mut()
            .unwrap()
            .remove("map_count");
        assert!(serde_json::from_value::<WorldVolumes>(missing_map_count).is_err());
        let invalid: &[fn(&mut WorldVolumes)] = &[
            |v| v.collectibles.swap(0, 1),
            |v| {
                v.collectibles.pop();
            },
            |v| v.collectibles[0].id = v.collectibles[1].id.clone(),
            |v| v.collectibles[2].donor.as_mut().unwrap().message_hash = 19,
            |v| {
                v.collectibles[0]
                    .donut
                    .as_mut()
                    .unwrap()
                    .max_linear_velocity += 1.
            },
            |v| v.collectibles[1].bounds.center[0] += 5.,
            |v| v.collectibles[0].hud.channel = site(79),
            |v| v.collectibles[0].hud.total = site(79),
            |v| v.collectibles[0].hud.map_count.serializer += 1,
            |v| v.vista_views.clear(),
            |v| v.vista_views[0].kind = Kind::Urbex,
            |v| v.vista_views[0].accept = site(77),
            |v| v.vista_views[0].launcher = site(77),
            |v| v.vista_views[0].duration_ms = 120_001,
            |v| v.vista_views[0].state = 99,
            |v| v.vista_views[0].camera.fields.clear(),
            |v| {
                v.vista_views[0].camera.fields[1].binding =
                    Some(nfs_content::events::Binding::GameMode { serializer: 777 })
            },
        ];
        for mutate in invalid {
            let mut copy = volumes.clone();
            mutate(&mut copy);
            assert!(load(&copy).is_err());
        }
        // Also reject structurally inconsistent group roles, independently of
        // the cache's equality check against the installation.
        let invalid_groups: &[fn(&mut WorldVolumes)] = &[
            |v| v.collectibles[0].hud.map_count = v.collectibles[0].hud.total,
            |v| v.collectibles[0].hud.map_count.scene_key += 1,
            |v| {
                v.collectibles[0].hud.map_count.serializer =
                    nfs_world::replication::sublevel::MAX_SERIALIZERS;
            },
            |v| v.collectibles[1].hud.channel = v.collectibles[0].hud.map_count,
            |v| v.collectibles[0].hud = v.collectibles[1].hud.clone(),
            |v| v.collectibles[3].hud.map_count.serializer += 1,
            |v| {
                v.collectibles[0].hud.total.scene_key = 909;
                v.collectibles[0].hud.map_count = v.collectibles[2].collected;
            },
        ];
        for mutate in invalid_groups {
            let mut copy = volumes.clone();
            mutate(&mut copy);
            assert!(
                copy.validate_collectibles(&roster, &copy.collectibles)
                    .is_err()
            );
        }
    }

    #[test]
    fn cached_vista_interactions_must_match_each_installed_spot_in_the_same_scene() {
        use nfs_content::collectibles::{Kind, Placement};
        use nfs_services::collectibles::Spot;
        let first = fixture_view();
        let second = nfs_content::events::vista::View {
            id: "second".into(),
            volume: site(80),
            launcher: site(81),
            accept: site(82),
            ..first.clone()
        };
        let bounds = test_bounds([0.; 3]);
        let installed = vec![
            vista_placement(&first, bounds),
            Placement {
                prompt: Some(site(83)),
                collected: site(84),
                ..vista_placement(&second, bounds)
            },
        ];
        let roster = BTreeMap::from([
            (first.id.clone(), (Kind::Vista, Spot { key: 1, part: None })),
            (
                second.id.clone(),
                (Kind::Vista, Spot { key: 2, part: None }),
            ),
        ]);
        let mut volumes = WorldVolumes {
            spots: installed.iter().map(|p| p.volume).collect(),
            collectibles: installed.clone(),
            vista_views: vec![first, second],
            ..Default::default()
        };
        assert!(volumes.validate_collectibles(&roster, &installed).is_ok());
        let mut mixed_roster = roster.clone();
        mixed_roster.get_mut(&volumes.vista_views[1].id).unwrap().0 = Kind::Urbex;
        assert!(
            volumes
                .validate_collectibles(&mixed_roster, &installed)
                .is_err()
        );
        let mut mixed = volumes.clone();
        mixed.vista_views[1].kind = Kind::Urbex;
        assert!(
            mixed
                .validate_collectibles(&mixed_roster, &installed)
                .is_err()
        );
        mixed.collectibles[1].hud = fixture_hud_group(911);
        assert!(
            mixed
                .validate_collectibles(&mixed_roster, &mixed.collectibles)
                .is_ok()
        );
        let (first, second) = volumes.vista_views.split_at_mut(1);
        std::mem::swap(&mut first[0].accept, &mut second[0].accept);
        assert!(volumes.validate_collectibles(&roster, &installed).is_err());
        // Even two mutually consistent cached lists must match the installation.
        for (spot, view) in volumes.collectibles.iter_mut().zip(&volumes.vista_views) {
            spot.accept = Some(view.accept);
        }
        assert!(volumes.validate_collectibles(&roster, &installed).is_err());
    }

    fn participant_event(
        scene: u16,
        selector: u16,
        participant: u16,
        trailing: u64,
    ) -> nfs_world::bits::BitWriter {
        participant_event_with_payload(scene, selector, participant, trailing, &[])
    }

    fn participant_event_with_payload(
        scene: u16,
        selector: u16,
        participant: u16,
        trailing: u64,
        extra: &[u8],
    ) -> nfs_world::bits::BitWriter {
        let mut payload = nfs_world::bits::BitWriter::new();
        payload
            .put(selector.into(), 9)
            .put(0, 32)
            .put(trailing, 7)
            .align();
        for &byte in extra {
            payload.put(byte.into(), 8);
        }
        let mut body = nfs_world::bits::BitWriter::new();
        body.put(0, 32)
            .put(0, 32)
            .put(2, 8)
            .put(scene.into(), 13)
            .put(participant.into(), 13)
            .put(payload.bytes().len() as u64, 9)
            .put_span(payload.span());
        body
    }

    fn car_outside_spot(
        listener: &mut PlayerListener,
        participant: u16,
    ) -> (u16, nfs_content::collectibles::Bounds) {
        let vehicles = listener.vehicles.as_ref().unwrap();
        let owner = crate::vehicle_content::population::Owner {
            connection: HOST_SELECTOR as u8,
            persona: listener.persona,
            participant,
        };
        let source = listener
            .prologue
            .as_ref()
            .unwrap()
            .temporary_vehicle(vehicles)
            .unwrap();
        listener
            .population
            .as_mut()
            .unwrap()
            .spawn_temporary_world(&mut listener.players, owner, source, &vehicles.vehicles)
            .unwrap();
        let car = listener
            .players
            .temporary_vehicle(owner.connection, owner.persona, participant)
            .unwrap();
        let physics = listener
            .players
            .vehicle_physics(owner.connection, owner.persona, car)
            .unwrap();
        let motion = physics.decode([0.; 3]).unwrap();
        let mut center = motion.position;
        center[2] += 25.;
        (car, test_bounds(center))
    }

    fn park_car(listener: &mut PlayerListener, car: u16, center: [f32; 3]) {
        let mut motion = listener
            .players
            .vehicle_physics(HOST_SELECTOR as u8, listener.persona, car)
            .unwrap()
            .decode([0.; 3])
            .unwrap();
        motion.position = center;
        listener
            .players
            .set_vehicle_physics(
                HOST_SELECTOR as u8,
                listener.persona,
                car,
                motion
                    .encode(
                        [0.; 3],
                        &replication::vehicle::chassis::Controls::new(4).unwrap(),
                    )
                    .unwrap(),
            )
            .unwrap();
    }

    fn install_collectible_total_scene(listener: &mut PlayerListener) {
        install_collectible_group_scene(listener, 910, 78);
    }

    fn install_collectible_group_scene(listener: &mut PlayerListener, key: u32, level: u16) {
        use nfs_protocol::world::rpc::Serial;
        use nfs_world::replication::sublevel;
        let profile = sublevel::Profile::new(
            false,
            &[
                sublevel::Kind::Noop,
                sublevel::Kind::I32Property,
                sublevel::Kind::Rpc,
            ],
        )
        .unwrap();
        let fields = sublevel::ordinary::unpopulated(&profile).unwrap();
        let scenes = sublevel::Content::new(vec![(key, profile)]).unwrap();
        let group = sublevel::ordinary::creation(
            level,
            key,
            None,
            Serial::new(0).unwrap(),
            &fields,
            &scenes,
        )
        .unwrap();
        listener
            .players
            .create_scenes(&[level], vec![group], &scenes)
            .unwrap();
    }

    fn fixture_hud() -> nfs_content::collectibles::Hud {
        fixture_hud_group(910)
    }

    fn fixture_hud_group(scene_key: u32) -> nfs_content::collectibles::Hud {
        use nfs_world::replication::entity::{Kind, creation::Asset};
        nfs_content::collectibles::Hud {
            asset: Asset {
                bundle: 77,
                type_id: 3,
                local_index: 0,
            },
            catalog: vec![(3, 1)],
            sub_id: 1,
            bus_count: 1,
            fields: vec![
                Kind::Root,
                Kind::BoolProperty,
                Kind::I32Property,
                Kind::RpcReference,
            ],
            channel: site(55),
            total: Site {
                scene_key,
                serializer: 1,
            },
            map_count: Site {
                scene_key,
                serializer: 2,
            },
        }
    }

    fn assert_fixture_hud(
        record: &replication::Record,
        participant: u16,
        channel: (u16, u16),
        collected: bool,
        count: i32,
    ) {
        use nfs_world::replication::entity;
        let Some(replication::Initial::Entity { prefix, fields }) = &record.initial else {
            panic!("HUD creation expected");
        };
        assert_eq!(prefix.asset, fixture_hud().asset);
        assert!(
            matches!(fields[0], entity::Initial::Root{reference,..} if reference == participant)
        );
        assert_eq!(fields[1], entity::Initial::BoolProperty(Some(collected)));
        assert_eq!(fields[2], entity::Initial::I32Property(Some(count)));
        assert!(
            matches!(fields[3],entity::Initial::RpcReference{reference,target_selector,..} if (reference,target_selector)==channel)
        );
    }

    fn donut_query() -> nfs_world::scoring::donut::Configuration {
        nfs_world::scoring::donut::Configuration {
            min_linear_velocity: 3.,
            max_linear_velocity: 40.,
            donut_scale_threshold: 0.6,
            time_in_donut_threshold: 0.,
            allow_donuts_in_reverse: false,
        }
    }

    #[test]
    fn collectible_hud_tracks_its_placed_channel_group_and_committed_profile() {
        use super::super::tests::send;
        use crate::net::players::test_wire;
        use crate::persistent::key;
        use nfs_world::replication::{entity, sublevel};
        let (mut listener, participant, _) = at_drive_boundary();
        listener.advance_prologue().unwrap();
        super::super::tests::send_all(&mut listener);
        let (car, bounds) = car_outside_spot(&mut listener, participant);
        listener.world_cars.insert(car, (participant, true));
        install_collectible_total_scene(&mut listener);
        let mut host = test_wire::session_host();
        for section in split_scenes(
            listener.players.objects().snapshot(),
            nfs_world::application::OUTBOUND_FRAME_BITS - 96,
        )
        .unwrap()
        {
            host.queue_replication(section).unwrap();
        }
        let mut flush = |listener: &mut PlayerListener| {
            test_wire::flush(listener, &mut host).unwrap();
            assert!(listener.pending.is_empty());
        };
        let mut spot = vista_placement(&fixture_view(), bounds);
        spot.id = "spot".into();
        spot.volume = site(70);
        let mut other = spot.clone();
        other.id = "earlier".into();
        other.volume = site(71);
        let mut donor = spot.clone();
        donor.id = "different_group".into();
        donor.volume = site(72);
        donor.hud = fixture_hud_group(911);
        let spots = &mut Arc::make_mut(listener.prologue.as_mut().unwrap())
            .volumes
            .collectibles;
        spots.extend([spot.clone(), other, donor]);
        let (_, _, mut snapshot) = crate::progression::tests::local();
        let catalog = crate::progression::tests::tables();
        let mut save = |listener: &mut PlayerListener, id: &str| {
            snapshot
                .tables
                .get_mut(&key("CollectiblesTable"))
                .unwrap()
                .rows
                .entry(key(id).into())
                .or_default()
                .insert(key("Collected"), nfs_storage::tables::Value::Int(1));
            listener.persistent = Some(Arc::new(catalog.view(&snapshot).unwrap()));
        };
        save(&mut listener, "earlier");
        save(&mut listener, "different_group");
        let (scene, selector) = listener.players.objects().scene_endpoint(909, 70).unwrap();
        let cross = |listener: &mut PlayerListener, frame, method| {
            assert!(send(
                listener,
                frame,
                47,
                crossing(scene, selector, participant, method, 0).span()
            ));
        };
        cross(&mut listener, 1, 2);
        listener.advance_collectible_huds().unwrap();
        assert!(listener.collectible_huds.is_empty());
        park_car(&mut listener, car, bounds.center);
        listener.session_backlog = MAX_PENDING;
        listener.advance_collectible_huds().unwrap();
        assert!(listener.collectible_huds.is_empty());
        listener.session_backlog = 0;
        listener.advance_collectible_huds().unwrap();
        let records: Vec<_> = listener.pending.iter().flat_map(|s| &s.records).collect();
        let [total, hud] = records.as_slice() else {
            panic!("total and HUD expected");
        };
        assert!(
            matches!(&total.update, replication::Update::SubLevel{fields,..} if fields[1] == Some(sublevel::Update::I32Property(Some(2))))
        );
        let ghost = hud.id;
        let channel = listener
            .players
            .objects()
            .scene_endpoint(spot.hud.channel.scene_key, spot.hud.channel.serializer)
            .unwrap();
        assert_fixture_hud(hud, participant, channel, false, 1);
        flush(&mut listener);
        save(&mut listener, "spot");
        listener.advance_collectible_huds().unwrap();
        let delta = &listener.pending.back().unwrap().records[0];
        assert_eq!(delta.id, ghost);
        assert!(
            matches!(&delta.update,replication::Update::Entity{fields,..} if fields[1]==Some(entity::Update::BoolProperty(Some(true))) && fields[2]==Some(entity::Update::I32Property(Some(2))))
        );
        flush(&mut listener);
        listener.advance_collectible_huds().unwrap();
        assert!(listener.pending.is_empty());
        cross(&mut listener, 2, 3);
        listener.advance_collectible_huds().unwrap();
        assert_eq!(listener.pending.back().unwrap().deleted, vec![ghost]);
        flush(&mut listener);
        cross(&mut listener, 3, 2);
        listener.advance_collectible_huds().unwrap();
        let records: Vec<_> = listener.pending.iter().flat_map(|s| &s.records).collect();
        let [hud] = records.as_slice() else {
            panic!("only the HUD should be created on re-entry");
        };
        assert_fixture_hud(hud, participant, channel, true, 2);
        flush(&mut listener);
        assert!(listener.story_pending.is_empty());
    }

    #[test]
    fn restored_donor_and_donut_show_group_progress_on_each_visit_without_reactivation() {
        use super::super::tests::{send, send_all};
        use nfs_world::replication::sublevel;
        for (donor, total) in [(true, 24u16), (false, 30)] {
            let (mut listener, participant, _) = at_drive_boundary();
            listener.advance_prologue().unwrap();
            send_all(&mut listener);
            let (car, bounds) = car_outside_spot(&mut listener, participant);
            listener.world_cars.insert(car, (participant, true));
            park_car(&mut listener, car, bounds.center);
            install_collectible_total_scene(&mut listener);
            let spots = &mut Arc::make_mut(listener.prologue.as_mut().unwrap())
                .volumes
                .collectibles;
            for index in 0..total {
                let endpoint = |serializer| Site {
                    scene_key: 909 + u32::from(index),
                    serializer,
                };
                spots.push(nfs_content::collectibles::Placement {
                    id: format!("fixture_{index}"),
                    volume: endpoint(70),
                    collected: endpoint(33),
                    launcher: endpoint(32),
                    donor: donor.then_some(nfs_content::collectibles::Donor {
                        part: [42; 16],
                        message_hash: 19,
                    }),
                    donut: (!donor).then(donut_query),
                    prompt: donor.then_some(endpoint(31)),
                    accept: donor.then_some(endpoint(30)),
                    bounds,
                    hud: nfs_content::collectibles::Hud {
                        channel: endpoint(55),
                        ..fixture_hud()
                    },
                });
            }
            restore_collected(&mut listener, "fixture_0");
            let endpoint = |index| {
                listener
                    .players
                    .objects()
                    .scene_endpoint(909, index)
                    .unwrap()
            };
            let (scene, vol) = endpoint(70);
            let prompt = endpoint(31);
            let (target, accept) = endpoint(30);
            let title_channel = endpoint(55);
            let mut frame = 1;
            for (step, method) in [2, 3, 2].into_iter().enumerate() {
                assert!(send(
                    &mut listener,
                    frame,
                    47,
                    crossing(scene, vol, participant, method, 0).span()
                ));
                frame += 1;
                listener.advance_collectible_huds().unwrap();
                if method == 2 {
                    let records: Vec<_> =
                        listener.pending.iter().flat_map(|s| &s.records).collect();
                    if step == 0 {
                        assert!(records.iter().any(
                            |r| matches!(&r.update,replication::Update::SubLevel{fields,..}
                            if fields[1] == Some(sublevel::Update::I32Property(Some(i32::from(total)))))
                        ));
                    }
                    assert_fixture_hud(
                        records.last().unwrap(),
                        participant,
                        title_channel,
                        true,
                        1,
                    );
                    if donor {
                        assert!(send(
                            &mut listener,
                            frame,
                            47,
                            participant_event(target, accept, participant, 0).span()
                        ));
                        frame += 1;
                    }
                } else {
                    assert!(listener.collectible_huds.is_empty());
                }
                assert!(
                    !send_all(&mut listener)
                        .iter()
                        .any(|rpc| matches!(rpc, HostRpc::GameMode(c)
                    if (c.target,c.selector) == prompt && c.method == 0))
                );
                assert!(listener.story_pending.is_empty());
            }
        }
    }

    #[test]
    fn a_new_listener_publishes_the_saved_donut_marker_once() {
        use crate::persistent::key;
        let (mut listener, _, _) = at_drive_boundary();
        super::super::tests::send_all(&mut listener);
        let volume = site(71);
        let collected = site(33);
        let spot = nfs_content::collectibles::Placement {
            id: "Donut_Test".into(),
            volume,
            collected,
            launcher: site(32),
            bounds: test_bounds([0.; 3]),
            hud: fixture_hud(),
            donut: Some(donut_query()),
            prompt: None,
            accept: None,
            donor: None,
        };
        Arc::make_mut(listener.prologue.as_mut().unwrap())
            .volumes
            .collectibles
            .push(spot);
        let (_, _, mut snapshot) = crate::progression::tests::local();
        let catalog = crate::progression::tests::tables();
        listener.persistent = Some(Arc::new(catalog.view(&snapshot).unwrap()));
        listener.advance_vistas(1).unwrap();
        assert!(listener.pending_rpcs.is_empty());
        snapshot
            .tables
            .get_mut(&key("CollectiblesTable"))
            .unwrap()
            .rows
            .entry(key("donut_test").into())
            .or_default()
            .insert(key("Collected"), nfs_storage::tables::Value::Int(1));
        listener.persistent = Some(Arc::new(catalog.view(&snapshot).unwrap()));
        listener.advance_vistas(2).unwrap();
        listener.advance_vistas(3).unwrap();
        let (scene, selector) = listener
            .players
            .objects()
            .scene_endpoint(collected.scene_key, collected.serializer)
            .unwrap();
        assert_eq!(listener.pending_rpcs.len(), 1);
        assert!(
            matches!(listener.pending_rpcs[0], HostRpc::ModeNotification(n) if n.enabled && (n.endpoint.scene,n.endpoint.selector)==(scene,selector))
        );
    }

    #[test]
    fn donut_requires_a_full_owned_turn_in_one_visit_and_coalesces_repeats() {
        use super::super::tests::send;
        use nfs_world::scoring::interpreter::Vehicle;
        let (mut listener, participant, _) = at_drive_boundary();
        listener.advance_prologue().unwrap();
        super::super::tests::send_all(&mut listener);
        listener.progression = Some(Arc::new(
            crate::progression::Content::from_json(&crate::progression::tests::combined()).unwrap(),
        ));
        let (car, bounds) = car_outside_spot(&mut listener, participant);
        let mut sample = Vehicle::from_motion(
            car.into(),
            &listener
                .players
                .vehicle_physics(HOST_SELECTOR as u8, listener.persona, car)
                .unwrap()
                .decode([0.; 3])
                .unwrap(),
        )
        .unwrap();
        sample.transform[..3].copy_from_slice(&[[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]]);
        sample.velocity = [5., 0., 1.];
        sample.angular_velocity = [0., 7., 0.];
        listener.world_cars.insert(car, (participant, true));
        let second = test_bounds([bounds.center[0] + 100., bounds.center[1], bounds.center[2]]);
        let spots = &mut Arc::make_mut(listener.prologue.as_mut().unwrap())
            .volumes
            .collectibles;
        for (id, volume, bounds) in [("first", site(70), bounds), ("second", site(71), second)] {
            spots.push(nfs_content::collectibles::Placement {
                id: id.into(),
                volume,
                bounds,
                hud: fixture_hud(),
                donut: Some(donut_query()),
                donor: None,
                accept: None,
                prompt: None,
                collected: site(33),
                launcher: site(32),
            });
        }
        let mut run = None;
        let mut step = |listener: &PlayerListener, sample: &Vehicle| {
            listener
                .advance_donut(participant, car, sample, 0.25, &mut run)
                .unwrap()
        };
        let cross = |listener: &mut PlayerListener, frame, volume: Site, method| {
            let (scene, selector) = listener
                .players
                .objects()
                .scene_endpoint(volume.scene_key, volume.serializer)
                .unwrap();
            assert!(send(
                listener,
                frame,
                47,
                crossing(scene, selector, participant, method, 0).span()
            ));
        };
        // A reported entry alone does not make motion outside the box eligible.
        cross(&mut listener, 1, site(70), 2);
        for _ in 0..6 {
            assert!(step(&listener, &sample).is_none());
        }
        sample.transform[3] = bounds.center;
        let straight = Vehicle {
            velocity: [0., 0., 5.],
            ..sample
        };
        for _ in 0..6 {
            assert!(step(&listener, &straight).is_none());
        }
        for _ in 0..2 {
            assert!(step(&listener, &sample).is_none());
        }
        cross(&mut listener, 2, site(70), 3);
        cross(&mut listener, 3, site(70), 2);
        for _ in 0..4 {
            assert!(step(&listener, &sample).is_none());
        }
        let first = step(&listener, &sample).unwrap();
        assert_eq!(
            first.collectible_key(),
            Some(nfs_services::persistent::key("first"))
        );
        listener.story_pending.push_back(first);
        for _ in 0..6 {
            assert!(step(&listener, &sample).is_none());
        }
        let first = listener.take_story().unwrap();
        for _ in 0..6 {
            assert!(step(&listener, &sample).is_none());
        }
        assert_eq!(listener.collectible_in_flight, first.collectible_key());
        // A second location has its own rotation and key.
        listener
            .world_volumes
            .published
            .insert((Some(participant), site(71)));
        cross(&mut listener, 4, site(71), 2);
        sample.transform[3] = second.center;
        for _ in 0..4 {
            assert!(step(&listener, &sample).is_none());
        }
        assert_eq!(
            step(&listener, &sample).unwrap().collectible_key(),
            Some(nfs_services::persistent::key("second"))
        );
    }

    #[tokio::test]
    async fn donor_accept_requires_crossing_its_own_volume_and_queues_its_installed_part() {
        use super::super::tests::{fixture_scene_roles, send, send_all};
        use crate::progression::{Branch, entities::SceneEndpoint};
        let (mut listener, participant, _) = at_drive_boundary();
        listener.advance_prologue().unwrap();
        while !listener.pending_entries.is_empty() {
            listener.entry_sent((0, 1));
        }
        listener.roles = Some(fixture_scene_roles(&listener));
        listener.progression = Some(Arc::new(
            crate::progression::Content::from_json(&crate::progression::tests::combined()).unwrap(),
        ));
        let (car, bounds) = car_outside_spot(&mut listener, participant);
        install_collectible_total_scene(&mut listener);
        restore_collected(&mut listener, "Unrelated");
        let part = [42; 16];
        let volume = site(70);
        let accept = site(30);
        let prompt = site(81);
        Arc::make_mut(listener.prologue.as_mut().unwrap())
            .volumes
            .collectibles
            .push(nfs_content::collectibles::Placement {
                id: "Donor_Test".into(),
                volume,
                prompt: Some(prompt),
                accept: Some(accept),
                donor: Some(nfs_content::collectibles::Donor {
                    part,
                    message_hash: 19,
                }),
                bounds,
                hud: fixture_hud(),
                donut: None,
                launcher: site(32),
                collected: site(33),
            });
        let (scene, selector) = listener
            .players
            .objects()
            .scene_endpoint(accept.scene_key, accept.serializer)
            .unwrap();
        let press = participant_event(scene, selector, participant, 0);
        assert!(send(&mut listener, 1, 47, press.span()));
        assert!(listener.story_pending.is_empty());
        let (scene, selector) = listener
            .players
            .objects()
            .scene_endpoint(volume.scene_key, volume.serializer)
            .unwrap();
        assert!(send(
            &mut listener,
            2,
            47,
            crossing(scene, selector, participant, 2, 0).span()
        ));
        assert!(listener.story_pending.is_empty());
        assert!(send(&mut listener, 3, 47, press.span()));
        assert!(listener.story_pending.is_empty());
        listener.world_cars.insert(car, (participant, true));
        assert!(send(&mut listener, 4, 47, press.span()));
        assert!(listener.story_pending.is_empty());
        let edge = [
            bounds.center[0],
            bounds.center[1],
            bounds.center[2] + bounds.half_extents[0] - 0.125,
        ];
        park_car(&mut listener, car, edge);
        listener.advance_collectible_huds().unwrap();
        assert!(send(&mut listener, 5, 47, press.span()));
        assert!(send(&mut listener, 6, 47, press.span()));
        assert_eq!(listener.story_pending.len(), 1);
        assert_eq!(
            listener.story_pending[0].action,
            crate::net::items::story::Action::Collectible {
                message: Some(19),
                spot: nfs_services::collectibles::Spot {
                    key: nfs_services::persistent::key("donor_test"),
                    part: Some(part),
                },
            }
        );
        let prompt = listener
            .players
            .objects()
            .scene_endpoint(prompt.scene_key, prompt.serializer)
            .unwrap();
        let prompt_methods = |listener: &mut PlayerListener| {
            send_all(listener)
                .into_iter()
                .filter_map(|rpc| match rpc {
                    HostRpc::GameMode(c) if (c.target, c.selector) == prompt => Some(c.method),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(prompt_methods(&mut listener), [0]);
        let job = listener.take_story().unwrap();
        assert!(send(&mut listener, 7, 47, press.span()));
        assert!(listener.story_pending.is_empty());
        // Storage failures still end the exchange. Capacity alone keeps this
        // visit alive and re-arms the consumed button when the queue drains.
        crate::net::items::tests::decline_full_donor(&mut listener, job).await;
        listener.session_backlog = MAX_PENDING;
        listener.advance_collectible_huds().unwrap();
        assert!(prompt_methods(&mut listener).is_empty());
        listener.session_backlog = 0;
        listener.advance_collectible_huds().unwrap();
        assert_eq!(prompt_methods(&mut listener), [0]);
        listener.advance_collectible_huds().unwrap();
        assert!(prompt_methods(&mut listener).is_empty());
        assert!(send(&mut listener, 8, 47, press.span()));
        assert_eq!(listener.story_pending.len(), 1);
        assert!(prompt_methods(&mut listener).is_empty());
        let job = listener.take_story().unwrap();

        // Build the two owned progression roots used by the normal commit callback.
        let (_, _, snapshot) = crate::progression::tests::local();
        let before = Arc::new(crate::progression::tests::tables().view(&snapshot).unwrap());
        let progression = &job.progression;
        let restored = progression
            .catalog
            .restore(&before, progression.settings)
            .unwrap();
        for branch in [Branch::Intro, Branch::Main] {
            let creation = progression
                .construction
                .build(
                    branch,
                    restored.branch(branch),
                    participant,
                    scene,
                    |_, _| {
                        Some(SceneEndpoint {
                            ghost: scene,
                            selector: 1,
                        })
                    },
                )
                .unwrap();
            listener
                .players
                .spawn_entities(vec![creation], progression.construction.content())
                .unwrap();
        }
        restore_collected(&mut listener, "Donor_Test");
        let committed = crate::net::items::story::Committed {
            loaded: listener.persistent.replace(before).unwrap(),
            items: Default::default(),
            notifications: vec![],
            reward: None,
        };
        listener.session_backlog = MAX_PENDING;
        listener.story_committed(&job, committed.clone()).unwrap();
        assert!(listener.spot_collected("Donor_Test"));
        listener.advance_collectible_huds().unwrap();
        assert!(prompt_methods(&mut listener).is_empty());
        listener.session_backlog = 0;
        listener.advance_collectible_huds().unwrap();
        assert_eq!(prompt_methods(&mut listener), [1]);
        listener.story_committed(&job, committed).unwrap();
        for (frame, method) in [(9, 3), (10, 2)] {
            assert!(send(
                &mut listener,
                frame,
                47,
                crossing(scene, selector, participant, method, 0).span()
            ));
        }
        assert!(send(&mut listener, 11, 47, press.span()));
        assert!(prompt_methods(&mut listener).is_empty());
        assert!(listener.story_pending.is_empty());
    }

    #[test]
    fn cop_patrol_requests_are_consumed_without_an_answer() {
        use super::super::tests::send;
        let (mut listener, participant, _) = at_drive_boundary();
        Arc::make_mut(listener.prologue.as_mut().unwrap())
            .volumes
            .cop_patrols
            .insert(site(80));
        let (scene, selector) = listener.players.objects().scene_endpoint(909, 80).unwrap();
        let body = participant_event(scene, selector, participant, 0b1010101);
        let unsupported = listener.unsupported_rpcs;
        let rpcs = listener.pending_rpcs.len();
        assert!(send(&mut listener, 1, 47, body.span()));
        assert_eq!(listener.unsupported_rpcs, unsupported);
        assert_eq!(listener.pending_rpcs.len(), rpcs);
    }
}
