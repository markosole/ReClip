//! Reversible typed edit commands.

use std::collections::HashSet;

use runeshot_domain::DocumentRect;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::{Document, DocumentError, GroupNode, Node, NodeId, NodeKind};

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
pub struct NodeLocation {
    pub parent: Option<NodeId>,
    pub index: usize,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PlacedNode {
    pub index: usize,
    pub node: Node,
}

#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum HistoryMerge {
    #[default]
    Never,
    /// Consecutive replacements of the same node/crop become one undo step.
    Continuous,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "command", rename_all = "snake_case")]
pub enum EditCommand {
    /// An atomic gesture. Children execute in order and undo in reverse order.
    Batch {
        commands: Vec<EditCommand>,
    },
    Insert {
        location: NodeLocation,
        node: Node,
    },
    Remove {
        location: NodeLocation,
        node: Node,
    },
    Replace {
        id: NodeId,
        before: Node,
        after: Node,
    },
    /// Keep brush history proportional to the new footprint, even on a long freehand stroke.
    BrushMask {
        id: NodeId,
        index: usize,
        mask: crate::BrushMask,
        attach: bool,
    },
    Reorder {
        parent: Option<NodeId>,
        from: usize,
        to: usize,
    },
    Group {
        parent: Option<NodeId>,
        members: Vec<PlacedNode>,
        group: Node,
        group_index: usize,
    },
    Ungroup {
        parent: Option<NodeId>,
        members: Vec<PlacedNode>,
        group: Node,
        group_index: usize,
    },
    SetCrop {
        before: DocumentRect,
        after: DocumentRect,
    },
    SetCropOrientation {
        before: (DocumentRect, u8),
        after: (DocumentRect, u8),
    },
}

impl EditCommand {
    pub fn apply(&self, document: &mut Document) -> Result<(), EditError> {
        // An existing Document is valid. These edits check their preconditions before
        // mutation, and cannot invalidate unrelated geometry or leave an empty group.
        match self {
            Self::Insert { node, .. } => {
                let mut ids = std::collections::HashSet::new();
                node.validate(&mut ids)?;
                if let Some(id) = ids.into_iter().find(|id| document.node(*id).is_some()) {
                    return Err(crate::DocumentError::DuplicateNodeId(id).into());
                }
                return self.apply_unchecked(document);
            }
            Self::Remove { location, .. } if location.parent.is_none() => {
                return self.apply_unchecked(document);
            }
            Self::Reorder { .. } => return self.apply_unchecked(document),
            Self::BrushMask {
                id, mask, attach, ..
            } => {
                if *attach {
                    let node = document.node(*id).ok_or(EditError::NodeNotFound(*id))?;
                    if !crate::eraser::brush::accepts_brush(node.kind()) {
                        return Err(crate::DocumentError::InvalidNodeValue(
                            "this node cannot carry a brush mask",
                        )
                        .into());
                    }
                    mask.validate()?;
                }
                return self.apply_unchecked(document);
            }
            _ => {}
        }
        let previous_nodes = document.nodes.clone();
        let previous_crop = document.crop();
        let previous_orientation = document.quarter_turns();
        if let Err(error) = self
            .apply_unchecked(document)
            .and_then(|()| document.validate().map_err(EditError::from))
        {
            document.nodes = previous_nodes;
            document.set_crop_unchecked(previous_crop);
            document.set_quarter_turns_unchecked(previous_orientation);
            return Err(error);
        }
        Ok(())
    }

    #[must_use]
    pub fn inverse(&self) -> Self {
        match self {
            Self::BrushMask {
                id,
                index,
                mask,
                attach,
            } => Self::BrushMask {
                id: *id,
                index: *index,
                mask: mask.clone(),
                attach: !attach,
            },
            Self::Batch { commands } => Self::Batch {
                commands: commands.iter().rev().map(Self::inverse).collect(),
            },
            Self::Insert { location, node } => Self::Remove {
                location: *location,
                node: node.clone(),
            },
            Self::Remove { location, node } => Self::Insert {
                location: *location,
                node: node.clone(),
            },
            Self::Replace { id, before, after } => Self::Replace {
                id: *id,
                before: after.clone(),
                after: before.clone(),
            },
            Self::Reorder { parent, from, to } => Self::Reorder {
                parent: *parent,
                from: *to,
                to: *from,
            },
            Self::Group {
                parent,
                members,
                group,
                group_index,
            } => Self::Ungroup {
                parent: *parent,
                members: members.clone(),
                group: group.clone(),
                group_index: *group_index,
            },
            Self::Ungroup {
                parent,
                members,
                group,
                group_index,
            } => Self::Group {
                parent: *parent,
                members: members.clone(),
                group: group.clone(),
                group_index: *group_index,
            },
            Self::SetCrop { before, after } => Self::SetCrop {
                before: *after,
                after: *before,
            },
            Self::SetCropOrientation { before, after } => Self::SetCropOrientation {
                before: *after,
                after: *before,
            },
        }
    }

