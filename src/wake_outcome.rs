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
