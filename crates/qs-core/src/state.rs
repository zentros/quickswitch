//! The life of one game session as an explicit state machine (no I/O).
//!
//! A session is only ever *requested* to suspend or resume. The request becomes a [`Ticket`];
//! the worker that does the slow part (freezing the cgroup, waiting for the kernel to confirm)
//! reports back with that ticket. Results carrying an old ticket are ignored, so a worker that
//! finishes after the session moved on (the game exited, a newer request won) can't overwrite
//! the truth.
//!
//! Requests are idempotent: asking to suspend a session that is suspended or suspending is
//! answered [`Decision::Already`] and starts nothing. A request that conflicts with a transition
//! in flight is answered [`Decision::Busy`] and dropped, never queued: one button press is one
//! operation, and presses made while something was in progress don't replay afterwards.

use serde::{Deserialize, Serialize};
use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionState {
    /// The game runs (the kernel says its cgroup is not frozen).
    Running,
    /// A freeze was accepted and is in progress.
    Suspending,
    /// The kernel confirmed the cgroup is frozen.
    Suspended,
    /// A thaw was accepted and is in progress.
    Resuming,
    /// A transition failed half-way and could not be rolled back. Only an explicit recovery
    /// (thaw and verify, or close the game) leaves this state.
    RecoveryRequired,
    /// Every process of the session is gone. Final.
    Exited,
}

impl SessionState {
    /// A transition is in flight.
    pub fn busy(self) -> bool {
        matches!(self, SessionState::Suspending | SessionState::Resuming)
    }

    pub fn label(self) -> &'static str {
        match self {
            SessionState::Running => "running",
            SessionState::Suspending => "suspending",
            SessionState::Suspended => "suspended",
            SessionState::Resuming => "resuming",
            SessionState::RecoveryRequired => "needs recovery",
            SessionState::Exited => "exited",
        }
    }
}

impl fmt::Display for SessionState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Op {
    Suspend,
    Resume,
}

/// Proof that a transition was accepted. Hand it back to [`Machine::finish`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ticket {
    pub op: Op,
    generation: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    /// Do the work, then call [`Machine::finish`] with this ticket.
    Start(Ticket),
    /// Nothing to do: the session is already there or on its way.
    Already,
    /// Another transition is in flight; this request was dropped (not queued).
    Busy,
    /// The request makes no sense in this state (e.g. the game exited).
    Invalid(SessionState),
}

