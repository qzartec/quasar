use troy_model::NodeId;
use troy_platform::SystemPathsPolicy;
use troy_state::AppState;

pub(crate) fn available(
    state: &AppState,
    id: NodeId,
    policy: Option<&dyn SystemPathsPolicy>,
) -> bool {
    let Some(tree) = &state.tree else {
        return false;
    };
    if state.collector.is_countdown_active() || id == NodeId::ROOT {
        return false;
    }
    if state.collector.is_blocked_by_in_flight(tree, id) {
        return false;
    }
    if let Some(owner) = state.collector.covering_node(tree, id) {
        return owner == id;
    }
    tree.node(id).is_some_and(|node| {
        let flags = node.flags;
        !(flags.is_hidden_space()
            || flags.is_removed()
            || flags.is_protected()
            || flags.is_hardlink_secondary())
            && policy.is_none_or(|p| p.check(&tree.full_path(id)).is_ok())
    })
}

pub(crate) fn range(
    ordered: &[NodeId],
    state: &AppState,
    target: NodeId,
    policy: Option<&dyn SystemPathsPolicy>,
) -> (NodeId, Vec<NodeId>) {
    let Some(end) = ordered.iter().position(|&id| id == target) else {
        return (target, Vec::new());
    };
    let start = ordered
        .iter()
        .position(|&id| Some(id) == state.selected_node)
        .unwrap_or(end);
    let ids = ordered[start.min(end)..=start.max(end)]
        .iter()
        .copied()
        .filter(|&id| available(state, id, policy))
        .collect();
    (ordered[start], ids)
}

pub(crate) fn modified(ui: &egui::Ui) -> bool {
    ui.input(|i| i.modifiers.shift || i.modifiers.ctrl || i.modifiers.command)
}

#[cfg(test)]
mod tests {
    use super::*;
    use troy_model::{MotionPreset, NodeFlags, ScanTree, SourceKind};
    use troy_platform::MockSystemPathsPolicy;

    #[test]
    fn selection_availability_blocks_in_flight_ancestors_and_protected() {
        let mut state = AppState::new(MotionPreset::Reduced);
        assert!(!available(&state, NodeId::ROOT, None));

        let mut tree = ScanTree::new(r"C:\Root", SourceKind::Folder);
        let dir = tree
            .add_child(NodeId::ROOT, "Parent", NodeFlags::DIR, 0, 0)
            .unwrap();
        let child = tree
            .add_child(dir, "child.bin", NodeFlags::FILE, 500, 500)
            .unwrap();
        let sibling = tree
            .add_child(NodeId::ROOT, "other.bin", NodeFlags::FILE, 200, 200)
            .unwrap();
        let hidden = tree
            .add_child(NodeId::ROOT, "Hidden", NodeFlags::HIDDEN_SPACE, 100, 100)
            .unwrap();
        tree.recompute_aggregates();
        state.complete_scan_with_tree(1, tree);

        let policy = MockSystemPathsPolicy::new(vec![r"C:\Root\other.bin".into()]);
        assert!(!available(&state, NodeId::ROOT, None));
        assert!(available(&state, dir, Some(&policy)));
        assert!(!available(&state, sibling, Some(&policy)));
        assert!(!available(&state, hidden, None));

        state
            .collector
            .stage(state.tree.as_ref().unwrap(), child, &policy)
            .unwrap();
        state
            .collector
            .lock_entries_for_task_in_tree(9, state.tree.as_ref().unwrap());
        assert!(!available(&state, child, None));
        assert!(!available(&state, dir, None));

        let ordered = vec![dir, child, sibling];
        state.selected_node = Some(dir);
        let (anchor, ids) = range(&ordered, &state, sibling, None);
        assert_eq!(anchor, dir);
        assert_eq!(ids, vec![sibling]);
        let (miss_anchor, miss_ids) = range(&ordered, &state, NodeId(999), None);
        assert_eq!(miss_anchor, NodeId(999));
        assert!(miss_ids.is_empty());
    }
}
