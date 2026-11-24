use std::{
    cell::RefCell,
    time::{Duration, Instant},
};

use serde_json::{Value, json};
use tracing::{Subscriber, span::Id, subscriber::DefaultGuard};
use tracing_subscriber::{Layer, Registry, layer::Context, prelude::*, registry::LookupSpan};

use super::percentiles;

const SCOPES: [&str; 7] = [
    "indexed shadow tree build",
    "indexed shadow tree refit",
    "indexed shadow tile select",
    "indexed shadow tile pack",
    "wgpu indexed shadow uploads",
    "wgpu HDR record commands",
    "wgpu viewport queue submit",
];

#[derive(Clone, Copy, Default)]
struct Sample {
    start: Option<Instant>,
    elapsed: Duration,
    calls: usize,
}

thread_local! {
    static FRAME: RefCell<[Sample; SCOPES.len()]> = const { RefCell::new([Sample {
        start: None, elapsed: Duration::ZERO, calls: 0,
    }; SCOPES.len()]) };
}

struct ScopeLayer;

impl<S: Subscriber + for<'a> LookupSpan<'a>> Layer<S> for ScopeLayer {
    fn on_new_span(&self, _: &tracing::span::Attributes<'_>, id: &Id, context: Context<'_, S>) {
        let span = context.span(id).unwrap();
        let index = SCOPES.iter().position(|name| *name == span.name()).unwrap();
        span.extensions_mut().insert(index);
    }

    fn on_enter(&self, id: &Id, context: Context<'_, S>) {
        let span = context.span(id).unwrap();
        let index = *span.extensions().get::<usize>().unwrap();
        FRAME
            .with_borrow_mut(|frame| assert!(frame[index].start.replace(Instant::now()).is_none()));
    }

    fn on_exit(&self, id: &Id, context: Context<'_, S>) {
        let end = Instant::now();
        let span = context.span(id).unwrap();
        let index = *span.extensions().get::<usize>().unwrap();
        FRAME.with_borrow_mut(|frame| {
            let sample = &mut frame[index];
            sample.elapsed += end - sample.start.take().unwrap();
            sample.calls += 1;
        });
    }
}

pub(super) fn start() -> DefaultGuard {
    FRAME.with_borrow_mut(|frame| *frame = Default::default());
    let layer = ScopeLayer.with_filter(tracing_subscriber::filter::filter_fn(|metadata| {
        metadata.target() == "zeph3d" && SCOPES.contains(&metadata.name())
    }));
    tracing::subscriber::set_default(Registry::default().with(layer))
}

#[derive(Default)]
pub(super) struct Profile {
    times: [Vec<f64>; SCOPES.len()],
    calls: [usize; SCOPES.len()],
}

impl Profile {
    pub(super) fn finish_frame(&mut self, hdr: bool, measured: bool) {
        let frame = FRAME.with_borrow_mut(std::mem::take);
        assert_eq!(frame[0].calls + frame[1].calls, usize::from(hdr));
        assert_eq!(frame[4].calls, usize::from(hdr));
        assert_eq!(frame[5].calls, usize::from(hdr));
        assert_eq!(frame[6].calls, 1);
        if measured {
            for (index, sample) in frame.into_iter().enumerate() {
                self.times[index].push(sample.elapsed.as_nanos() as f64);
                self.calls[index] += sample.calls;
            }
        }
    }

    pub(super) fn summary(mut self) -> Value {
        SCOPES
            .into_iter()
            .enumerate()
            .map(|(index, scope)| {
                (
                    scope.to_owned(),
                    json!({
                        "ns": percentiles(&mut self.times[index]),
                        "calls": self.calls[index],
                    }),
                )
            })
            .collect::<serde_json::Map<_, _>>()
            .into()
    }
}
