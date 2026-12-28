//! One Lite per data directory. A second launch brings the running copy forward
//! and exits, instead of opening another set of windows on the same store.

use std::path::Path;

pub use crate::platform::InstanceLock;

/// Take the lock (None: it can't be taken, so don't stand in the way of
/// starting), or return the pid of the Lite that holds it.
pub fn acquire(data_dir: &Path) -> Result<Option<InstanceLock>, Option<i32>> {
    crate::platform::acquire_single_instance(data_dir)
}

/// Bring the Lite with `pid` forward (all its windows).
pub fn activate(pid: i32) {
    crate::platform::activate_pid(pid);
}

#[cfg(test)]
mod tests {
    use super::acquire;

    #[test]
    fn second_holder_sees_the_first_pid() {
        let dir = std::env::temp_dir().join(format!("sg-lock-{}", std::process::id()));
        let first = acquire(&dir).expect("first");
        // A second open file description / named mutex conflicts, as another process would.
        assert_eq!(acquire(&dir).err(), Some(Some(std::process::id() as i32)));
        drop(first);
        assert!(acquire(&dir).is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
