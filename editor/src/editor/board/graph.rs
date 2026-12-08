use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::Arc;

use engine::audio::{AudioClip, MidiClip};
use serde::{Deserialize, Serialize};

use super::super::panel::{PortDirection, SignalKind};
use super::{Board, Point, WindowId};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in super::super) struct PortHit {
    pub window: WindowId,
    pub port: &'static str,
    pub direction: PortDirection,
    pub signal: SignalKind,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct PortEndpoint {
    pub window: WindowId,
    pub port: String,
}

impl PortEndpoint {
    pub fn new(window: WindowId, port: impl Into<String>) -> Self {
        Self {
            window,
            port: port.into(),
        }
    }
}

/// Directed signal cable connecting a right-side output nub (`from`) to a left-side input nub (`to`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cable {
    pub from: PortEndpoint,
    pub to: PortEndpoint,
}

/// Musical tempo/transport state carried over a `Clock` cable.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in super::super) struct ClockSignal {
    pub bpm: f32,
    pub beats_per_bar: u8,
    pub count_in_bars: u8,
    pub running: bool,
    pub audible: bool,
}

/// Typed immutable dataflow payload carried over a board graph port.
#[derive(Clone)]
pub(in super::super) enum SignalPayload {
    Audio(Arc<AudioClip>),
    Midi(Arc<MidiClip>),
    Clock(ClockSignal),
}

/// Unified revision-tracked dataflow bus evaluated in topological order across board cables.
#[derive(Clone, Default)]
pub(in super::super) struct GraphBus {
    outputs: BTreeMap<PortEndpoint, (u64, SignalPayload)>,
}

impl GraphBus {
    pub fn retain_windows(&mut self, board: &Board) {
        self.outputs.retain(|ep, _| board.window(ep.window).is_some());
    }

    pub fn publish(&mut self, endpoint: PortEndpoint, revision: u64, payload: SignalPayload) {
        self.outputs.insert(endpoint, (revision, payload));
    }

    pub fn unpublish(&mut self, endpoint: &PortEndpoint) {
        self.outputs.remove(endpoint);
    }

    pub fn input(
        &self,
        board: &Board,
        window: WindowId,
        input_port: &str,
    ) -> Option<(PortEndpoint, u64, &SignalPayload)> {
        let src = board.connected_sources(window, input_port).into_iter().next()?;
        let (rev, payload) = self.outputs.get(&src)?;
        Some((src, *rev, payload))
    }

    pub fn audio_input(
        &self,
        board: &Board,
        window: WindowId,
        input_port: &str,
    ) -> Option<(WindowId, u64, Arc<AudioClip>)> {
        let (src, rev, payload) = self.input(board, window, input_port)?;
        match payload {
            SignalPayload::Audio(clip) => Some((src.window, rev, Arc::clone(clip))),
            _ => None,
        }
    }

    pub fn midi_input(
        &self,
        board: &Board,
        window: WindowId,
        input_port: &str,
    ) -> Option<(WindowId, u64, Arc<MidiClip>)> {
        let (src, rev, payload) = self.input(board, window, input_port)?;
        match payload {
            SignalPayload::Midi(clip) => Some((src.window, rev, Arc::clone(clip))),
            _ => None,
        }
    }

    pub fn clock_input(
        &self,
        board: &Board,
        window: WindowId,
        input_port: &str,
    ) -> Option<(WindowId, u64, ClockSignal)> {
        let (src, rev, payload) = self.input(board, window, input_port)?;
        match payload {
            SignalPayload::Clock(clock) => Some((src.window, rev, *clock)),
            _ => None,
        }
    }
}

impl Board {
    pub fn cables(&self) -> &[Cable] {
        &self.cables
    }

    pub(in super::super) fn port_at(&self, world: Point) -> Option<PortHit> {
        let hit_radius = (11.0 / self.zoom).clamp(9.0, 20.0);
        let radius_sq = hit_radius * hit_radius;
        for window in self.windows().rev() {
            if self.picker(window.id).is_some() {
                if window.chrome_bounds().contains(world) {
                    return None;
                }
                continue;
            }
            for direction in [PortDirection::Input, PortDirection::Output] {
                for (def, pos) in window.port_positions(direction) {
                    let dx = world.x - pos.x;
                    let dy = world.y - pos.y;
                    if dx * dx + dy * dy <= radius_sq {
                        return Some(PortHit {
                            window: window.id,
                            port: def.id,
                            direction,
                            signal: def.signal,
                        });
                    }
                }
            }
            if window.chrome_bounds().contains(world) {
                return None;
            }
        }
        None
    }

    pub(in super::super) fn port_position(
        &self,
        endpoint: &PortEndpoint,
        direction: PortDirection,
    ) -> Option<Point> {
        self.window(endpoint.window)?
            .port_position(direction, &endpoint.port)
    }

    pub(in super::super) fn cable_signal(&self, cable: &Cable) -> Option<SignalKind> {
        let from_def = self
            .window(cable.from.window)?
            .port_def(PortDirection::Output, &cable.from.port)?;
        Some(from_def.signal)
    }

