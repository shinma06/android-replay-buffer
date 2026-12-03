//! Shared-trace replay for the S1–S3 Stateright models (X2 seam).
//!
//! A trace in `docs/specs/*-traces.json` is a list of model actions, each with the observation
//! the model projects after it. `check_model` proves every trace is an execution of the model
//! (each action is enabled, every `always` property holds at every visited state) and that the
//! recorded observations are the model's own projection, so the fixture cannot drift from the
//! model. `replay` then drives the production code through the same actions and compares its
//! observation with the model's after every step. Disabled actions are probed too: where the
//! model refuses an action, the production code must refuse it without changing state.
//!
//! `ARB_BLESS_TRACES=1` rewrites the expectations from the model instead of checking them.

use std::fmt::{Debug, Write as _};
use std::path::PathBuf;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use stateright::{Checker, Expectation, HasDiscoveries, Model};

#[derive(Debug, Deserialize, Serialize)]
pub(crate) struct Trace<A, O> {
    pub(crate) name: String,
    #[serde(default)]
    pub(crate) init: usize,
    pub(crate) steps: Vec<Step<A, O>>,
}

#[derive(Debug, Deserialize, Serialize)]
pub(crate) struct Step<A, O> {
    pub(crate) action: A,
    pub(crate) expect: Option<O>,
}

fn spec_path(file: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../docs/specs")
        .join(file)
}

fn bless() -> bool {
    std::env::var_os("ARB_BLESS_TRACES").is_some_and(|v| v == "1")
}

/// One trace per line group and one step per line keeps reviews of the fixture readable.
fn write_traces<A: Serialize, O: Serialize>(file: &str, traces: &[Trace<A, O>]) {
    let mut out = String::from("[\n");
    for (t, trace) in traces.iter().enumerate() {
        let name = serde_json::to_string(&trace.name).expect("name");
        let _ = writeln!(
            out,
            "  {{\"name\": {name}, \"init\": {}, \"steps\": [",
            trace.init
        );
        for (i, step) in trace.steps.iter().enumerate() {
            let line = serde_json::to_string(step).expect("step");
            let comma = if i + 1 == trace.steps.len() { "" } else { "," };
            let _ = writeln!(out, "    {line}{comma}");
        }
        let comma = if t + 1 == traces.len() { "" } else { "," };
        let _ = writeln!(out, "  ]}}{comma}");
    }
    out.push_str("]\n");
    std::fs::write(spec_path(file), out).expect("bless traces");
}

/// Loads `file` and checks it against `model` (or rewrites its expectations when blessing).
pub(crate) fn check_model<M, O>(
    file: &str,
    model: &M,
    project: fn(&M::State) -> O,
) -> Vec<Trace<M::Action, O>>
where
    M: Model,
    M::Action: Clone + DeserializeOwned + Serialize + PartialEq + Debug,
    M::State: Debug,
    O: DeserializeOwned + Serialize + PartialEq + Debug,
{
    let text = std::fs::read_to_string(spec_path(file)).expect("trace fixture");
    let mut traces: Vec<Trace<M::Action, O>> = serde_json::from_str(&text).expect("trace JSON");
    assert!(!traces.is_empty(), "{file} has no traces");
    let blessing = bless();
    for trace in &mut traces {
        let mut state = model
            .init_states()
            .into_iter()
            .nth(trace.init)
            .unwrap_or_else(|| panic!("{}: no init state {}", trace.name, trace.init));
        for (i, step) in trace.steps.iter_mut().enumerate() {
            let mut enabled = Vec::new();
            model.actions(&state, &mut enabled);
            let next = enabled
                .contains(&step.action)
                .then(|| model.next_state(&state, step.action.clone()))
                .flatten()
                .unwrap_or_else(|| {
                    panic!(
                        "{} step {i}: {:?} is not enabled in {state:?}",
                        trace.name, step.action
                    )
                });
            for p in model.properties() {
                if p.expectation == Expectation::Always {
                    assert!(
                        (p.condition)(model, &next),
                        "{} step {i}: `{}` violated in {next:?}",
                        trace.name,
                        p.name
                    );
                }
            }
            let observed = project(&next);
            if blessing {
                step.expect = Some(observed);
            } else {
                assert_eq!(
                    step.expect.as_ref(),
                    Some(&observed),
                    "{} step {i} ({:?}): fixture differs from the model; rerun with ARB_BLESS_TRACES=1",
                    trace.name,
                    step.action
                );
            }
            state = next;
        }
    }
    if blessing {
        write_traces(file, &traces);
    }
    traces
}

