//! Every function here first makes sure that `sodium_init` has finished. libsodium requires that call before any
//! other: it selects the implementations for this CPU and prepares the random number generator, and neither is
//! safe while another thread already uses the library. The bare functions are declared only inside the ones
//! below, and the crate exports nothing else of the library, so a caller cannot reach it another way without
//! declaring the C function itself.

#![allow(non_upper_case_globals, non_camel_case_types, non_snake_case, clippy::all)]

use std::sync::Once;

macro_rules! initialized {
    ($(pub fn $name:ident($($argument:ident: $kind:ty),* $(,)?) $(-> $result:ty)?;)*) => {$(
        #[inline]
        pub unsafe fn $name($($argument: $kind),*) $(-> $result)? {
            extern "C" {
                fn $name($($argument: $kind),*) $(-> $result)?;
            }
            $crate::initialize();
            $name($($argument),*)
        }
    )*};
}

mod sodium_bindings;
pub use sodium_bindings::*;

#[inline]
fn initialize() {
    extern "C" {
        fn sodium_init() -> libc::c_int;
    }
    static INITIALIZED: Once = Once::new();
    INITIALIZED.call_once(|| assert!(unsafe { sodium_init() } >= 0, "libsodium could not be initialized"));
}
