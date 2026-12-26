//! The computer lifecycle state machine.
//!
//! ```text
//! provisioning ──► ready ──► idle ──► suspended
//!      │             │        │           │
//!      └─────────────┴────────┴───────────┴──► destroyed
//! ```
//!
//! `ready` and `idle` are both "container running" states; `idle` is entered
//! when nobody is connected and can go back to `ready` on the next terminal
//! attach. `suspended` is "container stopped, volume kept" and can be resumed
//! to `ready` (or deleted). `destroyed` is terminal: a destroyed computer is
//! never resurrected, which is what makes a repeated `DELETE` a no-op.
//!
//! Anything not drawn above is refused with
//! [`ComputerError::IllegalTransition`].

use lanting_store::ComputerState;

use crate::error::ComputerError;

/// Whether `from -> to` is a legal lifecycle transition.
pub const fn can_transition(from: ComputerState, to: ComputerState) -> bool {
    use ComputerState::{Destroyed, Idle, Provisioning, Ready, Suspended};

    matches!(
        (from, to),
        (Provisioning, Ready)
            | (Provisioning, Destroyed)
            | (Ready, Idle)
            | (Ready, Suspended)
            | (Ready, Destroyed)
            | (Idle, Ready)
            | (Idle, Suspended)
            | (Idle, Destroyed)
            | (Suspended, Ready)
            | (Suspended, Destroyed)
    )
}

/// Applies the state machine, returning the new state or
/// [`ComputerError::IllegalTransition`].
pub const fn transition(
    from: ComputerState,
    to: ComputerState,
) -> Result<ComputerState, ComputerError> {
    if can_transition(from, to) {
        Ok(to)
    } else {
        Err(ComputerError::IllegalTransition { from, to })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_state_machine_allows_the_documented_edges() {
        use ComputerState::{Destroyed, Idle, Provisioning, Ready, Suspended};

        let allowed = [
            (Provisioning, Ready),
            (Provisioning, Destroyed),
            (Ready, Idle),
            (Ready, Suspended),
            (Ready, Destroyed),
            (Idle, Ready),
            (Idle, Suspended),
            (Idle, Destroyed),
            (Suspended, Ready),
            (Suspended, Destroyed),
        ];
        for (from, to) in allowed {
            assert!(
                can_transition(from, to),
                "{from:?} -> {to:?} should be allowed"
            );
        }

        for from in [Provisioning, Ready, Idle, Suspended, Destroyed] {
            for to in [Provisioning, Ready, Idle, Suspended, Destroyed] {
                if allowed.contains(&(from, to)) {
                    continue;
                }
                assert!(
                    !can_transition(from, to),
                    "{from:?} -> {to:?} must be rejected"
                );
                assert!(matches!(
                    transition(from, to),
                    Err(ComputerError::IllegalTransition { .. })
                ));
            }
        }
    }

    #[test]
    fn destroyed_is_terminal() {
        for to in [
            ComputerState::Provisioning,
            ComputerState::Ready,
            ComputerState::Idle,
            ComputerState::Suspended,
        ] {
            assert!(!can_transition(ComputerState::Destroyed, to));
        }
    }
}
