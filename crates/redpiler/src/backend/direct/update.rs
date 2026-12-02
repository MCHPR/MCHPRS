use mchprs_world::TickPriority;

use super::node::{NodeId, NodeType};
use super::*;

pub(super) fn update_outgoing(
    node_id: NodeId,
    old_power: u8,
    new_power: u8,
    forward_links: &ForwardLinks,
    scheduler: &mut TickScheduler,
    noteblock_info: &mut [NoteBlockInfo],
    nodes: &mut Nodes,
) {
    for forward_link in forward_links.get(&nodes[node_id].fwd_link_range) {
        let side = forward_link.side();
        let distance = forward_link.ss();
        let update = forward_link.node();

        let update_ref = &mut nodes[update];
        let inputs = if side {
            &mut update_ref.side_inputs
        } else {
            &mut update_ref.default_inputs
        };

        let old_power = old_power.saturating_sub(distance);
        let new_power = new_power.saturating_sub(distance);

        if old_power == new_power {
            continue;
        }

        // Safety: signal strength is never larger than 15
        unsafe {
            *inputs.ss_counts.get_unchecked_mut(old_power as usize) -= 1;
            *inputs.ss_counts.get_unchecked_mut(new_power as usize) += 1;
        }

        update::update_node(forward_links, scheduler, noteblock_info, nodes, update);
    }
}

#[inline(always)]
pub(super) fn update_node(
    forward_links: &ForwardLinks,
    scheduler: &mut TickScheduler,
    noteblock_info: &mut [NoteBlockInfo],
    nodes: &mut Nodes,
    node_id: NodeId,
) {
    let node = &mut nodes[node_id];

    match node.ty {
        NodeType::Repeater {
            delay,
            facing_diode,
        } => {
            let should_be_locked = get_bool_side(node);
            if should_be_locked != node.locked {
                set_node_locked(node, should_be_locked);
            }
            if node.locked || node.pending_tick {
                return;
            }

            let should_be_powered = get_bool_input(node);
            if should_be_powered != node.powered {
                let priority = if facing_diode {
                    TickPriority::Highest
                } else if !should_be_powered {
                    TickPriority::Higher
                } else {
                    TickPriority::High
                };
                schedule_tick(scheduler, node_id, node, delay as usize, priority);
            }
        }
        NodeType::Torch => {
            if node.pending_tick {
                return;
            }
            let should_be_powered = !get_bool_input(node);
            if node.powered != should_be_powered {
                schedule_tick(scheduler, node_id, node, 1, TickPriority::Normal);
            }
        }
        NodeType::Comparator {
            mode,
            far_input,
            facing_diode,
        } => {
            if node.pending_tick {
                return;
            }
            let (mut input_power, side_input_power) = get_all_input(node);
            if let Some(far_override) = far_input
                && input_power < 15
            {
                input_power = far_override.get();
            }
            let old_strength = node.output_power;
            let output_power = calculate_comparator_output(mode, input_power, side_input_power);
            if output_power != old_strength {
                let priority = if facing_diode {
                    TickPriority::High
                } else {
                    TickPriority::Normal
                };
                schedule_tick(scheduler, node_id, node, 1, priority);
            }
        }
        NodeType::Lamp => {
            let should_be_lit = get_bool_input(node);
            let lit = node.powered;
            if lit && !should_be_lit {
                schedule_tick(scheduler, node_id, node, 2, TickPriority::Normal);
            } else if !lit && should_be_lit {
                set_leaf_node(node, true);
            }
        }
        NodeType::Trapdoor => {
            let should_be_powered = get_bool_input(node);
            if node.powered != should_be_powered {
                set_leaf_node(node, should_be_powered);
            }
        }
        NodeType::Wire => {
            let (input_power, _) = get_all_input(node);
            if node.output_power != input_power {
                node.output_power = input_power;
                node.changed = true;
            }
        }
        NodeType::NoteBlock { noteblock_id } => {
            let should_be_powered = get_bool_input(node);
            if node.powered != should_be_powered {
                set_leaf_node(node, should_be_powered);
                if should_be_powered {
                    noteblock_info[noteblock_id as usize].pending = true;
                }
            }
        }
        NodeType::CopperBulb => {
            let should_be_powered = get_bool_input(node);
            if node.powered != should_be_powered {
                set_leaf_node(node, should_be_powered);
                if should_be_powered {
                    let old_power = node.output_power;
                    // Toggle the output
                    let new_power = bool_to_ss(old_power == 0);

                    node.output_power = new_power;

                    update_outgoing(
                        node_id,
                        old_power,
                        new_power,
                        forward_links,
                        scheduler,
                        noteblock_info,
                        nodes,
                    );
                }
            }
        }
        _ => {} // unreachable!("Node {:?} should not be updated!", node.ty),
    }
}

/// Set node for use in `update`. None of the nodes here have usable output power,
/// so this function does not set that.
fn set_leaf_node(node: &mut Node, powered: bool) {
    node.powered = powered;
    node.changed = true;
}

fn set_node_locked(node: &mut Node, locked: bool) {
    node.locked = locked;
    node.changed = true;
}
