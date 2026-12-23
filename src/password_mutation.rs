/// The observed outcome of one password change, including loss of confirmation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PasswordMutationOutcome {
    Applied,
    Denied,
    Failed,
    Uncertain,
    /// The one of the older version, which goes on until there is another.
    Former,
}

impl PasswordMutationOutcome {
    pub(crate) fn into_result(self) -> hbb_common::ResultType<()> {
        match self {
            Self::Applied => Ok(()),
            Self::Denied => hbb_common::bail!("Password change was denied"),
            Self::Failed => hbb_common::bail!("Password change failed"),
            Self::Former => hbb_common::bail!(
                "This is the password of the older version. All programs of an account could read it, and it \
                 may be in the history of a terminal. Set a different one."
            ),
            Self::Uncertain => hbb_common::bail!(
                "Password change outcome remains unknown; it may have been applied"
            ),
        }
    }
}
