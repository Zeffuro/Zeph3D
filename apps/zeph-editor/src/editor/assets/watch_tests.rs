use std::{
    fs::{self, FileTimes, OpenOptions},
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};

use anyhow::Result;

use super::{AssetBrowser, tests::asset_fixture};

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
