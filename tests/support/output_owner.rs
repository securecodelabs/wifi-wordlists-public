use std::{
    fs,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

pub fn hold_in_child() {
    let Some(root) = std::env::var_os("WIFI_TEST_OUTPUT_OWNER") else {
        return;
    };
    let root = PathBuf::from(root);
    let first = root.join("words.txt");
    let second = root.join("manifest.json");
    let _locks =
        crate::output_lock::OutputLocks::acquire([first.as_path(), second.as_path()]).unwrap();
    fs::write(root.join("owner-ready"), b"ready").unwrap();
    // The parent kills this process to check that process death releases ownership.
    thread::sleep(Duration::from_secs(30));
}

pub struct Owner(Child);

impl Owner {
    pub fn start(root: &Path) -> Self {
        let child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "lock_owner_process", "--nocapture"])
            .env("WIFI_TEST_OUTPUT_OWNER", root)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut owner = Self(child);
        let deadline = Instant::now() + Duration::from_secs(10);
        while !root.join("owner-ready").exists() {
            assert!(
                owner.0.try_wait().unwrap().is_none(),
                "Lock owner exited early"
            );
            assert!(Instant::now() < deadline, "Lock owner did not become ready");
            thread::sleep(Duration::from_millis(10));
        }
        owner
    }
}

impl Drop for Owner {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

pub fn partial_failure_releases_ownership() {
    let root = tempfile::tempdir().unwrap();
    let _owner = Owner::start(root.path());
    let free = root.path().join("aaa.txt");
    let busy = root.path().join("manifest.json");
    assert!(crate::output_lock::OutputLocks::acquire([free.as_path(), busy.as_path()]).is_err());
    let _retry = crate::output_lock::OutputLocks::acquire([free.as_path()]).unwrap();
    assert!(!free.exists());
}

pub fn reserved_namespace_cannot_be_an_output() {
    let root = tempfile::tempdir().unwrap();
    let first = root.path().join("words.txt");
    let _locks = crate::output_lock::OutputLocks::acquire([first.as_path()]).unwrap();
    let reserved = root.path().join(".wifi-output-locks/words.txt");
    assert!(crate::output_lock::OutputLocks::acquire([reserved.as_path()]).is_err());
    assert_eq!(fs::metadata(reserved).unwrap().len(), 0);
}
