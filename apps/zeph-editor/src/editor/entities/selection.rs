use std::collections::HashSet;

use super::tree::Tree;

#[derive(Clone, Default)]
pub(super) struct Selection {
    members: HashSet<String>,
    active: Option<String>,
    anchor: Option<String>,
}

impl Selection {
    pub fn len(&self) -> usize {
        self.members.len()
    }

    pub fn active(&self) -> Option<&str> {
        self.active.as_deref()
    }

    pub fn contains(&self, id: &str) -> bool {
        self.members.contains(id)
    }

    pub fn replace(&mut self, id: Option<&str>) {
        if self.active() == id && self.members.len() == usize::from(id.is_some()) {
            return;
        }
        self.members.clear();
        if let Some(id) = id {
            self.members.insert(id.to_owned());
        }
        self.active = id.map(str::to_owned);
        self.anchor.clone_from(&self.active);
    }

    pub fn reconcile(&mut self, tree: &Tree) {
        self.members.retain(|id| tree.can_select(id));
        if self.active().is_some_and(|id| !self.contains(id)) {
            self.active = self.members.iter().min_by_key(|id| tree.index(id)).cloned();
        }
        if self.anchor.as_ref().is_some_and(|id| !self.contains(id)) {
            self.anchor.clone_from(&self.active);
        }
    }

    pub fn select(&mut self, tree: &Tree, id: &str, additive: bool, range: bool) {
        if !tree.can_select(id) {
            return;
        }
        if range && let Some(target) = tree.row_index(id) {
            let anchor = self
                .anchor
                .as_deref()
                .and_then(|id| tree.row_index(id))
                .or_else(|| self.active().and_then(|id| tree.row_index(id)))
                .unwrap_or(target);
            if !additive {
                self.members.clear();
            }
            self.members.extend(
                tree.rows()[anchor.min(target)..=anchor.max(target)]
                    .iter()
                    .filter(|row| !tree.is_locked(row.node))
                    .map(|row| tree.id(row.node).to_owned()),
            );
            self.anchor = Some(tree.id(tree.rows()[anchor].node).to_owned());
            self.active = Some(id.to_owned());
        } else if additive {
            if self.members.remove(id) {
                self.reconcile(tree);
            } else {
                self.members.insert(id.to_owned());
                self.active = Some(id.to_owned());
            }
            self.anchor.clone_from(&self.active);
        } else {
            self.replace(Some(id));
        }
    }
}
