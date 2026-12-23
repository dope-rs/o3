#![doc = include_str!("../README.md")]

pub mod claim;
pub mod data;
pub mod proof;
pub mod store;

const _: () = assert!(usize::BITS == 64);
