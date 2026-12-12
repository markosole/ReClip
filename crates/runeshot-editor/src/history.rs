//! Editor facade and bounded undo/redo history.

use std::collections::VecDeque;

use runeshot_domain::DocumentRect;

use crate::command::{group_command, list_ref, locate_node, ungroup_command};
use crate::{Document, EditCommand, EditError, HistoryMerge, Node, NodeId, NodeLocation};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HistoryLimits {
    pub max_commands: usize,
    pub max_bytes: usize,
}

impl HistoryLimits {
    pub const fn new(max_commands: usize, max_bytes: usize) -> Result<Self, EditError> {
        if max_commands == 0 || max_bytes == 0 {
            Err(EditError::InvalidHistoryLimits)
        } else {
            Ok(Self {
                max_commands,
                max_bytes,
            })
        }
    }
}

impl Default for HistoryLimits {
    fn default() -> Self {
        Self {
            max_commands: 500,
            max_bytes: 256 * 1024 * 1024,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HistoryStats {
    pub undo_commands: usize,
    pub redo_commands: usize,
    pub retained_bytes: usize,
}

/// Unique identity for one semantic document state in an editor's history graph.
///
/// Undo and redo restore prior identities. A new branch or a continuously merged update always
/// receives a fresh identity, so savepoints cannot accidentally match unrelated later content.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct HistoryRevision(u64);

impl HistoryRevision {
    #[must_use]
    pub const fn get(self) -> u64 {
        self.0
    }
}

#[derive(Clone, Debug)]
struct HistoryEntry {
    command: EditCommand,
    bytes: usize,
    before: HistoryRevision,
    after: HistoryRevision,
}

#[derive(Clone, Debug)]
pub struct Editor {
    document: Document,
    limits: HistoryLimits,
    undo: VecDeque<HistoryEntry>,
    redo: Vec<HistoryEntry>,
    retained_bytes: usize,
    revision: HistoryRevision,
    next_revision: u64,
}

impl Editor {
    pub fn new(document: Document, limits: HistoryLimits) -> Result<Self, EditError> {
        if limits.max_commands == 0 || limits.max_bytes == 0 {
            return Err(EditError::InvalidHistoryLimits);
        }
        document.validate()?;
        Ok(Self {
            document,
            limits,
            undo: VecDeque::new(),
            redo: Vec::new(),
            retained_bytes: 0,
            revision: HistoryRevision::default(),
            next_revision: 1,
        })
    }

    pub const fn document(&self) -> &Document {
        &self.document
    }

    pub const fn limits(&self) -> HistoryLimits {
        self.limits
    }

    #[must_use]
    pub const fn revision(&self) -> HistoryRevision {
        self.revision
    }

    pub fn stats(&self) -> HistoryStats {
        HistoryStats {
            undo_commands: self.undo.len(),
            redo_commands: self.redo.len(),
            retained_bytes: self.retained_bytes,
        }
    }

    /// Commands in timeline order, paired with whether the command is currently applied.
    pub fn history_entries(&self) -> impl DoubleEndedIterator<Item = (&EditCommand, bool)> {
        self.undo
            .iter()
            .map(|entry| (&entry.command, true))
            .chain(self.redo.iter().rev().map(|entry| (&entry.command, false)))
    }

    /// The current revision and every revision still reachable through undo or redo.
    pub fn retained_revisions(&self) -> impl Iterator<Item = HistoryRevision> + '_ {
        let oldest = self
            .undo
            .front()
            .map_or(self.revision, |entry| entry.before);
        std::iter::once(oldest).chain(
            self.undo
                .iter()
                .chain(self.redo.iter().rev())
                .map(|entry| entry.after),
        )
    }

    pub fn execute(&mut self, command: EditCommand, merge: HistoryMerge) -> Result<(), EditError> {
        command.apply(&mut self.document)?;
        self.record(command, merge);
        Ok(())
    }

    pub fn add_node(
        &mut self,
        parent: Option<NodeId>,
        index: usize,
        node: Node,
    ) -> Result<(), EditError> {
        self.execute(
            EditCommand::Insert {
                location: NodeLocation { parent, index },
                node,
            },
            HistoryMerge::Never,
        )
    }

    pub fn remove_node(&mut self, id: NodeId) -> Result<(), EditError> {
        let (location, node) =
            locate_node(&self.document, id).ok_or(EditError::NodeNotFound(id))?;
        self.execute(
            EditCommand::Remove {
                location,
                node: node.clone(),
            },
            HistoryMerge::Never,
        )
    }

    pub fn replace_node(
        &mut self,
        replacement: Node,
        merge: HistoryMerge,
    ) -> Result<(), EditError> {
        let id = replacement.id();
        let (_, before) = locate_node(&self.document, id).ok_or(EditError::NodeNotFound(id))?;
        if before == &replacement {
            return Err(EditError::NoChange);
        }
        self.execute(
            EditCommand::Replace {
                id,
                before: before.clone(),
                after: replacement,
            },
            merge,
        )
    }

    pub fn reorder(
        &mut self,
        parent: Option<NodeId>,
        from: usize,
        to: usize,
    ) -> Result<(), EditError> {
        self.execute(
            EditCommand::Reorder { parent, from, to },
            HistoryMerge::Never,
        )
    }

    pub fn group(&mut self, ids: &[NodeId], group_id: NodeId) -> Result<(), EditError> {
        let command = group_command(&self.document, ids, group_id)?;
        self.execute(command, HistoryMerge::Never)
    }

    pub fn ungroup(&mut self, group_id: NodeId) -> Result<(), EditError> {
        let command = ungroup_command(&self.document, group_id)?;
        self.execute(command, HistoryMerge::Never)
    }

    pub fn set_crop(&mut self, crop: DocumentRect, merge: HistoryMerge) -> Result<(), EditError> {
        self.execute(
            EditCommand::SetCrop {
                before: self.document.crop(),
                after: crop,
            },
            merge,
        )
    }

    pub fn append_index(&self, parent: Option<NodeId>) -> Result<usize, EditError> {
        Ok(list_ref(&self.document, parent)?.len())
    }

    pub fn undo(&mut self) -> Result<(), EditError> {
        let entry = self
            .undo
            .pop_back()
            .ok_or(EditError::HistoryEmpty("undo"))?;
        if let Err(error) = entry.command.inverse().apply(&mut self.document) {
            self.undo.push_back(entry);
            return Err(error);
        }
        self.revision = entry.before;
        self.redo.push(entry);
        Ok(())
    }

    pub fn redo(&mut self) -> Result<(), EditError> {
        let entry = self.redo.pop().ok_or(EditError::HistoryEmpty("redo"))?;
        if let Err(error) = entry.command.apply(&mut self.document) {
            self.redo.push(entry);
            return Err(error);
        }
        self.revision = entry.after;
        self.undo.push_back(entry);
        Ok(())
    }

    fn record(&mut self, command: EditCommand, merge: HistoryMerge) {
        for discarded in self.redo.drain(..) {
            self.retained_bytes -= discarded.bytes;
        }
        let after = self.fresh_revision();
        if merge == HistoryMerge::Continuous
            && let Some(merged) = self
                .undo
                .back()
                .and_then(|previous| previous.command.merged(&command))
        {
            let previous = self
                .undo
                .back_mut()
                .expect("a merged command has an existing history entry");
            self.retained_bytes -= previous.bytes;
            previous.bytes = merged.estimated_bytes();
            self.retained_bytes += previous.bytes;
            previous.command = merged;
            previous.after = after;
        } else {
            let bytes = command.estimated_bytes();
            self.retained_bytes += bytes;
            self.undo.push_back(HistoryEntry {
                bytes,
                command,
                before: self.revision,
                after,
            });
        }
        self.revision = after;
        self.trim_history();
    }

    fn fresh_revision(&mut self) -> HistoryRevision {
        let revision = HistoryRevision(self.next_revision);
        self.next_revision = self
            .next_revision
            .checked_add(1)
            .expect("an editor cannot exhaust revision identities in one process");
        revision
    }

    fn trim_history(&mut self) {
        while self.undo.len() > self.limits.max_commands
            || self.retained_bytes > self.limits.max_bytes
        {
            let Some(entry) = self.undo.pop_front() else {
                break;
            };
            self.retained_bytes -= entry.bytes;
        }
    }
}
