//! The engine facade: the frame sequence, tick timing, and the application states
//! (ENG-LOOP, ENG-ARCH).

pub mod timing;

pub use timing::{Accumulator, TickSettings};
