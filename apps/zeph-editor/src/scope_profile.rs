use std::{cell::RefCell, collections::BTreeMap, time::Instant};

use tracing::{Subscriber, span::Id, subscriber::DefaultGuard};
use tracing_subscriber::{
    Layer, filter::filter_fn, layer::Context, prelude::*, registry::LookupSpan,
};

type Sample = BTreeMap<&'static str, f64>;

thread_local! {
    static SAMPLE: RefCell<Sample> = RefCell::default();
}

struct ScopeLayer;

impl<S: Subscriber + for<'a> LookupSpan<'a>> Layer<S> for ScopeLayer {
    fn on_enter(&self, id: &Id, context: Context<'_, S>) {
        context
            .span(id)
            .unwrap()
            .extensions_mut()
            .insert(Instant::now());
    }

    fn on_exit(&self, id: &Id, context: Context<'_, S>) {
        let end = Instant::now();
        let span = context.span(id).unwrap();
        let start = span.extensions_mut().remove::<Instant>().unwrap();
        SAMPLE.with_borrow_mut(|sample| {
            *sample.entry(span.name()).or_default() += (end - start).as_secs_f64() * 1000.0;
        });
    }
}

pub(crate) fn start(scopes: &'static [&'static str]) -> DefaultGuard {
    let layer = ScopeLayer.with_filter(filter_fn(move |metadata| {
        metadata.target() == "zeph3d" && scopes.contains(&metadata.name())
    }));
    tracing::subscriber::set_default(tracing_subscriber::registry().with(layer))
}

pub(crate) fn take_sample() -> Sample {
    SAMPLE.with_borrow_mut(std::mem::take)
}
