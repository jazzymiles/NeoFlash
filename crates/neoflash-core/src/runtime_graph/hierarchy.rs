//! Runtime hierarchy edits retain authored source addresses and lifetimes.
//! Source retirement still retires moved authored placements; no clock/world is
//! cloned. Unedited source order remains the default for newly appearing refs.
use super::*;

impl RuntimeGraph {
    pub(super) fn set_child_order(&mut self, parent: &ObjectRef, children: Vec<ObjectRef>) {
        self.suffix.insert(
            parent.clone(),
            children
                .iter()
                .filter(|child| {
                    self.dynamic.contains_key(*child) || self.as2_promoted.contains_key(*child)
                })
                .cloned()
                .collect(),
        );
        self.child_order.insert(parent.clone(), children);
    }

    pub(super) fn detach_child(&mut self, child: &ObjectRef) {
        self.stage_order.retain(|id| id != child);
        self.as2_depths.remove(child);
        for state in self.button_states.values_mut() {
            for slot in &mut state.slots {
                if slot.as_ref() == Some(&Some(child.clone())) {
                    *slot = Some(None);
                }
            }
        }
        if let Some(parent) = self.parent(child) {
            let mut children = self.children(&parent);
            children.retain(|id| id != child);
            self.set_child_order(&parent, children);
            if let Some(suffix) = self.suffix.get_mut(&parent) {
                suffix.retain(|id| id != child);
            }
        }
        if let Some(node) = self.dynamic.get_mut(child) {
            node.parent = None;
        } else {
            self.parent_overrides.insert(child.clone(), None);
        }
    }

    pub(super) fn attach_child(&mut self, parent: &ObjectRef, child: &ObjectRef, index: usize) {
        self.detach_child(child);
        let mut children = self.children(parent);
        if let Some(node) = self.dynamic.get_mut(child) {
            node.parent = Some(parent.clone());
            self.suffix
                .entry(parent.clone())
                .or_default()
                .push(child.clone());
        } else {
            if self.as2_promoted.contains_key(child) {
                let suffix = self.suffix.entry(parent.clone()).or_default();
                if !suffix.contains(child) {
                    suffix.push(child.clone());
                }
            }
            if self.source_parent(child).as_ref() == Some(parent) {
                self.parent_overrides.remove(child);
            } else {
                self.parent_overrides
                    .insert(child.clone(), Some(parent.clone()));
            }
        }
        children.insert(index, child.clone());
        self.set_child_order(parent, children);
    }

    /// Clear dead source identities without allowing an effective parent to
    /// accidentally reconnect to a new placement at the same authored path.
    pub(super) fn forget_hierarchy(&mut self, retired: &BTreeSet<ObjectRef>) {
        self.stage_order.retain(|id| !retired.contains(id));
        self.as2_promoted.retain(|id, _| !retired.contains(id));
        self.promoted_symbols.retain(|id, _| !retired.contains(id));
        self.as2_depths
            .retain(|id, (owner, _)| !retired.contains(id) && !retired.contains(owner));
        self.parent_overrides.retain(|id, _| !retired.contains(id));
        for parent in self.parent_overrides.values_mut() {
            if parent.as_ref().is_some_and(|id| retired.contains(id)) {
                *parent = None;
            }
        }
        self.child_order.retain(|id, _| !retired.contains(id));
        for children in self.child_order.values_mut() {
            children.retain(|id| !retired.contains(id));
        }
    }

    /// An independently live child may have been moved under a retiring source
    /// placement. Detach it with its old event route before retiring the owner.
    pub(super) fn retire_hierarchy(&mut self, retired: &BTreeSet<ObjectRef>) {
        let children: Vec<_> = retired
            .iter()
            .flat_map(|parent| self.children(parent))
            .filter(|child| !retired.contains(child))
            .collect();
        for child in children {
            let route = self.route(&child);
            let attached = self.on_stage(&child);
            let mut events = vec![DisplayEvent {
                kind: "removed".into(),
                stage_route: attached,
                target_ref: child.clone(),
                route,
            }];
            if attached {
                for id in self.subtree(&child) {
                    events.push(DisplayEvent {
                        kind: "removed_from_stage".into(),
                        stage_route: true,
                        route: self.route(&id),
                        target_ref: id,
                    });
                }
            }
            self.detach_child(&child);
            if self.events.len().saturating_add(events.len()) <= MAX_DISPLAY_EVENTS {
                self.events.extend(events);
            } else {
                self.events_overflowed = true;
            }
        }
        for parent in retired {
            self.prefix.remove(parent);
            self.suffix.remove(parent);
        }
        self.forget_hierarchy(retired);
    }
}

impl Player {
    /// Layer masks belong to source-layer plans, not mutable display ancestry.
    /// Refuse affected authored edits until those dependencies can be migrated.
    pub(super) fn validate_authored_hierarchy_change(
        &self,
        project: &Project,
        child: &ObjectRef,
    ) -> Result<(), DisplayError> {
        if self.graph.dynamic.contains_key(child) {
            return Ok(());
        }
        let (player, path) = if let Some(address) = self.graph.linked_paths.get(child) {
            (
                &*self
                    .graph
                    .namespaces
                    .get(&address.namespace)
                    .expect("source namespace")
                    .player,
                &address.path,
            )
        } else if let Some(path) = self.graph.paths.get(child) {
            (self, path)
        } else {
            return Err(error(
                "Display reference is stale or belongs to another player",
            ));
        };
        if player.authored_snapshot(project).masks.iter().any(|mask| {
            mask.sources
                .iter()
                .chain(mask.target_groups.iter().flat_map(|(_, paths)| paths))
                .any(|member| member.starts_with(path) || path.starts_with(member))
        }) {
            return Err(error(
                "Moving or reordering authored layer-mask content is not supported; keep its source-layer hierarchy",
            ));
        }
        Ok(())
    }
}
