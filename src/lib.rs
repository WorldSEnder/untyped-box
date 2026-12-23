#![doc = include_str!("../README.md")]
#![no_std]
#![warn(missing_docs)]

extern crate alloc;

mod alloc_shim;

mod r#impl;
pub use r#impl::Allocation;
mod std_conversions;
pub use std_conversions::{BoxConversionError, VecConversionError};

#[cfg(test)]
mod test;
