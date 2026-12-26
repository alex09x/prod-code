/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use super::*;
use std::net::SocketAddr;

const NODE: &str = "-00112233445566aa.json";

/// A folder with the state of a user and the user's checkouts.
struct User {
    dir: tempfile::TempDir,
    now: SystemTime,
}

impl User {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        for folder in ["state/sync", "state/checkpoints"] {
            fs::create_dir_all(dir.path().join(folder)).unwrap();
        }
        Self {
            dir,
            now: SystemTime::now(),
        }
    }

    fn state(&self) -> PathBuf {
        self.dir.path().join("state")
    }

    /// The path of a checkout that is not there.
    fn gone(&self, name: &str) -> PathBuf {
        self.dir.path().canonicalize().unwrap().join(name)
    }

    fn there(&self, name: &str) -> PathBuf {
        let root = self.gone(name);
        fs::create_dir_all(&root).unwrap();
        root
    }

    /// Writes `text` to the `file` of the state, last used `hours` ago.
    fn keep(&self, file: &str, text: &str, hours: u64) -> PathBuf {
        let path = self.state().join(file);
        fs::write(&path, text).unwrap();
        self.used(&path, hours);
        path
    }

    fn used(&self, path: &Path, hours: u64) {
        let at = self.now - Duration::from_secs(hours * 60 * 60);
        File::open(path).unwrap().set_modified(at).unwrap();
    }

    fn record(&self, root: &Path, hours: u64) -> PathBuf {
        let id = worktree_cache_id(root);
        self.keep(&format!("sync/{id}{NODE}"), "{}", hours)
    }

    /// Says where the checkout is and that its copies are called `copy`.
    fn receipt(&self, root: &Path, copy: &str, hours: u64) -> PathBuf {
        let id = worktree_cache_id(root);
        let text = serde_json::to_string(&(root, copy)).unwrap();
        self.keep(&format!("sync/{id}{}", receipt::ENDING), &text, hours)
    }

    fn checkpoints(&self, folder: &str, of: Option<&Path>, hours: u64) -> PathBuf {
        let path = self.state().join("checkpoints").join(folder);
        fs::create_dir(&path).unwrap();
        fs::write(path.join("1a-2b.json"), "{}").unwrap();
        if let Some(root) = of {
            fs::write(path.join(CHECKPOINTS_OF), serde_json::to_vec(root).unwrap()).unwrap();
        }
        self.used(&path, hours);
        path
    }

    fn places(&self) -> PlacementStore {
        PlacementStore::at(self.state().join("placement.json"))
    }

    fn place(&self, names: &[&str]) {
        let node: SocketAddr = "127.0.0.1:20000".parse().unwrap();
        names
            .iter()
            .for_each(|name| self.places().remember(name, node));
    }

    /// Looks at the state as it is, `hours` from now.
    fn look(&self, hours: u64) {
        remove_gone(
            &self.state(),
            self.now + Duration::from_secs(hours * 60 * 60),
        );
    }
}

fn plain(root: &Path) -> String {
    crate::sync::workspace_identity(root).name
}

/// The record of a checkout that is there stays for years. That of a deleted one stays for eight
/// days, because worktrees come back under the same path while the node has their copy.
#[test]
fn the_records_of_a_deleted_checkout_go_after_eight_days() {
    let user = User::new();
    let (there, gone) = (user.there("there"), user.gone("gone"));
    let mut files = Vec::new();
    for root in [&there, &gone] {
        files.push(user.record(root, 0));
        files.push(user.receipt(root, &plain(root), 0));
    }
    user.look(24 * 8 - 1);
    assert!(files.iter().all(|file| file.exists()));
    user.look(24 * 8 + 1);
    let left: Vec<_> = files.iter().map(|file| file.exists()).collect();
    assert_eq!(left, [true, true, false, false]);
    user.look(24 * 700);
    assert!(files[0].exists() && files[1].exists());
}

/// A checkout under a folder that the user may not open is not known to be gone.
#[cfg(unix)]
#[test]
fn a_checkout_that_cannot_be_looked_at_counts_as_there() {
    use std::os::unix::fs::PermissionsExt as _;
    let user = User::new();
    let folder = user.there("locked");
    let root = folder.join("checkout");
    fs::create_dir(&root).unwrap();
    let files = [
        user.record(&root, 900),
        user.receipt(&root, &plain(&root), 900),
    ];
    let allow = |mode| fs::set_permissions(&folder, fs::Permissions::from_mode(mode)).unwrap();
    allow(0o000);
    user.look(0);
    allow(0o700);
    assert!(files.iter().all(|file| file.exists()));
}

/// The last use of a checkout is that of any of its files: one node may not have been asked for
/// a long time, and the receipt of an older client is as old as the checkout.
#[test]
fn the_newest_file_says_when_a_checkout_was_used() {
    let user = User::new();
    let gone = user.gone("gone");
    let id = worktree_cache_id(&gone);
    let old = user.keep(&format!("sync/{id}-ffffffffffffffff.json"), "{}", 900);
    let files = [
        old,
        user.receipt(&gone, &plain(&gone), 900),
        user.record(&gone, 1),
    ];
    user.look(24 * 8 - 2);
    assert!(files.iter().all(|file| file.exists()));
    user.look(24 * 8);
    assert!(!files.iter().any(|file| file.exists()));
}

/// `prod-code drop --path` of a deleted worktree takes the name of its copies from the receipt.
#[test]
fn the_name_of_a_deleted_worktree_stays_for_a_month() {
    let user = User::new();
    let gone = user.gone("topic");
    let record = user.record(&gone, 0);
    let receipt = user.receipt(&gone, "shop--wt-0a1b2c3d", 0);
    user.look(24 * 29);
    assert_eq!((record.exists(), receipt.exists()), (false, true));
    user.look(24 * 31);
    assert!(!receipt.exists());
}

