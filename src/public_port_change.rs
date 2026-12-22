/// What became of a change of the public port.
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde_derive::Deserialize, serde_derive::Serialize)]
pub enum PublicPortChange {
    /// The new port is open. The former one stays open until somebody has logged in on the new one
    /// from another computer.
    Open,
    /// Stored. Nothing listens, because there is no password.
    NoPassword,
    /// Stored. Another process opens the port in a moment (macOS).
    Saved,
    /// Nothing has changed, because another program has the new port.
    Taken,
    /// Nothing has changed, because the system does not open the new port, for another reason.
    Refused,
    Denied,
    Failed,
}