/// How a transition ended, as verified by the worker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// The kernel confirmed the new state.
    Done,
    /// It failed and the previous state was restored and verified.
    RolledBack,
    /// It failed and the previous state could not be verified.
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Finish {
    /// The session is now in this state.
    Now(SessionState),
    /// The ticket is not the current one: a later event already decided the state. Ignored.
    Stale,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Machine {
    state: SessionState,
    generation: u64,
}

impl Machine {
    pub fn new(state: SessionState) -> Self {
        Self { state, generation: 0 }
    }

    pub fn state(&self) -> SessionState {
        self.state
    }

    pub fn request(&mut self, op: Op) -> Decision {
        use SessionState::*;
        let (from, via, to) = match op {
            Op::Suspend => (Running, Suspending, Suspended),
            Op::Resume => (Suspended, Resuming, Running),
        };
        match self.state {
            s if s == to || s == via => Decision::Already,
            Suspending | Resuming => Decision::Busy,
            // Recovery is a resume that must verify: allowed, and the only way out.
            RecoveryRequired if op == Op::Resume => self.start(op, via),
            s if s == from => self.start(op, via),
            s => Decision::Invalid(s),
        }
    }

    fn start(&mut self, op: Op, via: SessionState) -> Decision {
        self.generation += 1;
        self.state = via;
        Decision::Start(Ticket { op, generation: self.generation })
    }

    pub fn finish(&mut self, ticket: Ticket, outcome: Outcome) -> Finish {
        if ticket.generation != self.generation || !self.state.busy() {
            return Finish::Stale;
        }
        use SessionState::*;
        self.state = match (ticket.op, outcome) {
            (Op::Suspend, Outcome::Done) => Suspended,
            (Op::Suspend, Outcome::RolledBack) => Running,
            (Op::Resume, Outcome::Done) => Running,
            (Op::Resume, Outcome::RolledBack) => Suspended,
            (_, Outcome::Failed) => RecoveryRequired,
        };
        Finish::Now(self.state)
    }

    /// Every process of the session is gone. Invalidates any ticket in flight.
    pub fn exited(&mut self) {
        self.generation += 1;
        self.state = SessionState::Exited;
    }

    /// What the kernel says about the cgroup right now (`None`: it couldn't be read). Outside a
    /// transition the kernel wins: a game thawed by `qs panic` or frozen by hand is shown as it
    /// really is. Returns true if the state changed.
    pub fn observe(&mut self, kernel_frozen: Option<bool>) -> bool {
        use SessionState::*;
        let next = match (self.state, kernel_frozen) {
            (Suspending | Resuming | Exited, _) | (_, None) => return false,
            (Running | RecoveryRequired, Some(true)) => Suspended,
            (Suspended | RecoveryRequired, Some(false)) => Running,
            _ => return false,
        };
        self.generation += 1;
        self.state = next;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use SessionState::*;

    fn start(m: &mut Machine, op: Op) -> Ticket {
        match m.request(op) {
            Decision::Start(t) => t,
            d => panic!("expected Start, got {d:?}"),
        }
    }

    #[test]
    fn suspend_then_resume() {
        let mut m = Machine::new(Running);
        let t = start(&mut m, Op::Suspend);
        assert_eq!(m.state(), Suspending);
        assert_eq!(m.finish(t, Outcome::Done), Finish::Now(Suspended));
        let t = start(&mut m, Op::Resume);
        assert_eq!(m.finish(t, Outcome::Done), Finish::Now(Running));
    }

    #[test]
    fn repeated_presses_during_a_transition_do_nothing() {
        let mut m = Machine::new(Running);
        let t = start(&mut m, Op::Suspend);
        // Five more presses of "suspend" and two of "resume" while the freeze runs.
        for _ in 0..5 {
            assert_eq!(m.request(Op::Suspend), Decision::Already);
        }
        assert_eq!(m.request(Op::Resume), Decision::Busy);
        assert_eq!(m.request(Op::Resume), Decision::Busy);
        assert_eq!(m.finish(t, Outcome::Done), Finish::Now(Suspended));
        // Nothing was queued: the session stays suspended.
        assert_eq!(m.state(), Suspended);
    }

    #[test]
    fn requests_are_idempotent() {
        let mut m = Machine::new(Suspended);
        assert_eq!(m.request(Op::Suspend), Decision::Already);
        let mut m = Machine::new(Running);
        assert_eq!(m.request(Op::Resume), Decision::Already);
    }

    #[test]
    fn failed_freeze_rolls_back_to_running() {
        let mut m = Machine::new(Running);
        let t = start(&mut m, Op::Suspend);
        assert_eq!(m.finish(t, Outcome::RolledBack), Finish::Now(Running));
    }

    #[test]
    fn unverified_failure_needs_recovery_and_only_resume_leaves_it() {
        let mut m = Machine::new(Suspended);
        let t = start(&mut m, Op::Resume);
        assert_eq!(m.finish(t, Outcome::Failed), Finish::Now(RecoveryRequired));
        assert_eq!(m.request(Op::Suspend), Decision::Invalid(RecoveryRequired));
        let t = start(&mut m, Op::Resume);
        assert_eq!(m.finish(t, Outcome::Done), Finish::Now(Running));
    }

    #[test]
    fn exit_during_a_transition_makes_its_result_stale() {
        let mut m = Machine::new(Running);
        let t = start(&mut m, Op::Suspend);
        m.exited();
        assert_eq!(m.finish(t, Outcome::Done), Finish::Stale);
        assert_eq!(m.state(), Exited);
        assert_eq!(m.request(Op::Resume), Decision::Invalid(Exited));
    }

    #[test]
    fn an_old_ticket_cannot_finish_a_newer_transition() {
        let mut m = Machine::new(Running);
        let old = start(&mut m, Op::Suspend);
        assert_eq!(m.finish(old, Outcome::Done), Finish::Now(Suspended));
        let _new = start(&mut m, Op::Resume);
        // The first worker reports twice (a retry): ignored.
        assert_eq!(m.finish(old, Outcome::Done), Finish::Stale);
        assert_eq!(m.state(), Resuming);
    }

    #[test]
    fn the_kernel_wins_outside_transitions() {
        let mut m = Machine::new(Suspended);
        assert!(m.observe(Some(false))); // thawed by `qs panic`
        assert_eq!(m.state(), Running);
        assert!(!m.observe(None));
        let t = start(&mut m, Op::Suspend);
        // Mid-freeze the kernel still reports "not frozen": the transition decides, not this.
        assert!(!m.observe(Some(false)));
        assert_eq!(m.finish(t, Outcome::Done), Finish::Now(Suspended));
        let mut r = Machine::new(RecoveryRequired);
        assert!(r.observe(Some(false)));
        assert_eq!(r.state(), Running);
    }
}