/// Records of older clients do not say where their checkout is, unless a command ran in it.
#[test]
fn a_record_without_a_known_checkout_stays_for_a_month() {
    let user = User::new();
    let unknown = user.record(&user.gone("unknown"), 0);
    let ran = user.gone("ran");
    let (known, damaged) = (user.record(&ran, 0), user.gone("damaged"));
    let id = worktree_cache_id(&damaged);
    let damaged = user.keep(&format!("sync/{id}{}", receipt::ENDING), "{", 0);
    user.place(&[&format!("exec:{}", ran.display())]);
    user.look(24 * 29);
    assert_eq!(
        (unknown.exists(), damaged.exists(), known.exists()),
        (true, true, false)
    );
    user.look(24 * 31);
    assert!(!unknown.exists() && !damaged.exists());
}

/// Only what is named after a checkout is looked at.
#[test]
fn other_files_beside_the_records_stay() {
    let user = User::new();
    let files = [
        "sync/notes.json",
        "sync/not-an-id-of-any-checkout.json",
        "cluster.json",
    ];
    let files = files.map(|file| user.keep(file, "{}", 0));
    user.look(24 * 400);
    assert!(files.iter().all(|file| file.exists()));
}

/// The node of a checkout is forgotten with its last file. Worktrees use the place of the main
/// checkout, so that stays as long as one of them does.
#[test]
fn the_places_of_deleted_checkouts_are_forgotten() {
    let user = User::new();
    let (there, gone) = (user.there("c#-app"), user.gone("gone"));
    let (topic, main) = (user.there("topic"), user.gone("main"));
    user.receipt(&there, &plain(&there), 900);
    user.receipt(&gone, &plain(&gone), 900);
    user.receipt(&topic, "main--wt-0a1b2c3d", 900);
    let ran = |root: &Path| format!("exec:{}", root.display());
    let stay = [
        plain(&there),
        format!("{}#python", plain(&there)),
        ran(&there),
        ran(&topic),
        plain(&main),
    ];
    let go = [
        plain(&gone),
        format!("{}#python", plain(&gone)),
        ran(&gone),
        "name-of-an-old-client".to_string(),
        String::new(),
    ];
    user.place(
        &stay
            .iter()
            .chain(&go)
            .map(String::as_str)
            .collect::<Vec<_>>(),
    );
    user.look(0);
    let mut stay = stay.to_vec();
    stay.sort();
    assert_eq!(user.places().names(), stay);
    let before = fs::read(user.state().join("placement.json")).unwrap();
    user.look(0);
    assert_eq!(
        fs::read(user.state().join("placement.json")).unwrap(),
        before
    );
}

/// Checkpoints hold the only copy of what an edit replaced, so they stay for a month. Those of
/// older clients do not say which checkout they are of. It may be there, so they stay.
#[test]
fn the_checkpoints_of_a_deleted_checkout_go_after_a_month() {
    let user = User::new();
    let (there, gone) = (user.there("there"), user.gone("gone"));
    let folders = [
        user.checkpoints("aaaa", Some(&there), 0),
        user.checkpoints("bbbb", Some(&gone), 0),
        user.checkpoints("cccc", None, 0),
    ];
    let left = || folders.each_ref().map(|folder| folder.exists());
    user.look(24 * 29);
    assert_eq!(left(), [true, true, true]);
    user.look(24 * 31);
    assert_eq!(left(), [true, false, true]);
}

/// A disk that is not attached has no folder. Its checkouts come back with it.
#[test]
fn a_checkout_on_a_detached_disk_is_not_known_to_be_gone() {
    let attached = ["/Volumes/work", "/media/me/work", "/run/media/me/work"];
    let exists = |path: &Path| {
        attached
            .iter()
            .any(|disk| Path::new(disk).starts_with(path))
    };
    for (root, detached) in [
        ("/Volumes/work/shop", false),
        ("/Volumes/other/shop", true),
        ("/media/me/work/shop", false),
        ("/media/me/other/shop", true),
        ("/run/media/me/other/a/shop", true),
        ("/home/me/shop", false),
    ] {
        assert_eq!(
            on_a_detached_disk(Path::new(root), exists),
            detached,
            "{root}"
        );
    }
    assert_eq!(is_there(Path::new("/Volumes/not-attached/shop")), None);
}

/// One look a day, by one process. A look that was cut short does not count.
#[test]
fn a_complete_look_is_enough_for_a_day() {
    let user = User::new();
    let gone = user.gone("gone");
    let state = user.state();
    let kept = || {
        user.receipt(&gone, &plain(&gone), 900);
        user.record(&gone, 900)
    };
    // A process that another test starts holds a copy of the lock until it runs its program.
    let look = |record: &Path| {
        for _ in 0..500 {
            remove_once(&state);
            if !record.exists() {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("the record of a deleted checkout stays");
    };

    let record = kept();
    let other = File::create(state.join(LOOKED)).unwrap();
    other.try_lock().unwrap();
    remove_once(&state);
    assert!(record.exists(), "another process looks");
    drop(other);
    assert!(is_due(&state), "it was cut short");
    look(&record);

    let record = kept();
    assert!(!is_due(&state));
    remove_once(&state);
    assert!(record.exists(), "looked a moment ago");
    user.used(&state.join(LOOKED), 25);
    assert!(is_due(&state));
    look(&record);
    assert!(!is_due(&state));
}
