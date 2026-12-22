//! Lock files that show which analysis runs are going, so that runs cut off by closing the app
//! can be told from live ones, also those in another window.

use std::error::Error;
use std::fs::{File, OpenOptions};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::Duration;

use juttusihti_core::SessionStatus;
use juttusihti_core::store::Store;

/// Why a recovered run stopped.
const APP_CLOSED: &str = "The app was closed during this run.";

/// How often to try again when a lock file is just being removed.
const TRIES: u32 = 20;

/// Held for as long as a run goes on. The system releases it if the app dies.
///
/// Whoever opened the file before it was removed must not hold a lock on it that nobody
/// else can see. On Linux the file is removed while still locked, and [`hold`] checks after
/// locking that the path still names the file. On Windows a file that anyone has open cannot
/// be removed (see [`open`]), so it is released first and removed only if nobody waits for it.
#[derive(Debug)]
pub struct RunLock {
    /// `None` only while dropping.
    file: Option<File>,
    path: PathBuf,
}

impl Drop for RunLock {
    fn drop(&mut self) {
        if cfg!(windows) {
            self.file = None;
        }
        if let Err(e) = remove(&self.path) {
            tracing::warn!(error = %e, path = %self.path.display(), "could not remove the lock file of a run");
        }
    }
}

/// Whether Windows refused because another has the file open (ERROR_SHARING_VIOLATION).
fn in_use(e: &std::io::Error) -> bool {
    cfg!(windows) && e.raw_os_error() == Some(32)
}

/// Whether Windows may have refused because another is just removing the file. A lack of
/// permission looks the same, but does not pass.
fn being_removed(e: &std::io::Error) -> bool {
    cfg!(windows) && e.kind() == ErrorKind::PermissionDenied
}

/// Removes a lock file, unless it is gone or another has opened it: then it is theirs to
/// remove. A file left behind does no harm.
fn remove(path: &Path) -> std::io::Result<()> {
    let mut tries = 1;
    loop {
        match std::fs::remove_file(path) {
            Err(e) if e.kind() == ErrorKind::NotFound || in_use(&e) => return Ok(()),
            Err(e) if being_removed(&e) && tries < TRIES => {
                tries += 1;
                std::thread::sleep(Duration::from_millis(1));
            }
            result => return result,
        }
    }
}

/// Opens a lock file, making it if needed. On Windows it cannot be removed while open.
fn open(path: &Path) -> std::io::Result<File> {
    let mut options = OpenOptions::new();
    options.create(true).truncate(false).write(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_SHARE_READ | FILE_SHARE_WRITE, without FILE_SHARE_DELETE.
        options.share_mode(1 | 2);
    }
    options.open(path)
}

/// Whether the path still names the open file, not nothing or a newer file.
#[cfg(unix)]
fn is_named(file: &File, path: &Path) -> std::io::Result<bool> {
    use std::os::unix::fs::MetadataExt;
    let open = file.metadata()?;
    match std::fs::metadata(path) {
        Ok(named) => Ok((named.dev(), named.ino()) == (open.dev(), open.ino())),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

/// Always: an open lock file cannot be removed.
#[cfg(windows)]
fn is_named(_: &File, _: &Path) -> std::io::Result<bool> {
    Ok(true)
}

/// `<database file name>.run-<id>.lock`, beside the database.
fn lock_path(db_path: &Path, session: i64) -> PathBuf {
    let mut name = db_path.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".run-{session}.lock"));
    db_path.with_file_name(name)
}

/// Takes the lock of a session's run. The error is `WouldBlock` when it is held elsewhere.
/// `Ok(None)` for an in-memory database, whose path is missing or empty.
pub fn hold(db_path: Option<&Path>, session: i64) -> std::io::Result<Option<RunLock>> {
    let Some(db_path) = db_path.filter(|p| !p.as_os_str().is_empty()) else { return Ok(None) };
    let path = lock_path(db_path, session);
    let mut why = ErrorKind::WouldBlock.into();
    for _ in 0..TRIES {
        match open(&path) {
            Ok(file) => {
                file.try_lock()?;
                if is_named(&file, &path)? {
                    return Ok(Some(RunLock { file: Some(file), path }));
                }
            }
            Err(e) if in_use(&e) || being_removed(&e) => {
                why = e;
                std::thread::sleep(Duration::from_millis(1));
            }
            Err(e) => return Err(e),
        }
    }
    Err(why)
}

/// Marks runs whose lock nobody holds as paused; returns how many. A run that cannot be
/// recovered is logged and left as it is.
pub fn recover(store: &Store, db_path: &Path) -> juttusihti_core::Result<usize> {
    let mut paused = 0;
    for session in store.running_sessions()? {
        match recover_one(store, db_path, session) {
            Ok(true) => paused += 1,
            Ok(false) => {}
            Err(e) => tracing::warn!(session, error = %e, "could not check whether a run was cut off"),
        }
    }
    Ok(paused)
}

