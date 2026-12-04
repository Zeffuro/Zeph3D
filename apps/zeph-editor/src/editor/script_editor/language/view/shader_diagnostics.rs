use std::{
    sync::{Arc, mpsc},
    thread,
    time::{Duration, Instant},
};

use eframe::egui;
use zeph_rhi::project_surface::{SOURCE_LIMIT, SourceDiagnostic, validate_source};

use super::{Mark, ScriptDocument, Severity};

#[derive(Default)]
pub(in crate::editor::script_editor::language) struct ShaderDiagnostics {
    current: Option<Buffer>,
    running: Option<Job>,
}

struct Buffer {
    revision: u64,
    text: Arc<str>,
    edited_at: Option<Instant>,
    problem: Option<Problem>,
}

struct Job {
    text: Arc<str>,
    reply: mpsc::Receiver<Option<Problem>>,
}

pub(super) struct Problem {
    pub(super) message: String,
    pub(super) location: Option<(usize, usize)>,
    mark: Option<Mark>,
}

impl ShaderDiagnostics {
    pub(super) fn poll(&mut self, ctx: &egui::Context, open: &ScriptDocument, idle: Duration) {
        let now = Instant::now();
        self.observe(open.revision, &open.text, now);
        self.receive();
        let (None, Some(buffer)) = (&self.running, &mut self.current) else {
            return;
        };
        let Some(edited_at) = buffer.edited_at else {
            return;
        };
        if let Some(delay) = (edited_at + idle).checked_duration_since(now)
            && !delay.is_zero()
        {
            ctx.request_repaint_after(delay);
            return;
        }
        buffer.edited_at = None;
        let (sender, reply) = mpsc::channel();
        let text = Arc::clone(&buffer.text);
        let source = Arc::clone(&text);
        let wake = ctx.clone();
        match thread::Builder::new()
            .name("zeph-wgsl-check".into())
            .spawn(move || {
                let result = validate_source(&source)
                    .err()
                    .map(|error| Problem::new(&source, error));
                let _ = sender.send(result);
                wake.request_repaint();
            }) {
            Ok(_) => self.running = Some(Job { text, reply }),
            Err(error) => {
                buffer.problem = Some(Problem::unlocated(format!(
                    "Shader validation could not start: {error}"
                )))
            }
        }
    }

    fn observe(&mut self, revision: u64, text: &str, now: Instant) {
        if text.len() > SOURCE_LIMIT {
            self.current = None;
        } else if !self.matches(revision, text) {
            self.current = Some(Buffer {
                revision,
                text: Arc::from(text),
                edited_at: Some(now),
                problem: None,
            });
        }
    }

    fn matches(&self, revision: u64, text: &str) -> bool {
        self.current
            .as_ref()
            .is_some_and(|buffer| buffer.revision == revision && buffer.text.as_ref() == text)
    }

    fn receive(&mut self) {
        let Some(job) = &self.running else { return };
        let problem = match job.reply.try_recv() {
            Ok(problem) => problem,
            Err(mpsc::TryRecvError::Disconnected) => {
                Some(Problem::unlocated("Shader validation stopped".into()))
            }
            Err(mpsc::TryRecvError::Empty) => return,
        };
        self.finish(problem);
    }

    fn finish(&mut self, problem: Option<Problem>) {
        let job = self.running.take().expect("shader validation job");
        if let Some(buffer) = &mut self.current
            && Arc::ptr_eq(&buffer.text, &job.text)
        {
            buffer.problem = problem;
        }
    }

    #[cfg(test)]
    pub(super) fn finish_test_job(&mut self) {
        let problem = self
            .running
            .as_ref()
            .unwrap()
            .reply
            .recv_timeout(Duration::from_secs(5))
            .unwrap();
        self.finish(problem);
    }

    pub(super) fn problem(&self, revision: u64, text: &str) -> Option<&Problem> {
        let buffer = self.current.as_ref()?;
        self.matches(revision, text)
            .then_some(buffer.problem.as_ref())
            .flatten()
    }

    pub(super) fn checking(&self, revision: u64, text: &str) -> bool {
        self.matches(revision, text)
            && self.current.as_ref().is_some_and(|buffer| {
                buffer.edited_at.is_some()
                    || self
                        .running
                        .as_ref()
                        .is_some_and(|job| Arc::ptr_eq(&job.text, &buffer.text))
            })
    }

    pub(super) fn marks(&self, revision: u64, text: &str) -> &[Mark] {
        self.problem(revision, text)
            .and_then(|problem| problem.mark.as_ref())
            .map_or(&[], std::slice::from_ref)
    }
}

impl Problem {
    fn new(source: &str, error: SourceDiagnostic) -> Self {
        let mut problem = Self::unlocated(error.message);
        if let Some(bytes) = error.source_range
            && source.get(bytes.clone()).is_some()
        {
            let line = source.as_bytes()[..bytes.start]
                .iter()
                .filter(|&&b| b == b'\n')
                .count()
                + 1;
            problem.location = Some((line, bytes.start));
            if !bytes.is_empty() {
                problem.mark = Some(Mark {
                    bytes,
                    severity: Severity::Error,
                });
            }
        }
        problem
    }

    fn unlocated(message: String) -> Self {
        Self {
            message,
            location: None,
            mark: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shader_diagnostics_drop_stale_job_results_after_edits_and_tab_switches() {
        let mut state = ShaderDiagnostics::default();
        let now = Instant::now();
        state.observe(1, "old", now);
        let initial = Arc::clone(&state.current.as_ref().unwrap().text);
        let (sender, reply) = mpsc::channel();
        state.running = Some(Job {
            text: initial,
            reply,
        });
        state.observe(1, "edited", now);
        state.observe(2, "old", now);
        sender
            .send(Some(Problem::unlocated("stale".into())))
            .unwrap();
        state.receive();
        assert!(state.running.is_none());
        assert!(state.problem(2, "old").is_none());
        assert!(state.checking(2, "old"));
    }

    #[test]
    fn shader_diagnostics_bound_source_by_bytes_before_snapshotting() {
        let mut state = ShaderDiagnostics::default();
        let large = "🧪".repeat(SOURCE_LIMIT / 4 + 1);
        assert!(large.chars().count() < SOURCE_LIMIT);
        state.observe(1, &large, Instant::now());
        assert!(state.current.is_none());
    }
}
