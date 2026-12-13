use crate::backend::direct::node::ForwardLinks;
use crate::compile_graph::{CompileGraph, Direction, LinkType, NodeIdx, NodeType as CNodeType};
use crate::{CompilerOptions, TaskMonitor};
use itertools::Itertools;
use mchprs_blocks::blocks::Block;
use mchprs_world::TickEntry;
use rustc_hash::FxHashMap;
use std::sync::Arc;
use tracing::trace;

use super::node::{ForwardLink, Node, NodeId, NodeInput, NodeType, Nodes, NonMaxU8};
use super::{DirectBackend, NoteBlockInfo};

#[derive(Debug, Default)]
struct FinalGraphStats {
    update_link_count: usize,
    side_link_count: usize,
    default_link_count: usize,
    nodes_bytes: usize,
}

// Keep links to the same kind of node together, in a fixed order independent
// of the graph's node numbering. Iterating a HashMap of groups can change
// the insertion order of ticks with equal delay and priority on every compile.
fn forward_link_group(ty: &CNodeType) -> u8 {
    match ty {
        CNodeType::Repeater { .. } => 0,
        CNodeType::Torch => 1,
        CNodeType::Comparator { .. } => 2,
        CNodeType::Lamp => 3,
        CNodeType::Button => 4,
        CNodeType::Lever => 5,
        CNodeType::PressurePlate => 6,
        CNodeType::Trapdoor => 7,
        CNodeType::Wire => 8,
        CNodeType::Constant => 9,
        CNodeType::NoteBlock { .. } => 10,
    }
}

fn compile_node(
    graph: &CompileGraph,
    node_idx: NodeIdx,
    nodes_len: usize,
    nodes_map: &FxHashMap<NodeIdx, usize>,
    noteblock_info: &mut Vec<NoteBlockInfo>,
    forward_links: &mut ForwardLinks,
    stats: &mut FinalGraphStats,
) -> Node {
    let node = &graph[node_idx];

    const MAX_INPUTS: usize = 255;

    let mut default_input_count = 0;
    let mut side_input_count = 0;

    let mut default_inputs = NodeInput { ss_counts: [0; 16] };
    let mut side_inputs = NodeInput { ss_counts: [0; 16] };
    for edge in graph.edges(node_idx, Direction::Incoming) {
        let weight = edge.weight();
        let distance = weight.ss;
        let source = edge.source();
        let ss = graph[source].state.output_strength.saturating_sub(distance);
        match weight.ty {
            LinkType::Default => {
                if default_input_count >= MAX_INPUTS {
                    panic!(
                        "Exceeded the maximum number of default inputs {}",
                        MAX_INPUTS
                    );
                }
                default_input_count += 1;
                default_inputs.ss_counts[ss as usize] += 1;
            }
            LinkType::Side => {
                if side_input_count >= MAX_INPUTS {
                    panic!("Exceeded the maximum number of side inputs {}", MAX_INPUTS);
                }
                side_input_count += 1;
                side_inputs.ss_counts[ss as usize] += 1;
            }
        }
    }
    stats.default_link_count += default_input_count;
    stats.side_link_count += side_input_count;

    // Make sure signal strength buckets add up to 255 so we can easily check for all zeros in
    // get_bool_input
    default_inputs.ss_counts[0] += (MAX_INPUTS - default_input_count) as u8;
    side_inputs.ss_counts[0] += (MAX_INPUTS - side_input_count) as u8;

    let fwd_link_range = if node.ty != CNodeType::Constant {
        let new_links = graph
            .edges(node_idx, Direction::Outgoing)
            .sorted_by_key(|edge| {
                let target = edge.target();
                (forward_link_group(&graph[target].ty), nodes_map[&target])
            })
            .map(|edge| unsafe {
                let idx = edge.target();
                let idx = nodes_map[&idx];
                assert!(idx < nodes_len);
                // Safety: bounds checked
                let target_id = NodeId::from_index(idx);

                let weight = edge.weight();
                ForwardLink::new(target_id, weight.ty == LinkType::Side, weight.ss)
            });
        forward_links.extend(new_links)
    } else {
        Default::default()
    };
    stats.update_link_count += fwd_link_range.len();

    let ty = match &node.ty {
        CNodeType::Repeater {
            delay,
            facing_diode,
        } => NodeType::Repeater {
            delay: *delay,
            facing_diode: *facing_diode,
        },
        CNodeType::Torch => NodeType::Torch,
        CNodeType::Comparator {
            mode,
            far_input,
            facing_diode,
        } => NodeType::Comparator {
            mode: *mode,
            far_input: far_input.map(|value| NonMaxU8::new(value).unwrap()),
            facing_diode: *facing_diode,
        },
        CNodeType::Lamp => NodeType::Lamp,
        CNodeType::Button => NodeType::Button,
        CNodeType::Lever => NodeType::Lever,
        CNodeType::PressurePlate => NodeType::PressurePlate,
        CNodeType::Trapdoor => NodeType::Trapdoor,
        CNodeType::Wire => NodeType::Wire,
        CNodeType::Constant => NodeType::Constant,
        CNodeType::NoteBlock { instrument, note } => {
            let noteblock_id = noteblock_info.len().try_into().unwrap();
            noteblock_info.push(NoteBlockInfo {
                positions: node.block.iter().copied().map(|(pos, _)| pos).collect(),
                instrument: *instrument,
                note: *note,
                pending: false,
            });
            NodeType::NoteBlock { noteblock_id }
        }
    };

    Node {
        ty,
        default_inputs,
        side_inputs,
        fwd_link_range,
        powered: node.state.powered,
        output_power: node.state.output_strength,
        locked: node.state.repeater_locked,
        pending_tick: false,
        changed: false,
        is_io: node.is_input || node.is_output,
    }
}

