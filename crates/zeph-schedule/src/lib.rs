#![forbid(unsafe_code)]

mod access;
mod clock;
mod context;

use std::fmt;
use std::num::{NonZeroU32, NonZeroUsize};
use std::time::Duration;

use rayon::prelude::*;
use zeph_ecs::{SharedAccess, World};

pub use access::{Access, AccessKind, AccessMode};
pub use clock::{FIXED_HZ, FrameTiming, SystemTime};
pub use context::{ComponentAccess, ResourceAccess, Resources, SystemContext, SystemError};

use clock::FixedClock;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(usize)]
pub enum Phase {
    FixedUpdate,
    FrameUpdate,
    Extract,
    RenderPrepare,
    RenderExecute,
}

impl Phase {
    const FRAME_PHASES: [Self; 4] = [
        Self::FrameUpdate,
        Self::Extract,
        Self::RenderPrepare,
        Self::RenderExecute,
    ];
}

#[derive(Debug)]
pub struct WorkerPoolError(rayon::ThreadPoolBuildError);

impl fmt::Display for WorkerPoolError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "cannot start scheduler workers: {}", self.0)
    }
}

impl std::error::Error for WorkerPoolError {}

#[derive(Debug)]
pub enum ScheduleError {
    Interrupted,
    System {
        phase: Phase,
        name: Box<str>,
        cause: SystemError,
    },
}

impl fmt::Display for ScheduleError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Interrupted => write!(formatter, "a previous frame stopped partway through"),
            Self::System { phase, name, cause } => write!(formatter, "{phase:?}/{name}: {cause}"),
        }
    }
}

impl std::error::Error for ScheduleError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Interrupted => None,
            Self::System { cause, .. } => Some(cause),
        }
    }
}

type RunSystem = dyn Fn(&mut SystemContext<'_>) -> Result<(), SystemError> + Send + Sync;

struct System {
    name: Box<str>,
    access: Access,
    run: Box<RunSystem>,
}

pub struct Schedule {
    clock: FixedClock,
    plans: [Vec<Vec<System>>; 5],
    pool: Option<rayon::ThreadPool>,
    interrupted: bool,
}

impl Default for Schedule {
    fn default() -> Self {
        Self::new()
    }
}

impl Schedule {
    pub fn new() -> Self {
        Self {
            clock: FixedClock::default(),
            plans: std::array::from_fn(|_| Vec::new()),
            pool: None,
            interrupted: false,
        }
    }

    pub fn parallel(worker_threads: NonZeroUsize) -> Result<Self, WorkerPoolError> {
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(worker_threads.get())
            .build()
            .map_err(WorkerPoolError)?;
        Ok(Self {
            pool: Some(pool),
            ..Self::new()
        })
    }

    pub fn set_max_fixed_steps(&mut self, max_steps: NonZeroU32) {
        self.clock.max_steps = max_steps;
    }

    pub fn system_count(&self, phase: Phase) -> usize {
        self.plans[phase as usize].iter().map(Vec::len).sum()
    }

    pub fn add_system(
        &mut self,
        phase: Phase,
        name: impl Into<Box<str>>,
        access: Access,
        run: impl Fn(&mut SystemContext<'_>) -> Result<(), SystemError> + Send + Sync + 'static,
    ) {
        let batches = &mut self.plans[phase as usize];
        // Every conflicting pair keeps registration order, including chains across batches.
        let index = batches
            .iter()
            .rposition(|batch| batch.iter().any(|system| system.access.conflicts(&access)))
            .map_or(0, |batch| batch + 1);
        if index == batches.len() {
            batches.push(Vec::new());
        }
        batches[index].push(System {
            name: name.into(),
            access,
            run: Box::new(run),
        });
    }

    /// Catch-up work beyond the step budget remains available to future frames.
    /// An error or panic interrupts the schedule because completed work may have changed the world.
    pub fn advance(
        &mut self,
        elapsed: Duration,
        world: &mut World,
        resources: &mut Resources,
    ) -> Result<FrameTiming, ScheduleError> {
        self.advance_with_fixed_commit(elapsed, world, resources, |_, _, _| Ok(()))
    }

    /// Apply structural changes after each completed fixed update, before the next tick or extraction.
    pub fn advance_with_fixed_commit(
        &mut self,
        elapsed: Duration,
        world: &mut World,
        resources: &mut Resources,
        mut commit: impl FnMut(&mut World, &mut Resources, SystemTime) -> Result<(), SystemError>,
    ) -> Result<FrameTiming, ScheduleError> {
        zeph_profile::scope!("ECS schedule advance");
        if self.interrupted {
            return Err(ScheduleError::Interrupted);
        }
        self.interrupted = true;
        let fixed_steps = self.clock.accumulate(elapsed);
        for _ in 0..fixed_steps {
            zeph_profile::scope!("ECS fixed update");
            let time = self.clock.step();
            self.run_phase(
                Phase::FixedUpdate,
                &world.shared_access(),
                &resources.share(),
                time,
            )?;
            commit(world, resources, time).map_err(|cause| ScheduleError::System {
                phase: Phase::FixedUpdate,
                name: "fixed commit".into(),
                cause,
            })?;
        }
        let frame = self.clock.frame_timing(fixed_steps, elapsed);
        let world = world.shared_access();
        let resources = resources.share();
        for phase in Phase::FRAME_PHASES {
            self.run_phase(phase, &world, &resources, frame.time)?;
        }
        self.interrupted = false;
        Ok(frame)
    }

    fn run_phase(
        &self,
        phase: Phase,
        world: &SharedAccess<'_>,
        resources: &context::SharedResources<'_>,
        time: SystemTime,
    ) -> Result<(), ScheduleError> {
        for batch in &self.plans[phase as usize] {
            let run = |system: &System| {
                let mut context = SystemContext::new(world, resources, &system.access, time);
                (system.run)(&mut context)
            };
            let failed = match &self.pool {
                Some(pool) if batch.len() > 1 => pool.install(|| {
                    batch
                        .par_iter()
                        .enumerate()
                        .filter_map(|(index, system)| run(system).err().map(|error| (index, error)))
                        .min_by_key(|(index, _)| *index)
                }),
                _ => {
                    let mut first = None;
                    for (index, system) in batch.iter().enumerate() {
                        if let Err(error) = run(system) {
                            first.get_or_insert((index, error));
                        }
                    }
                    first
                }
            };
            if let Some((index, cause)) = failed {
                return Err(ScheduleError::System {
                    phase,
                    name: batch[index].name.clone(),
                    cause,
                });
            }
        }
        Ok(())
    }
}
