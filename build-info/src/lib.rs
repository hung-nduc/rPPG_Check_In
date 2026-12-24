//! Signed build cards (docs/PROTOCOL.md section 16): what a program was built from, signed on the
//! laptop (`tools/stamp.mjs`) with a key that never leaves it. [`embed`] runs in each build.rs;
//! the rest runs in the programs: the `X-Rppg-Build` envelope and its check.

pub mod embed;
#[cfg(feature = "verify")]
mod envelope;
#[cfg(feature = "verify")]
mod os;
#[cfg(feature = "testing")]
pub mod testing;

#[cfg(feature = "verify")]
pub use envelope::*;
#[cfg(feature = "verify")]
pub use os::{arch_name, os_name};

/// The card this program was built with. Needs `rppg_build_info::embed::card` in its build.rs.
#[cfg(feature = "verify")]
#[macro_export]
macro_rules! embedded {
    () => {
        $crate::Embedded {
            card: env!("RPPG_BUILD_CARD"),
            sig: env!("RPPG_BUILD_SIG"),
        }
    };
}
