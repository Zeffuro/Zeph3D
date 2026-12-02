use std::{
    fs::{self, FileTimes, OpenOptions},
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};

use anyhow::Result;

use super::{
    AssetBrowser, Outcome,
    jobs::{Job, WorkersBusy},
    tests::asset_fixture,
    watch::{Changes, Signal},
};

fn until(browser: &mut AssetBrowser, ready: impl Fn(&AssetBrowser) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        browser.poll();
        if ready(browser) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "{}",
            serde_json::to_value(browser.inspect(0, 20)).unwrap()
        );
        thread::sleep(Duration::from_millis(10));
    }
}

fn refresh_when_worker_available(mut refresh: impl FnMut() -> Result<()>) -> Result<bool> {
    let deadline = Instant::now() + Duration::from_secs(8);
    let mut retried = false;
    loop {
        match refresh() {
            Ok(()) => return Ok(retried),
            Err(error) if error.is::<WorkersBusy>() && Instant::now() < deadline => {
                retried = true;
                thread::sleep(Duration::from_millis(10));
            }
            Err(error) => return Err(error),
        }
    }
}

#[test]
fn native_notifications_rearm_new_folders_and_replace_cached_content() -> Result<()> {
    let (_fixture, root) = asset_fixture()?;
    let mut browser = AssetBrowser::watched(root.path(), None);
    until(&mut browser, |browser| browser.scan_generation == 1);
    assert!(browser.watcher.is_some() && browser.watch_warning.is_none());

    let source = root.path().join("source");
    let relative = PathBuf::from("source/example.bin");
    let file = root.path().join(&relative);
    fs::create_dir(&source)?;
    fs::write(&file, b"old bytes")?;
    until(&mut browser, |browser| {
        browser.index.find(&relative).is_some()
    });
    let row = browser.index.find(&relative).unwrap();
    let before = browser.index.files[row].hash;
    let modified = fs::metadata(&file)?.modified()?;
    fs::write(&file, b"new bytes")?;
    OpenOptions::new()
        .write(true)
        .open(&file)?
        .set_times(FileTimes::new().set_modified(modified))?;
    until(&mut browser, |browser| {
        browser
            .index
            .find(&relative)
            .is_some_and(|row| browser.index.files[row].hash != before)
    });

    let moved = root.path().join("outside-source");
    fs::rename(&source, &moved)?;
    until(&mut browser, |browser| {
        browser.index.find(&relative).is_none()
    });
    fs::rename(&moved, &source)?;
    until(&mut browser, |browser| {
        browser.index.find(&relative).is_some()
    });
    fs::remove_file(file)?;
    until(&mut browser, |browser| {
        browser
            .index
            .find(Path::new("source/example.bin"))
            .is_none()
    });
    Ok(())
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
#[test]
fn source_notifications_survive_the_cooked_directory_exchange() -> Result<()> {
    let (_fixture, project) = asset_fixture()?;
    let root = project.path().canonicalize()?;
    let assets = root.join("assets");
    let stage = root.join(".publish/assets");
    let before = Path::new("source/nested/before.bin");
    let after = Path::new("source/nested/after.bin");
    fs::create_dir_all(root.join("source/nested"))?;
    fs::create_dir_all(&assets)?;
    fs::create_dir_all(&stage)?;
    fs::write(root.join(before), b"old")?;
    fs::write(root.join(after), b"old")?;
    fs::write(assets.join("old.txt"), b"original")?;
    fs::write(stage.join("new.txt"), b"replacement")?;

    Job::refuse_next_start();
    let mut browser = AssetBrowser::watched(&root, None);
    assert!(!browser.is_busy());
    assert!(browser.signal.as_ref().unwrap().pending());
    until(&mut browser, |browser| browser.scan_generation == 1);
    assert!(browser.watcher.is_some() && browser.watch_warning.is_none());
    assert!(matches!(browser.outcome, Outcome::Ready));
    let signal = Signal::new(None);
    browser.signal = Some(signal.clone());
    browser.watcher.as_mut().unwrap().pause_cooked();
    refresh_when_worker_available(|| browser.refresh())?;
    until(&mut browser, |browser| browser.scan_generation == 2);
    assert!(browser.watcher.as_ref().unwrap().active());

    browser.watcher.as_mut().unwrap().pause_cooked();
    let mut observed = Changes::default();
    let mut edit_source = |relative: &Path| -> Result<()> {
        let path = root.join(relative);
        let modified = fs::metadata(&path)?.modified()?;
        fs::write(&path, b"new")?;
        OpenOptions::new()
            .write(true)
            .open(&path)?
            .set_times(FileTimes::new().set_modified(modified))?;
        assert_eq!(fs::metadata(&path)?.modified()?, modified);
        let deadline = Instant::now() + Duration::from_secs(8);
        while !observed.invalidates(relative) {
            if let Some(changes) = signal.take(false) {
                observed.combine(changes);
            }
            assert!(
                Instant::now() < deadline,
                "missing source event for {relative:?}"
            );
            thread::sleep(Duration::from_millis(10));
        }
        Ok(())
    };
    edit_source(before)?;
    zeph_fs::exchange_directories(&stage, &assets, &root.join(".publish/exchange"))?;
    edit_source(after)?;
    assert_eq!(fs::read(assets.join("new.txt"))?, b"replacement");
    assert!(!observed.invalidates(Path::new("source/unrelated.bin")));

    signal.queue(observed);
    refresh_when_worker_available(|| browser.refresh_reimport_index())?;
    until(&mut browser, |browser| browser.scan_generation == 3);
    for path in [before, after] {
        let file = &browser.index.files[browser.index.find(path).unwrap()];
        assert_eq!(file.hash, Some(zeph_asset::content_hash(b"new")));
    }
    assert!(browser.watcher.as_ref().unwrap().active());
    Ok(())
}

#[test]
fn reimport_rearm_acknowledges_pending_events_only_after_a_successful_scan() -> Result<()> {
    let (_fixture, root) = asset_fixture()?;
    let mut browser = AssetBrowser::with_index(root.path(), Default::default());
    refresh_when_worker_available(|| browser.refresh())?;
    until(&mut browser, |browser| browser.scan_generation == 1);
    let signal = Signal::new(None);
    browser.signal = Some(signal.clone());
    let before = Path::new("source/before.bin");
    let during = Path::new("source/during.bin");

    signal.queue(Changes::source(before));
    let retried = refresh_when_worker_available(|| browser.refresh_reimport_index())?;
    assert!(!signal.pending());
    signal.queue(Changes::source(during));
    assert!(browser.cancel());
    until(&mut browser, |browser| !browser.is_busy());
    assert!(matches!(browser.outcome, Outcome::Cancelled));
    let events = signal.take(false).expect("cancelled invalidations");
    assert!(events.invalidates(before) && events.invalidates(during));
    assert!(!events.invalidates(Path::new("source/untouched.bin")));
    if !retried {
        assert!(!events.invalidates(Path::new("assets/untouched.zasset")));
    }

    browser.root = root.path().join("missing");
    signal.queue(Changes::source(before));
    refresh_when_worker_available(|| browser.refresh_reimport_index())?;
    until(&mut browser, |browser| !browser.is_busy());
    assert!(matches!(browser.outcome, Outcome::Failed(_)));
    assert!(
        signal
            .take(false)
            .expect("failed invalidations")
            .invalidates(before)
    );

    browser.root = root.path().to_owned();
    signal.queue(Changes::source(before));
    refresh_when_worker_available(|| browser.refresh_reimport_index())?;
    assert!(!signal.pending());
    signal.queue(Changes::source(during));
    until(&mut browser, |browser| !browser.is_busy());
    assert_eq!(browser.scan_generation, 2);
    let events = signal
        .take(false)
        .expect("notifications queued during scan");
    assert!(!events.invalidates(before) && events.invalidates(during));

    signal.queue(Changes::rearm_assets());
    refresh_when_worker_available(|| browser.refresh_reimport_index())?;
    browser.finish_reimport_scan(true, true);
    assert!(signal.take(false).expect("missed watcher rearm").rearm);
    until(&mut browser, |browser| !browser.is_busy());
    Ok(())
}
