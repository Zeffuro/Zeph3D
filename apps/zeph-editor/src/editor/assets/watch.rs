use std::{
    collections::HashSet,
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use anyhow::{Context, Result};
use eframe::egui;
use notify::{
    Config, Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher,
    event::{AccessKind, AccessMode, ModifyKind},
};

use super::{index::AREAS, jobs::project_root};

const QUIET: Duration = Duration::from_millis(100);
const MAX_WAIT: Duration = Duration::from_millis(500);
const MAX_PATHS: usize = 256;

#[derive(Clone, Default)]
pub(super) struct Changes {
    paths: HashSet<PathBuf>,
    all: bool,
    pub rearm: bool,
}

impl Changes {
    pub fn source(path: &Path) -> Self {
        let mut changes = Self::default();
        changes.add(path);
        changes
    }

    pub fn rearm_assets() -> Self {
        let mut changes = Self::source(Path::new("assets"));
        changes.rearm = true;
        changes
    }

    pub fn invalidates(&self, path: &Path) -> bool {
        self.all
            || (!self.paths.is_empty() && path.ancestors().any(|path| self.paths.contains(path)))
    }

    fn add(&mut self, path: &Path) {
        if self.all {
            return;
        }
        self.paths.insert(path.to_owned());
        if self.paths.len() > MAX_PATHS {
            self.all = true;
            self.paths.clear();
        }
    }

    pub(super) fn combine(&mut self, other: Self) {
        self.rearm |= other.rearm;
        self.all |= other.all;
        if self.all {
            self.paths.clear();
        } else {
            for path in other.paths {
                self.add(&path);
            }
        }
    }

    fn from_event(root: &Path, event: notify::Result<Event>) -> Option<Self> {
        let all = || Self {
            all: true,
            ..Default::default()
        };
        let Ok(event) = event else {
            return Some(all());
        };
        if event.need_rescan() {
            return Some(all());
        }
        if matches!(event.kind, EventKind::Access(kind)
            if kind != AccessKind::Close(AccessMode::Write))
        {
            return None;
        }
        if event.paths.is_empty() {
            return Some(all());
        }
        let mut result = Self::default();
        for path in &event.paths {
            let Ok(path) = path.strip_prefix(root) else {
                continue;
            };
            if path.as_os_str().is_empty() {
                if matches!(
                    event.kind,
                    EventKind::Remove(_) | EventKind::Modify(ModifyKind::Name(_))
                ) {
                    return Some(Self {
                        rearm: true,
                        ..all()
                    });
                }
                continue;
            }
            if !AREAS.iter().any(|(area, _)| path.starts_with(area)) {
                continue;
            }
            result.rearm |= path.components().count() == 1
                && matches!(
                    event.kind,
                    EventKind::Create(_)
                        | EventKind::Remove(_)
                        | EventKind::Modify(ModifyKind::Name(_))
                        | EventKind::Any
                );
            result.add(path);
        }
        (!result.paths.is_empty() || result.all).then_some(result)
    }
}

struct Batch {
    first: Instant,
    last: Instant,
    changes: Changes,
}

pub(super) struct Signal {
    pending: AtomicBool,
    batch: Mutex<Option<Batch>>,
    repaint: Option<egui::Context>,
}

impl Signal {
    pub fn new(repaint: Option<egui::Context>) -> Arc<Self> {
        Arc::new(Self {
            pending: AtomicBool::new(false),
            batch: Mutex::new(None),
            repaint,
        })
    }

    pub fn context(&self) -> Option<egui::Context> {
        self.repaint.clone()
    }

    pub fn queue(&self, changes: Changes) {
        let now = Instant::now();
        {
            let mut slot = self.batch.lock().expect("asset watcher batch");
            if let Some(batch) = slot.as_mut() {
                batch.last = now;
                batch.changes.combine(changes);
            } else {
                *slot = Some(Batch {
                    first: now,
                    last: now,
                    changes,
                });
            }
            self.pending.store(true, Ordering::Release);
        }
        if let Some(context) = &self.repaint {
            context.request_repaint_after(QUIET);
        }
    }

    pub fn take(&self, debounce: bool) -> Option<Changes> {
        if !self.pending.load(Ordering::Acquire) {
            return None;
        }
        let mut slot = self.batch.lock().expect("asset watcher batch");
        let batch = slot.as_ref()?;
        if debounce {
            let deadline = (batch.last + QUIET).min(batch.first + MAX_WAIT);
            let remaining = deadline.saturating_duration_since(Instant::now());
            if !remaining.is_zero() {
                drop(slot);
                if let Some(context) = &self.repaint {
                    context.request_repaint_after(remaining);
                }
                return None;
            }
        }
        self.pending.store(false, Ordering::Release);
        slot.take().map(|batch| batch.changes)
    }

    pub fn pending(&self) -> bool {
        self.pending.load(Ordering::Acquire)
    }
}

pub(super) struct Subscriptions {
    _project: RecommendedWatcher,
    cooked: Option<RecommendedWatcher>,
    cooked_paused: bool,
}

impl Subscriptions {
    pub fn pause_cooked(&mut self) {
        self.cooked = None;
        self.cooked_paused = true;
    }

    pub fn active(&self) -> bool {
        !self.cooked_paused
    }
}

fn watcher(root: PathBuf, signal: Arc<Signal>) -> Result<RecommendedWatcher> {
    Ok(RecommendedWatcher::new(
        move |event| {
            if let Some(changes) = Changes::from_event(&root, event) {
                signal.queue(changes);
            }
        },
        Config::default().with_follow_symlinks(false),
    )?)
}

pub(super) fn subscribe(root: &Path, signal: Arc<Signal>) -> Result<Subscriptions> {
    let root = project_root(root)?;
    let mut project = watcher(root.clone(), signal.clone())?;
    project
        .watch(&root, RecursiveMode::NonRecursive)
        .context("Watch project directory")?;
    let mut cooked = None;
    for (area, source) in AREAS {
        let path = root.join(area);
        let metadata = match fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == ErrorKind::NotFound => continue,
            Err(error) => {
                return Err(error).with_context(|| format!("Inspect {area}/ for watching"));
            }
        };
        if metadata.is_dir() && path.canonicalize().ok().as_ref() == Some(&path) {
            let subscription = if source {
                &mut project
            } else {
                cooked.insert(watcher(root.clone(), signal.clone())?)
            };
            subscription
                .watch(&path, RecursiveMode::Recursive)
                .with_context(|| format!("Watch {area}/"))?;
        }
    }
    Ok(Subscriptions {
        _project: project,
        cooked,
        cooked_paused: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use notify::event::{CreateKind, DataChange};

    #[test]
    fn event_scope_and_overflow_invalidate_the_correct_cached_records() {
        let root = Path::new("root");
        let data = EventKind::Modify(ModifyKind::Data(DataChange::Content));
        let outside = Event::new(data).add_path(root.join(".zeph-editor-layout.json"));
        assert!(Changes::from_event(root, Ok(outside)).is_none());
        let read = Event::new(EventKind::Access(AccessKind::Close(AccessMode::Read)))
            .add_path(root.join("source/input.png"));
        assert!(Changes::from_event(root, Ok(read)).is_none());

        let new_area =
            Event::new(EventKind::Create(CreateKind::Folder)).add_path(root.join("source"));
        let mut batch = Changes::from_event(root, Ok(new_area)).unwrap();
        assert!(batch.rearm);
        assert!(batch.invalidates(Path::new("source/nested/image.png")));
        assert!(!batch.invalidates(Path::new("assets/image.zasset")));
        for index in 0..MAX_PATHS {
            batch.add(&PathBuf::from(format!("source/{index}.png")));
        }
        assert!(batch.invalidates(Path::new("assets/image.zasset")));
        assert!(batch.paths.is_empty());
    }
}
