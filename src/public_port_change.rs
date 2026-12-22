/// What became of a change of the public port. Except for the last two, it is stored.
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde_derive::Deserialize, serde_derive::Serialize)]
pub enum PublicPortChange {
    /// The new port is open, and the former one is closed.
    Open,
    /// Another program has the new port. The former one stays open until the new one is free.
    Taken,
    /// Nothing listens, because there is no password, or the system does not open the port.
    Closed,
    Denied,
    Failed,
}