    pub(in super::super) fn connect_cable(
        &mut self,
        a: PortEndpoint,
        a_dir: PortDirection,
        b: PortEndpoint,
        b_dir: PortDirection,
    ) -> bool {
        if a_dir == b_dir || a.window == b.window {
            return false;
        }
        let (from, to) = match (a_dir, b_dir) {
            (PortDirection::Output, PortDirection::Input) => (a, b),
            (PortDirection::Input, PortDirection::Output) => (b, a),
            _ => return false,
        };
        let Some(from_def) = self
            .window(from.window)
            .and_then(|w| w.port_def(PortDirection::Output, &from.port))
        else {
            return false;
        };
        let Some(to_def) = self
            .window(to.window)
            .and_then(|w| w.port_def(PortDirection::Input, &to.port))
        else {
            return false;
        };
        if from_def.signal != to_def.signal {
            return false;
        }
        if self.cables.iter().any(|c| c.from == from && c.to == to) {
            return false;
        }
        if self.would_create_cycle(from.window, to.window) {
            return false;
        }
        if !to_def.multi {
            self.cables.retain(|c| c.to != to);
        }
        self.cables.push(Cable { from, to });
        true
    }

    fn would_create_cycle(&self, from: WindowId, to: WindowId) -> bool {
        let mut stack = vec![to];
        let mut visited = BTreeSet::new();
        while let Some(node) = stack.pop() {
            if node == from {
                return true;
            }
            if visited.insert(node) {
                for cable in &self.cables {
                    if cable.from.window == node {
                        stack.push(cable.to.window);
                    }
                }
            }
        }
        false
    }

    pub(in super::super) fn disconnect_port(
        &mut self,
        endpoint: &PortEndpoint,
        direction: PortDirection,
    ) -> Vec<Cable> {
        let mut removed = Vec::new();
        let mut kept = Vec::with_capacity(self.cables.len());
        for cable in self.cables.drain(..) {
            let matches = match direction {
                PortDirection::Input => cable.to == *endpoint,
                PortDirection::Output => cable.from == *endpoint,
            };
            if matches {
                removed.push(cable);
            } else {
                kept.push(cable);
            }
        }
        self.cables = kept;
        removed
    }

    pub fn connected_sources(&self, window: WindowId, input_port: &str) -> Vec<PortEndpoint> {
        self.cables
            .iter()
            .filter(|c| c.to.window == window && c.to.port == input_port)
            .map(|c| c.from.clone())
            .collect()
    }

    pub fn connected_targets(&self, window: WindowId, output_port: &str) -> Vec<PortEndpoint> {
        self.cables
            .iter()
            .filter(|c| c.from.window == window && c.from.port == output_port)
            .map(|c| c.to.clone())
            .collect()
    }

    pub(in super::super) fn port_is_connected(
        &self,
        endpoint: &PortEndpoint,
        direction: PortDirection,
    ) -> bool {
        self.cables.iter().any(|c| match direction {
            PortDirection::Input => c.to == *endpoint,
            PortDirection::Output => c.from == *endpoint,
        })
    }

    /// Returns all board windows in deterministic topological dataflow order (upstream before downstream).
    pub fn topological_order(&self) -> Vec<WindowId> {
        let mut indegree: BTreeMap<WindowId, usize> = BTreeMap::new();
        let mut outgoing: BTreeMap<WindowId, Vec<WindowId>> = BTreeMap::new();
        for w in self.windows() {
            indegree.insert(w.id, 0);
        }
        for cable in &self.cables {
            if indegree.contains_key(&cable.from.window) && indegree.contains_key(&cable.to.window) {
                outgoing
                    .entry(cable.from.window)
                    .or_default()
                    .push(cable.to.window);
                *indegree.entry(cable.to.window).or_insert(0) += 1;
            }
        }
        let mut queue: VecDeque<WindowId> = indegree
            .iter()
            .filter_map(|(&id, &deg)| (deg == 0).then_some(id))
            .collect();
        let mut order = Vec::with_capacity(indegree.len());
        while let Some(id) = queue.pop_front() {
            order.push(id);
            if let Some(children) = outgoing.get(&id) {
                for &child in children {
                    if let Some(deg) = indegree.get_mut(&child) {
                        *deg -= 1;
                        if *deg == 0 {
                            queue.push_back(child);
                        }
                    }
                }
            }
        }
        // Fallback: include any remaining nodes if a deserialized graph were somehow cyclic.
        if order.len() < indegree.len() {
            let seen: BTreeSet<WindowId> = order.iter().copied().collect();
            for &id in indegree.keys() {
                if !seen.contains(&id) {
                    order.push(id);
                }
            }
        }
        order
    }

    pub(super) fn validate_cables(&self) -> bool {
        let mut seen_cables = BTreeSet::new();
        self.cables.iter().all(|cable| {
            cable.from.window != cable.to.window
                && seen_cables.insert((&cable.from, &cable.to))
                && self
                    .window(cable.from.window)
                    .and_then(|w| w.port_def(PortDirection::Output, &cable.from.port))
                    .zip(
                        self.window(cable.to.window)
                            .and_then(|w| w.port_def(PortDirection::Input, &cable.to.port)),
                    )
                    .is_some_and(|(from_def, to_def)| from_def.signal == to_def.signal)
        })
    }
}
