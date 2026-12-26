# flux-vm-v3

A stack-based virtual machine for constraint checking: deterministic execution and a SHA-256 hash chain of the checks it made. 58 opcodes are defined; a few are not implemented and say so.

---

## The Idea

You load constraints and bytecode, the VM runs it, and a run passes only if it reached `HALT` and no check failed.

- A run is bounded: by default 4096 cycles, then it is an error
- The same bytecode and input give the same result
- The hash chain records each check. It is not signed, so it shows what a run did, not who ran it

## Install

```bash
cargo add flux-vm-v3
```

## Pipeline

```
FLUX-C bytecode       <- stack-based
    ↓
interpreter           <- FluxVM::run
    ↓
pass / fail / error
    ↓
Proof certificate     <- root of a SHA-256 hash chain
```

## Quick Start

```rust
use flux_vm_v3::{Constraint, FluxVM};

let mut vm = FluxVM::new();
vm.load_constraints(vec![Constraint::new(0, 100, "percent")]);
// PUSH 42, RANGE_CHECK, HALT
vm.load_bytecode(&[0x01, 42, 0, 0, 0, 0x15, 0x29]);
assert!(vm.run().unwrap().pass);
```

`RANGE_CHECK` and `BATCH_CHECK` test a value against **every** loaded constraint. Use one VM (or one list) per channel.

## The Opcodes

| Category | Opcodes |
|----------|---------|
| Stack | `PUSH`, `POP`, `DUP`, `SWAP`, `OVER`, `DROP`, `LOAD_CONST`, `NOP` |
| Arithmetic (overflow is an error) | `ADD`, `SUB`, `MUL`, `DIV`, `SATURATE`, `MIN`, `MAX`, `ABS` |
| Registers | `LOAD_REG`, `STORE_REG`, `LOAD_REG_VEC`, `STORE_REG_VEC` |
| Checks | `RANGE_CHECK`, `BATCH_CHECK`, `ACCUMULATE_MASK`, `CLASSIFY_SEVERITY`, `VALIDATE` |
| Vector (8 lanes of i8) | `VEC_LOAD`, `VEC_STORE`, `VEC_RANGE_CHECK`, `VEC_MASK_MERGE`, `VEC_REDUCE` |
| Control | `FWD_JUMP`, `COND_JUMP`, `CALL_BOUNDED`, `RET`, `HALT`, `CHECKPOINT`, `ROLLBACK` |
| Effects, provenance, streaming | `SET_HANDLER`, `EMIT_EVENT`, `GET_RESULT`, `PROVE`, `HASH_COMMIT`, `SEAL`, `SNAP_RECORD`, `SNAP_QUERY`, `SNAP_HASH`, `STREAM_*` |
| Placeholder | `SIMPLIFY` (leaves the value as it is) |
| Not implemented (an error) | `QUERY_BACKWARD`, `VEC_GATHER`, `PAR_*`, `SNAP_VERIFY` |

### Loops and the cycle limit

Jumps go forward only, but `CALL_BOUNDED` can go to any address and `ROLLBACK` goes back to a checkpoint. What ends every run is the cycle limit.

### Why Stack-Based

Register-based VMs are faster to execute but harder to verify. A stack machine has one canonical state at any point — the stack contents. This makes:
- Termination proofs simpler (bounded stack depth)
- Content-addressing natural (same instruction sequence = same hash)
- Proof certificates smaller (no register allocation to track)

## The JIT module

`JitChecker` checks `f64` values against up to 8 ranges and returns a mask (0 = all passed, NaN fails all).

```rust
use flux_vm_v3::jit::JitChecker;

let jit = JitChecker::from_preset("automotive_can").unwrap();
assert_eq!(jit.n_constraints(), 8);
assert_eq!(jit.check(f64::NAN), 0xff);
```

It runs as ordinary Rust. `jit_x86` generates x86_64 machine code bytes for the same test, but the crate does not execute them.

## Presets

`automotive_can`, `aviation_adsb`, `medical_fhir`, `energy_scada`, `industrial_plc`, `iot_environmental`, `robotics_ros`, `telecom_5g`, `marine_nmea`, `satellite_telemetry`. The ranges are examples. They are not certified limits.

## C interface

The `extern "C"` functions in `ffi` are `unsafe`: each one lists what the caller must guarantee.

## What to Read Next

| If you want to... | Go to... |
|---|---|
| Write constraints in the DSL | [guardc-v3](https://github.com/SuperInstance/guardc-v3) |
| See the 96-language research | [constraint-theory-ecosystem](https://github.com/SuperInstance/constraint-theory-ecosystem) |

## Version history

| Version | Released | Changes |
|---|---|---|
| 0.2.0 | see crates.io | Failed, unfinished and truncated programs no longer pass. See CHANGELOG.md |
| 0.1.0 | see crates.io | First release |

## License

MIT


Part of the [SuperInstance OpenConstruct](https://github.com/SuperInstance/OpenConstruct) ecosystem.