    pub fn estimated_bytes(&self) -> usize {
        // Count owned data without allocating a JSON buffer or walking every sample on
        // pointer release. Count shared payloads for each entry to keep the budget conservative.
        let payload = match self {
            Self::Batch { commands } => {
                commands.capacity() * size_of::<Self>()
                    + commands
                        .iter()
                        .map(|cmd| cmd.estimated_bytes() - size_of::<Self>())
                        .sum::<usize>()
            }
            Self::Insert { node, .. } | Self::Remove { node, .. } => node.heap_bytes(),
            Self::Replace { before, after, .. } => before.heap_bytes() + after.heap_bytes(),
            Self::BrushMask { mask, .. } => size_of_val(mask.segments.as_slice()),
            Self::Group { group, members, .. } | Self::Ungroup { group, members, .. } => {
                group.heap_bytes()
                    + members.capacity() * size_of::<PlacedNode>()
                    + members
                        .iter()
                        .map(|member| member.node.heap_bytes())
                        .sum::<usize>()
            }
            Self::Reorder { .. } | Self::SetCrop { .. } | Self::SetCropOrientation { .. } => 0,
        };
        size_of::<Self>() + payload
    }

    pub(crate) fn merged(&self, next: &Self) -> Option<Self> {
        match (self, next) {
            (
                Self::Replace { id, before, after },
                Self::Replace {
                    id: next_id,
                    before: next_before,
                    after: next_after,
                },
            ) if id == next_id && after == next_before => Some(Self::Replace {
                id: *id,
                before: before.clone(),
                after: next_after.clone(),
            }),
            (
                Self::SetCrop { before, after },
                Self::SetCrop {
                    before: next_before,
                    after: next_after,
                },
            ) if after == next_before => Some(Self::SetCrop {
                before: *before,
                after: *next_after,
            }),
            _ => None,
        }
    }

    fn apply_unchecked(&self, document: &mut Document) -> Result<(), EditError> {
        match self {
            Self::BrushMask {
                id,
                index,
                mask,
                attach,
            } => apply_brush_mask(document, *id, *index, mask, *attach)?,
            Self::Batch { commands } => {
                if commands.is_empty() {
                    return Err(EditError::NoChange);
                }
                for command in commands {
                    command.apply_unchecked(document)?;
                }
            }
            Self::Insert { location, node } => {
                let list = list_mut(document, location.parent)?;
                if location.index > list.len() {
                    return Err(EditError::IndexOutOfBounds(*location));
                }
                list.insert(location.index, node.clone());
            }
            Self::Remove { location, node } => {
                let list = list_mut(document, location.parent)?;
                let Some(current) = list.get(location.index) else {
                    return Err(EditError::IndexOutOfBounds(*location));
                };
                if current != node {
                    return Err(EditError::CommandConflict("node to remove changed"));
                }
                list.remove(location.index);
            }
            Self::Replace { id, before, after } => {
                if before.id() != *id || after.id() != *id {
                    return Err(EditError::CommandConflict(
                        "replacement node ids do not match the target",
                    ));
                }
                let current =
                    find_node_mut(document.nodes_mut(), *id).ok_or(EditError::NodeNotFound(*id))?;
                if current != before {
                    return Err(EditError::CommandConflict("node to replace changed"));
                }
                *current = after.clone();
            }
            Self::Reorder { parent, from, to } => {
                let list = list_mut(document, *parent)?;
                if *from >= list.len() || *to >= list.len() {
                    return Err(EditError::IndexOutOfBounds(NodeLocation {
                        parent: *parent,
                        index: (*from).max(*to),
                    }));
                }
                if from == to {
                    return Err(EditError::NoChange);
                }
                let node = list.remove(*from);
                list.insert(*to, node);
            }
            Self::Group {
                parent,
                members,
                group,
                group_index,
            } => apply_group(document, *parent, members, group, *group_index)?,
            Self::Ungroup {
                parent,
                members,
                group,
                group_index,
            } => apply_ungroup(document, *parent, members, group, *group_index)?,
            Self::SetCrop { before, after } => {
                if document.crop() != *before {
                    return Err(EditError::CommandConflict("crop changed"));
                }
                if before == after {
                    return Err(EditError::NoChange);
                }
                document.set_crop_unchecked(*after);
            }
            Self::SetCropOrientation { before, after } => {
                if (document.crop(), document.quarter_turns()) != *before {
                    return Err(EditError::CommandConflict("crop or orientation changed"));
                }
                if before == after {
                    return Err(EditError::NoChange);
                }
                document.set_crop_unchecked(after.0);
                document.set_quarter_turns_unchecked(after.1);
            }
        }
        Ok(())
    }
}

