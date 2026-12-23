/// What became of an attempt to wake a computer. Nobody can tell whether it has heard the packet.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WakeOutcome {
    Sent,
    /// The computer has never named a network card.
    NoCards,
    /// The computer that sends the packet has no network for it.
    NoNetwork,
    /// The helper wants its password, because none is saved or the saved one is wrong.
    PasswordNeeded,
    HelperNotReached,
    /// The helper has a version that does not know this.
    HelperTooOld,
    Failed,
}

/// The outcome, and in words what it does not say by itself. The words may be those of the helper.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WakeAnswer {
    pub outcome: WakeOutcome,
    pub reason: String,
}

impl WakeAnswer {
    pub(crate) fn failed(reason: impl ToString) -> Self {
        Self {
            outcome: WakeOutcome::Failed,
            reason: reason.to_string(),
        }
    }
}

impl From<WakeOutcome> for WakeAnswer {
    fn from(outcome: WakeOutcome) -> Self {
        Self {
            outcome,
            reason: String::new(),
        }
    }
}