/// Whether the run had been cut off and is now paused.
fn recover_one(store: &Store, db_path: &Path, session: i64) -> Result<bool, Box<dyn Error>> {
    let _lock = match hold(Some(db_path), session) {
        Ok(lock) => lock,
        Err(e) if e.kind() == ErrorKind::WouldBlock => return Ok(false),
        Err(e) => return Err(e.into()),
    };
    // The run may have ended in another window before its lock was taken here.
    if store.session(session)?.status != SessionStatus::Running {
        return Ok(false);
    }
    store.set_session_status(session, SessionStatus::Paused, Some(APP_CLOSED))?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};

    use super::*;

    /// A database file with `count` sessions left in "running".
    fn running(count: usize) -> (tempfile::TempDir, PathBuf, Store, Vec<i64>) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("juttusihti.db");
        let mut store = Store::open(&path).unwrap();
        let ids = (0..count)
            .map(|_| {
                let id = store.create_session(&serde_json::json!({}), &[]).unwrap();
                store.set_session_estimate(id, &serde_json::json!({})).unwrap();
                store.set_session_status(id, SessionStatus::AwaitingApproval, None).unwrap();
                store.set_session_status(id, SessionStatus::Running, None).unwrap();
                id
            })
            .collect();
        (dir, path, store, ids)
    }

    #[test]
    fn a_run_nobody_holds_is_paused_and_can_resume() {
        let (dir, path, store, ids) = running(2);
        // The first left its lock file behind, the second has none.
        std::fs::write(dir.path().join(format!("juttusihti.db.run-{}.lock", ids[0])), "").unwrap();
        assert_eq!(recover(&store, &path).unwrap(), 2);
        for id in ids {
            let s = store.session(id).unwrap();
            assert_eq!(s.status, SessionStatus::Paused);
            assert_eq!(s.error.as_deref(), Some("The app was closed during this run."));
            assert!(s.status.can_become(SessionStatus::Running));
            assert!(!lock_path(&path, id).exists());
        }
        assert_eq!(recover(&store, &path).unwrap(), 0);
    }

    #[test]
    fn a_live_run_is_left_alone() {
        let (_dir, path, store, ids) = running(1);
        let lock = hold(Some(&path), ids[0]).unwrap().unwrap();
        assert_eq!(recover(&store, &path).unwrap(), 0);
        assert_eq!(store.session(ids[0]).unwrap().status, SessionStatus::Running);
        assert_eq!(hold(Some(&path), ids[0]).err().unwrap().kind(), ErrorKind::WouldBlock);
        drop(lock);
        assert_eq!(recover(&store, &path).unwrap(), 1);
    }

    #[test]
    fn a_run_that_ended_meanwhile_keeps_its_status() {
        let (_dir, path, store, ids) = running(1);
        store.set_session_status(ids[0], SessionStatus::Completed, None).unwrap();
        assert!(!recover_one(&store, &path, ids[0]).unwrap());
        assert_eq!(store.session(ids[0]).unwrap().status, SessionStatus::Completed);
    }

    #[test]
    fn a_run_that_cannot_be_recovered_does_not_stop_the_others() {
        let (_dir, path, store, ids) = running(3);
        // Its lock cannot be made, so whether it is live is unknown.
        std::fs::create_dir(lock_path(&path, ids[0])).unwrap();
        store
            .conn()
            .execute_batch(&format!("UPDATE analysis_sessions SET config_json = '?' WHERE id = {}", ids[1]))
            .unwrap();
        assert_eq!(recover(&store, &path).unwrap(), 1);
        assert_eq!(store.running_sessions().unwrap(), ids[..2]);
    }

    #[test]
    fn the_lock_file_is_gone_after_the_run() {
        let (_dir, path, _store, ids) = running(1);
        let lock = hold(Some(&path), ids[0]).unwrap();
        assert!(lock_path(&path, ids[0]).exists());
        drop(lock);
        assert!(!lock_path(&path, ids[0]).exists());
    }

    #[test]
    fn a_run_has_one_holder_while_others_come_and_go() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("juttusihti.db");
        let held = AtomicBool::new(false);
        std::thread::scope(|s| {
            for _ in 0..4 {
                s.spawn(|| {
                    for _ in 0..500 {
                        match hold(Some(&path), 1) {
                            Ok(lock) => {
                                assert!(!held.swap(true, Ordering::SeqCst), "two hold the lock at once");
                                std::thread::yield_now();
                                held.store(false, Ordering::SeqCst);
                                drop(lock);
                            }
                            Err(e) if e.kind() == ErrorKind::WouldBlock => std::thread::yield_now(),
                            Err(e) => panic!("the lock cannot be made: {e}"),
                        }
                    }
                });
            }
        });
        drop(hold(Some(&path), 1).unwrap());
        assert!(!lock_path(&path, 1).exists());
    }

    #[test]
    fn removing_a_file_that_others_remove_too_is_no_failure() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("lock");
        std::thread::scope(|s| {
            for _ in 0..4 {
                s.spawn(|| {
                    for _ in 0..500 {
                        // It cannot always be opened while another removes it.
                        drop(open(&path));
                        remove(&path).unwrap();
                    }
                });
            }
        });
    }

    #[test]
    fn an_in_memory_database_needs_no_lock() {
        assert!(hold(None, 1).unwrap().is_none());
        let store = Store::open_in_memory().unwrap();
        assert!(hold(store.conn().path().map(Path::new), 1).unwrap().is_none());
    }
}
