# Changelog

## 0.2.0

A run now passes only if it reached `HALT` and no check failed.

- `BATCH_CHECK`, `VEC_RANGE_CHECK` and `STREAM_BATCH` fail the run when a value is out of range.
- `RANGE_CHECK` and `BATCH_CHECK` test against every loaded constraint, not only the first.
- Errors: truncated operand, program without `HALT`, `RET` without a call, unchecked stream values, unknown handler mode, arithmetic overflow, values too wide for a lane or register.
- A critical event in halt mode fails the run even as the last instruction.
- `QUERY_BACKWARD`, `VEC_GATHER`, `PAR_*` and `SNAP_VERIFY` return `NotImplemented`.
- `run` starts each time with a fresh result, proof chain, events, stream and call stack.
- More than 256 pushed values make `run` fail.
- `JitChecker` rejects NaN bounds. An empty `ParallelBatch` does not report `all_pass`.
- `flux_check_batch` is `unsafe`, refuses negative or empty sizes and NaN limits, and marks NaN values as violations.
- New error variant `FluxError::Unfinished`.
- `STREAM_BATCH` records each value it checks in the hash chain.
