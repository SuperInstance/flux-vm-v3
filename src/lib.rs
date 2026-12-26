//! FLUX-C v3 — Next-generation constraint checking VM
//!
//! Stack-based, terminating, proof-carrying VM with native SIMD support.
//! Incorporates insights from 96 language implementations of the FLUX Constraint Engine.

pub mod bench;
pub mod check;
pub mod effects;
pub mod error;
pub mod ffi;
pub mod jit;
pub mod jit_x86;
pub mod memory;
pub mod opcode;
pub mod parallel;
pub mod proof;
pub mod provenance;
pub mod streaming;
pub mod vector;
pub mod vm;

pub use check::{aviation_preset, temperature_preset, Constraint};
pub use effects::EffectHandler;
pub use error::{FluxError, FluxResult};
pub use memory::BoundedMemory;
pub use opcode::OpCode;
pub use parallel::{ConstraintCheck, ParallelBatch, ParallelResult};
pub use proof::{ProofCertificate, ProofContext};
pub use provenance::ProvenanceLog;
pub use streaming::StreamState;
pub use vector::VectorUnit;
pub use vm::FluxVM;