/// The production side of a replay.
pub(crate) trait Production<A, O> {
    /// Performs `action` on the production code; an error is a refusal.
    fn apply(&mut self, action: &A) -> Result<(), String>;
    /// Reads the production state through its public API.
    fn observe(&mut self) -> Result<O, String>;
    /// Actions whose refusal is checked whenever the model disables them.
    fn probes(&self) -> Vec<A> {
        Vec::new()
    }
    /// Attempts a model-disabled `action`; `Ok(true)` means production refused it.
    fn refuses(&mut self, _action: &A) -> Result<bool, String> {
        Ok(true)
    }
}

/// Replays every trace on a fresh production instance from `make` and returns the step count.
///
/// # Errors
///
/// The first divergence, naming the trace, step and action.
pub(crate) fn replay<M, O, P>(
    model: &M,
    traces: &[Trace<M::Action, O>],
    make: impl Fn(&Trace<M::Action, O>) -> P,
) -> Result<usize, String>
where
    M: Model,
    M::Action: Clone + PartialEq + Debug,
    O: PartialEq + Debug,
    P: Production<M::Action, O>,
{
    let mut steps = 0;
    for trace in traces {
        let mut prod = make(trace);
        let mut state = model
            .init_states()
            .into_iter()
            .nth(trace.init)
            .expect("init");
        for (i, step) in trace.steps.iter().enumerate() {
            let at = |what: &str| format!("{} step {i} ({:?}): {what}", trace.name, step.action);
            for probe in prod.probes() {
                if model.next_state(&state, probe.clone()).is_none() {
                    let before = prod.observe().map_err(|e| at(&e))?;
                    if !prod.refuses(&probe).map_err(|e| at(&e))? {
                        return Err(at(&format!("production accepted disabled {probe:?}")));
                    }
                    let after = prod.observe().map_err(|e| at(&e))?;
                    if after != before {
                        return Err(at(&format!(
                            "refused {probe:?} changed {before:?} into {after:?}"
                        )));
                    }
                }
            }
            prod.apply(&step.action).map_err(|e| at(&e))?;
            let observed = prod.observe().map_err(|e| at(&e))?;
            let expected = step.expect.as_ref().expect("checked fixture");
            if &observed != expected {
                return Err(at(&format!("expected {expected:?}, got {observed:?}")));
            }
            state = model
                .next_state(&state, step.action.clone())
                .expect("checked trace");
            steps += 1;
        }
    }
    Ok(steps)
}

/// Fail-first check of the replay itself: the clean production replays every trace, and the
/// drifted one is rejected by a divergence the replay reports (an observation that differs
/// from the model, or a refusal the production did not make), not by a harness error.
pub(crate) fn assert_drift_rejected<M, O, P>(
    model: &M,
    traces: &[Trace<M::Action, O>],
    clean: impl Fn(&Trace<M::Action, O>) -> P,
    drifted: impl Fn(&Trace<M::Action, O>) -> P,
) -> String
where
    M: Model,
    M::Action: Clone + PartialEq + Debug,
    O: PartialEq + Debug,
    P: Production<M::Action, O>,
{
    replay(model, traces, clean).unwrap_or_else(|e| panic!("clean replay: {e}"));
    let failure = replay(model, traces, drifted).expect_err("the replay must reject the drift");
    assert!(
        failure.contains(": expected ")
            || failure.contains("accepted disabled")
            || failure.contains("changed "),
        "the drift must surface as a divergence, got: {failure}"
    );
    failure
}

/// Asserts that `model` (a negative control) breaks `property` and returns the shortest
/// counterexample the checker found.
pub(crate) fn counterexample<M>(model: M, property: &'static str) -> Vec<M::Action>
where
    M: Model + Send + Sync + 'static,
    M::State: Clone + Debug + std::hash::Hash + Eq + Send + Sync,
    M::Action: Clone + Debug + std::hash::Hash + Eq + Send + Sync,
{
    let checker = model
        .checker()
        .finish_when(HasDiscoveries::AnyFailures)
        .spawn_bfs()
        .join();
    let discovery = checker.assert_any_discovery(property);
    let broken = checker
        .model()
        .properties()
        .into_iter()
        .find(|p| p.name == property)
        .expect("mutated property");
    assert!(
        !(broken.condition)(checker.model(), discovery.last_state()),
        "the reported path must violate {property}"
    );
    let path = discovery.into_actions();
    assert!(!path.is_empty(), "expected a reachable faulty transition");
    path
}
