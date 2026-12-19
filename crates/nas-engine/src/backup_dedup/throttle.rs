//! Control adaptativo de presión de memoria/E/S durante la deduplicación.

use std::time::{Duration, Instant};

use nas_core::{MemoryPressure, ResourceBudget, SystemResources};

pub(super) const THROTTLE_CHECK_OPS: usize = 512;
pub(super) const THROTTLE_CHECK_INTERVAL: Duration = Duration::from_millis(250);
pub(super) const THROTTLE_SHA_CHUNK_OPS: usize = 256;
pub(super) const THROTTLE_PAUSE_OVERLOADED: Duration = Duration::from_millis(25);
pub(super) const THROTTLE_PAUSE_CRITICAL: Duration = Duration::from_millis(50);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PressureAction {
    Continue,
    PauseOverloaded,
    PauseCritical,
}

pub(super) struct DedupThrottle<F>
where
    F: FnMut() -> (MemoryPressure, bool),
{
    ops_since_check: usize,
    last_check: Instant,
    check_every_ops: usize,
    check_interval: Duration,
    probe: F,
}

impl<F> DedupThrottle<F>
where
    F: FnMut() -> (MemoryPressure, bool),
{
    pub(super) fn new(check_every_ops: usize, check_interval: Duration, probe: F) -> Self {
        Self {
            ops_since_check: 0,
            last_check: Instant::now(),
            check_every_ops: check_every_ops.max(1),
            check_interval,
            probe,
        }
    }

    pub(super) fn tick_with_sleep(
        &mut self,
        units: usize,
        sleep_fn: impl FnOnce(Duration),
    ) -> PressureAction {
        self.ops_since_check = self.ops_since_check.saturating_add(units);
        if self.ops_since_check < self.check_every_ops
            && self.last_check.elapsed() < self.check_interval
        {
            return PressureAction::Continue;
        }
        self.ops_since_check = 0;
        self.last_check = Instant::now();

        let (pressure, overloaded) = (self.probe)();
        if pressure == MemoryPressure::Critical {
            sleep_fn(THROTTLE_PAUSE_CRITICAL);
            PressureAction::PauseCritical
        } else if overloaded {
            sleep_fn(THROTTLE_PAUSE_OVERLOADED);
            PressureAction::PauseOverloaded
        } else {
            PressureAction::Continue
        }
    }

    pub(super) fn tick(&mut self, units: usize) -> PressureAction {
        self.tick_with_sleep(units, std::thread::sleep)
    }
}

pub(super) fn pressure_probe_from_resources(res: &SystemResources) -> (MemoryPressure, bool) {
    let effective_pressure =
        if res.memory_pressure == MemoryPressure::Critical || res.is_io_critical() {
            MemoryPressure::Critical
        } else {
            res.memory_pressure
        };
    let overloaded = effective_pressure == MemoryPressure::Critical
        || res.load_ratio >= 1.2
        || res.is_io_pressured();
    (effective_pressure, overloaded)
}

pub(super) fn live_pressure_probe() -> (MemoryPressure, bool) {
    let budget = ResourceBudget::detect();
    pressure_probe_from_resources(&budget.resources)
}
