// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

use super::*;

pub(super) struct Managers {
    pub mode: [(u32, usize); 3],
    pub sequence: (u32, usize),
    pub mode_bus: u32,
    pub camera_bus: u32,
}

impl Managers {
    pub(super) fn installed(
        graph: &mut Graph<Assets>,
        scenes: &mut SceneLookup<'_>,
        name: &str,
    ) -> Result<Self, Error> {
        let root = scenes
            .roots
            .get(name)
            .ok_or_else(|| bad("missing view manager scene"))?;
        let nodes = graph.read(root.clone())?;
        Self::from_nodes(&nodes, |site| scenes.endpoint(graph, site))
    }

    fn from_nodes(
        nodes: &[Node],
        mut endpoint: impl FnMut(&Site) -> Result<(u32, usize), Error>,
    ) -> Result<Self, Error> {
        let [time, mode, participants] = MANAGER_CLASSES;
        let mode = unique(nodes, mode)?;
        let sequence = unique(nodes, "StateSequenceManagerEntityData")?;
        Ok(Self {
            mode: [
                endpoint(unique(nodes, time)?)?,
                endpoint(mode)?,
                endpoint(unique(nodes, participants)?)?,
            ],
            sequence: endpoint(sequence)?,
            mode_bus: embedded_bus(nodes, mode)?,
            camera_bus: embedded_bus(nodes, sequence)?,
        })
    }

    pub(super) fn validate(&self, views: &[View]) -> Result<(), Error> {
        if views.iter().any(|v| {
            v.managers != self.mode
                || v.sequence_manager != self.sequence
                || v.mode.sub_id != self.mode_bus
                || v.camera.sub_id != self.camera_bus
        }) {
            return Err(Error::Cache("prepared view manager binding"));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
