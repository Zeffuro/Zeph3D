#![cfg(all(feature = "reload", debug_assertions))]

use std::{
    env::{self, consts},
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
    process::Command,
};
use zeph_gameplay::{Error, Gameplay, Input, Logic, MAX_STATE_BYTES};

const FIXTURES: &str = "ZEPH_GAMEPLAY_TEST_DIR";
const TEST_TEMP: &str = "ZEPH_GAMEPLAY_TEST_TEMP";
const ACTOR: u64 = 42;

#[test]
#[ignore = "requires native module fixtures in ZEPH_GAMEPLAY_TEST_DIR"]
fn native_reload() {
    let fixtures = PathBuf::from(env::var_os(FIXTURES).expect("set the native fixture directory"));
    if let Some(private_temp) = env::var_os(TEST_TEMP) {
        let private_temp = PathBuf::from(private_temp);
        assert_eq!(
            env::temp_dir().canonicalize().unwrap(),
            private_temp.canonicalize().unwrap()
        );
        exercise_reload(&fixtures, &private_temp);
        return;
    }

    let temp = tempfile::tempdir().unwrap();
    let status = Command::new(env::current_exe().unwrap())
        .args(["--ignored", "--exact", "native_reload", "--nocapture"])
        .env(FIXTURES, fixtures.canonicalize().unwrap())
        .env(TEST_TEMP, temp.path())
        .env("TMPDIR", temp.path())
        .env("TMP", temp.path())
        .env("TEMP", temp.path())
        .status()
        .unwrap();
    assert!(
        status.success(),
        "native reload subprocess failed: {status}"
    );
}

fn exercise_reload(fixtures: &Path, private_temp: &Path) {
    let fixture = |name| fixtures.join(library_name(name));
    let watched = private_temp.join(library_name("watched"));
    let mut gameplay = Gameplay::new(ACTOR).unwrap();
    let mut reference = Logic::new(1);
    let mut tick = 0;
    advance(&mut gameplay, &mut reference, &mut tick, 9);

    fs::copy(fixture("slow"), &watched).unwrap();
    let checkpoint = gameplay.snapshot().unwrap();
    unsafe { gameplay.reload_from(&watched) }.unwrap();
    assert_eq!(gameplay.snapshot().unwrap(), checkpoint);
    let mut staged = active_path(&gameplay, &watched);
    assert_eq!(staged_directories(private_temp), [stage_name(&staged)]);
    advance(&mut gameplay, &mut reference, &mut tick, 5);

    for mode in ["abi-mismatch", "restore-failure", "invalid-command"] {
        fs::copy(fixture(mode), &watched).unwrap();
        let checkpoint = gameplay.snapshot().unwrap();
        let error = unsafe { gameplay.reload_from(&watched) }.unwrap_err();
        assert!(
            matches!(
                (mode, &error),
                ("abi-mismatch", Error::Abi(_))
                    | (
                        "restore-failure",
                        Error::Module {
                            operation: "restore",
                            ..
                        }
                    )
                    | ("invalid-command", Error::BadCommand { .. })
            ),
            "{mode} produced {error}"
        );
        assert_eq!(gameplay.loaded_path(), Some(staged.as_path()), "{error}");
        assert_eq!(gameplay.snapshot().unwrap(), checkpoint, "{error}");
        assert_eq!(staged_directories(private_temp), [stage_name(&staged)]);
        advance(&mut gameplay, &mut reference, &mut tick, 5);
    }

    for cycle in 0..64 {
        let (mode, speed) = if cycle % 2 == 0 {
            ("fast", 3)
        } else {
            ("slow", 1)
        };
        fs::copy(fixture(mode), &watched).unwrap();
        let checkpoint = gameplay.snapshot().unwrap();
        unsafe { gameplay.reload_from(&watched) }.unwrap();
        assert_eq!(gameplay.snapshot().unwrap(), checkpoint);
        assert_unloaded(&staged);
        staged = active_path(&gameplay, &watched);
        assert_eq!(staged_directories(private_temp), [stage_name(&staged)]);
        reference = Logic::new(speed);
        reference.restore(&checkpoint).unwrap();
        advance(&mut gameplay, &mut reference, &mut tick, 5);
    }

    fs::remove_file(watched).unwrap();
    advance(&mut gameplay, &mut reference, &mut tick, 5);
    drop(gameplay);
    assert_unloaded(&staged);
    assert!(staged_directories(private_temp).is_empty());
}

fn advance(gameplay: &mut Gameplay, reference: &mut Logic, tick: &mut u64, ticks: u64) {
    for _ in 0..ticks {
        *tick += 1;
        let expected = reference
            .step(Input {
                tick: *tick,
                actor: ACTOR,
            })
            .unwrap();
        let [actual] = gameplay.step(*tick).unwrap() else {
            panic!("expected one command at tick {tick}");
        };
        assert_eq!(*actual, expected, "tick {tick}");
    }
    let mut buffer = [0; MAX_STATE_BYTES];
    let bytes = reference.save(&mut buffer).unwrap();
    assert_eq!(gameplay.snapshot().unwrap(), &buffer[..bytes]);
}

fn active_path(gameplay: &Gameplay, watched: &Path) -> PathBuf {
    let staged = gameplay.loaded_path().unwrap();
    assert!(staged.is_file());
    assert_ne!(staged, watched);
    staged.to_path_buf()
}

fn stage_name(staged: &Path) -> OsString {
    staged.parent().unwrap().file_name().unwrap().to_os_string()
}

fn assert_unloaded(staged: &Path) {
    assert!(!staged.parent().unwrap().exists());
    #[cfg(target_os = "linux")]
    {
        let name = stage_name(staged);
        let maps = fs::read_to_string("/proc/self/maps").unwrap();
        assert!(
            !maps.contains(name.to_str().unwrap()),
            "{staged:?} is still mapped"
        );
    }
}

fn staged_directories(private_temp: &Path) -> Vec<OsString> {
    fs::read_dir(private_temp)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .filter(|name| name.to_string_lossy().starts_with("zeph-gameplay-"))
        .collect()
}

fn library_name(mode: &str) -> String {
    format!("{}{mode}{}", consts::DLL_PREFIX, consts::DLL_SUFFIX)
}
