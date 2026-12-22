//! Which way of drawing this build uses. `sienna-shell` draws with the
//! processor, for virtual machines; `sienna-shell-gpu` uses the graphics card.
//! Both offer the same few things, so the rest of the desktop doesn't care.

#[cfg(feature = "gpu")]
pub use crate::gpu::*;
#[cfg(not(feature = "gpu"))]
pub use crate::soft::*;
