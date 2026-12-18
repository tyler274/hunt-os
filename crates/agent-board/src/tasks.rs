//! Task DAG rules that do not touch storage.
//! The store applies these checks before it writes a dependency.

use std::collections::{BTreeMap, BTreeSet};

use crate::{BoardError, Task, TaskId, TaskStatus};

/// `Blocked` while any prerequisite is not `Done`.
/// Requesting `Blocked` after every prerequisite is `Done` becomes `Pending`.
/// `Done`, `Failed`, and `Canceled` are recorded as requested even with open prerequisites.
pub fn resolve_status(requested: TaskStatus, prerequisites: &[TaskStatus]) -> TaskStatus {
    let waiting = prerequisites
        .iter()
        .any(|status| !status.releases_dependents());
    if waiting && matches!(requested, TaskStatus::Pending | TaskStatus::InProgress) {
        TaskStatus::Blocked
    } else if !waiting && requested == TaskStatus::Blocked {
        TaskStatus::Pending
    } else {
        requested
    }
}

/// Reject a dependency list that would make `id` reachable from itself.
/// `existing` maps each task to the tasks it waits on. `id` may already be in the map.
pub fn reject_cycle(
    id: &TaskId,
    depends_on: &[TaskId],
    existing: &BTreeMap<TaskId, Vec<TaskId>>,
) -> Result<(), BoardError> {
    if depends_on.iter().any(|dep| dep == id) {
        return Err(BoardError::TaskCycle);
    }
    let mut seen = BTreeSet::new();
    let mut stack: Vec<&TaskId> = depends_on.iter().collect();
    while let Some(node) = stack.pop() {
        if node == id {
            return Err(BoardError::TaskCycle);
        }
        if !seen.insert(node) {
            continue;
        }
        if let Some(next) = existing.get(node) {
            stack.extend(next.iter());
        }
    }
    Ok(())
}

/// Tasks currently `Blocked` whose every prerequisite is now `Done`.
pub fn newly_unblocked<'a>(tasks: &'a [Task], just_finished: &TaskId) -> Vec<&'a Task> {
    let done: BTreeSet<&TaskId> = tasks
        .iter()
        .filter(|task| task.status.releases_dependents() || &task.id == just_finished)
        .map(|task| &task.id)
        .collect();
    tasks
        .iter()
        .filter(|task| {
            task.status == TaskStatus::Blocked
                && task.depends_on.iter().any(|dep| dep == just_finished)
                && task.depends_on.iter().all(|dep| done.contains(dep))
        })
        .collect()
}