pub fn compile(
    backend: &mut DirectBackend,
    graph: CompileGraph,
    ticks: Vec<TickEntry>,
    options: &CompilerOptions,
    _monitor: Arc<TaskMonitor>,
) {
    // Create a mapping from compile to backend node indices
    let mut nodes_map = FxHashMap::with_capacity_and_hasher(graph.node_count(), Default::default());
    for node in graph.node_indices() {
        nodes_map.insert(node, nodes_map.len());
    }
    let nodes_len = nodes_map.len();

    // Lower nodes
    let mut stats = FinalGraphStats::default();
    let nodes = graph
        .node_indices()
        .map(|idx| {
            compile_node(
                &graph,
                idx,
                nodes_len,
                &nodes_map,
                &mut backend.noteblock_info,
                &mut backend.forward_links,
                &mut stats,
            )
        })
        .collect();
    stats.nodes_bytes = nodes_len * std::mem::size_of::<Node>();
    trace!("{:#?}", stats);

    backend.blocks = graph
        .all_node_weights()
        .map(|node| {
            node.block
                .iter()
                .copied()
                .map(|(pos, id)| (pos, Block::from_id(id)))
                .collect()
        })
        .collect();
    backend.nodes = Nodes::new(nodes);

    // Create a mapping from block pos to backend NodeId
    for i in 0..backend.blocks.len() {
        for (pos, _) in backend.blocks[i].iter().copied() {
            backend.pos_map.insert(pos, backend.nodes.get(i));
        }
    }

    // Schedule backend ticks
    for entry in ticks {
        if let Some(node) = backend.pos_map.get(&entry.pos) {
            backend
                .scheduler
                .schedule_tick(*node, entry.ticks_left as usize, entry.tick_priority);
            backend.nodes[*node].pending_tick = true;
        }
    }

    // Dot file output
    if options.export_dot_graph {
        std::fs::write("backend_graph.dot", format!("{}", backend)).unwrap();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::JITBackend;
    use crate::ril::{ast::Global, RILModule};

    #[test]
    fn mixed_fanout_tick_order() {
        let mut module = RILModule::parse_from_string(
            r"
            circuit @fanout {
                %lever = lever false
                %torch = torch true, [%lever:0]
                %sub = comparator subtract, none, false, 15, [%torch:0], [%lever:4]
            }
            ",
        )
        .unwrap();
        let Global::Circuit(mut circuit) = module.globals.shift_remove("fanout").unwrap() else {
            unreachable!()
        };

        // Recompile with both node numberings to exercise the mixed groups.
        for sub_idx in [2, 1].into_iter().cycle().take(32) {
            let mut backend = DirectBackend::default();
            compile(
                &mut backend,
                module.get_graph(&circuit),
                vec![],
                &CompilerOptions::default(),
                Default::default(),
            );
            let lever = backend.nodes.get(0);
            let sub = backend.nodes.get(sub_idx);
            assert_eq!(backend.nodes[sub].output_power, 15);
            backend.set_node(lever, true, 15);
            backend.tick();
            // Both ticks have normal priority. Process the torch first so the
            // subtractor sees the new rear input instead of producing 15 - 11.
            assert_eq!(backend.nodes[sub].output_power, 0);
            circuit.components.swap(1, 2);
        }
    }
}