fn apply_brush_mask(
    document: &mut Document,
    id: NodeId,
    index: usize,
    mask: &crate::BrushMask,
    attach: bool,
) -> Result<(), EditError> {
    let node = find_node_mut(document.nodes_mut(), id).ok_or(EditError::NodeNotFound(id))?;
    if attach && node.erasures.len() == index {
        std::sync::Arc::make_mut(&mut node.erasures).push(mask.clone());
    } else if !attach
        && node.erasures.len().checked_sub(1) == Some(index)
        && node.erasures.last() == Some(mask)
    {
        std::sync::Arc::make_mut(&mut node.erasures).pop();
    } else {
        return Err(EditError::CommandConflict("eraser mask changed"));
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Error)]
pub enum EditError {
    #[error(transparent)]
    Document(#[from] DocumentError),
    #[error("node {0:?} was not found")]
    NodeNotFound(NodeId),
    #[error("parent {0:?} is not a group")]
    ParentNotGroup(NodeId),
    #[error("node index is out of bounds at {0:?}")]
    IndexOutOfBounds(NodeLocation),
    #[error("edit command conflicts with the current document: {0}")]
    CommandConflict(&'static str),
    #[error("selected nodes must be direct siblings")]
    NotSiblings,
    #[error("at least one node is required")]
    EmptySelection,
    #[error("edit would not change the document")]
    NoChange,
    #[error("history has no {0} command")]
    HistoryEmpty(&'static str),
    #[error("history limits must be greater than zero")]
    InvalidHistoryLimits,
}

pub(crate) fn locate_node(document: &Document, id: NodeId) -> Option<(NodeLocation, &Node)> {
    locate_in(&document.nodes, None, id)
}

pub(crate) fn list_ref(document: &Document, parent: Option<NodeId>) -> Result<&[Node], EditError> {
    match parent {
        None => Ok(&document.nodes),
        Some(parent) => find_group_children(&document.nodes, parent)
            .map(Vec::as_slice)
            .ok_or(EditError::ParentNotGroup(parent)),
    }
}

fn list_mut(document: &mut Document, parent: Option<NodeId>) -> Result<&mut Vec<Node>, EditError> {
    match parent {
        None => Ok(document.nodes_mut()),
        Some(parent) => find_group_children_mut(document.nodes_mut(), parent)
            .ok_or(EditError::ParentNotGroup(parent)),
    }
}

fn locate_in(nodes: &[Node], parent: Option<NodeId>, id: NodeId) -> Option<(NodeLocation, &Node)> {
    for (index, node) in nodes.iter().enumerate() {
        if node.id() == id {
            return Some((NodeLocation { parent, index }, node));
        }
        if let NodeKind::Group(group) = node.kind()
            && let Some(found) = locate_in(group.children(), Some(node.id()), id)
        {
            return Some(found);
        }
    }
    None
}

fn find_node_mut(nodes: &mut [Node], id: NodeId) -> Option<&mut Node> {
    for node in nodes {
        if node.id() == id {
            return Some(node);
        }
        if matches!(node.kind(), NodeKind::Group(_))
            && let NodeKind::Group(group) = node.kind_mut()
            && let Some(found) = find_node_mut(&mut group.children, id)
        {
            return Some(found);
        }
    }
    None
}

fn find_group_children(nodes: &[Node], id: NodeId) -> Option<&Vec<Node>> {
    for node in nodes {
        if node.id() == id {
            return match node.kind() {
                NodeKind::Group(group) => Some(&group.children),
                _ => None,
            };
        }
        if let NodeKind::Group(group) = node.kind()
            && let Some(found) = find_group_children(group.children(), id)
        {
            return Some(found);
        }
    }
    None
}

fn find_group_children_mut(nodes: &mut [Node], id: NodeId) -> Option<&mut Vec<Node>> {
    for node in nodes {
        if node.id() == id {
            return match node.kind_mut() {
                NodeKind::Group(group) => Some(&mut group.children),
                _ => None,
            };
        }
        if matches!(node.kind(), NodeKind::Group(_))
            && let NodeKind::Group(group) = node.kind_mut()
            && let Some(found) = find_group_children_mut(&mut group.children, id)
        {
            return Some(found);
        }
    }
    None
}

fn apply_group(
    document: &mut Document,
    parent: Option<NodeId>,
    members: &[PlacedNode],
    group: &Node,
    group_index: usize,
) -> Result<(), EditError> {
    validate_group_payload(members, group, group_index)?;
    let list = list_mut(document, parent)?;
    for member in members {
        if list.get(member.index) != Some(&member.node) {
            return Err(EditError::CommandConflict("group member changed"));
        }
    }
    for member in members.iter().rev() {
        list.remove(member.index);
    }
    if group_index > list.len() {
        return Err(EditError::IndexOutOfBounds(NodeLocation {
            parent,
            index: group_index,
        }));
    }
    list.insert(group_index, group.clone());
    Ok(())
}

fn apply_ungroup(
    document: &mut Document,
    parent: Option<NodeId>,
    members: &[PlacedNode],
    group: &Node,
    group_index: usize,
) -> Result<(), EditError> {
    validate_group_payload(members, group, group_index)?;
    let list = list_mut(document, parent)?;
    if list.get(group_index) != Some(group) {
        return Err(EditError::CommandConflict("group changed"));
    }
    list.remove(group_index);
    for member in members {
        if member.index > list.len() {
            return Err(EditError::IndexOutOfBounds(NodeLocation {
                parent,
                index: member.index,
            }));
        }
        list.insert(member.index, member.node.clone());
    }
    Ok(())
}

fn validate_group_payload(
    members: &[PlacedNode],
    group: &Node,
    group_index: usize,
) -> Result<(), EditError> {
    if members.is_empty() {
        return Err(EditError::EmptySelection);
    }
    if members
        .windows(2)
        .any(|pair| pair[0].index >= pair[1].index)
        || members[0].index != group_index
    {
        return Err(EditError::CommandConflict(
            "group members are not ordered by original index",
        ));
    }
    let NodeKind::Group(group_node) = group.kind() else {
        return Err(EditError::CommandConflict(
            "group command has a non-group node",
        ));
    };
    if group_node.children()
        != members
            .iter()
            .map(|member| member.node.clone())
            .collect::<Vec<_>>()
    {
        return Err(EditError::CommandConflict(
            "group children do not match selected members",
        ));
    }
    let mut ids = HashSet::new();
    if !members.iter().all(|member| ids.insert(member.node.id())) {
        return Err(EditError::CommandConflict("group member appears twice"));
    }
    Ok(())
}

pub(crate) fn group_command(
    document: &Document,
    ids: &[NodeId],
    group_id: NodeId,
) -> Result<EditCommand, EditError> {
    if ids.is_empty() {
        return Err(EditError::EmptySelection);
    }
    let mut seen = HashSet::new();
    if !ids.iter().all(|id| seen.insert(*id)) {
        return Err(EditError::CommandConflict("node selected more than once"));
    }
    let located: Vec<_> = ids
        .iter()
        .map(|id| {
            locate_node(document, *id)
                .map(|(location, node)| (location, node.clone()))
                .ok_or(EditError::NodeNotFound(*id))
        })
        .collect::<Result<_, _>>()?;
    let parent = located[0].0.parent;
    if located
        .iter()
        .any(|(location, _)| location.parent != parent)
    {
        return Err(EditError::NotSiblings);
    }
    let mut members: Vec<_> = located
        .into_iter()
        .map(|(location, node)| PlacedNode {
            index: location.index,
            node,
        })
        .collect();
    members.sort_by_key(|member| member.index);
    let group_index = members[0].index;
    let group = Node::new(
        group_id,
        NodeKind::Group(GroupNode::new(
            members.iter().map(|member| member.node.clone()).collect(),
        )?),
    );
    Ok(EditCommand::Group {
        parent,
        members,
        group,
        group_index,
    })
}

pub(crate) fn ungroup_command(
    document: &Document,
    group_id: NodeId,
) -> Result<EditCommand, EditError> {
    let (location, group) =
        locate_node(document, group_id).ok_or(EditError::NodeNotFound(group_id))?;
    let NodeKind::Group(group_node) = group.kind() else {
        return Err(EditError::ParentNotGroup(group_id));
    };
    let members = group_node
        .children()
        .iter()
        .cloned()
        .enumerate()
        .map(|(offset, node)| PlacedNode {
            index: location.index + offset,
            node,
        })
        .collect();
    Ok(EditCommand::Ungroup {
        parent: location.parent,
        members,
        group: group.clone(),
        group_index: location.index,
    })
}
