/// What a viewer says first: step 1 of the handshake, `CpaceStep1`, in its frame. It needs no password, and every release
/// answers it. The test `setup_greets_like_a_viewer` compares it with the message of the program.
pub(crate) const GREETING: [u8; 29] = *b"\x70\x0a\x1a\x0a\x10\
    \x07\x07\x07\x07\x07\x07\x07\x07\x07\x07\x07\x07\x07\x07\x07\x07\x12\x06viewer";
