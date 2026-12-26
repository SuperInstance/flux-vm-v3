use crate::check::{aviation_preset, Constraint};
use crate::effects::EffectHandler;
/// VM core — stack machine, execution loop
use crate::error::{FluxError, FluxResult};
use crate::memory::{BoundedMemory, STACK_LIMIT};
use crate::opcode::OpCode;
use crate::proof::{ProofCertificate, ProofContext};
use crate::provenance::ProvenanceLog;
use crate::streaming::StreamState;
use crate::vector::VectorUnit;

pub const MAX_CYCLES: u64 = 4096;

#[derive(Debug, Clone)]
pub struct Checkpoint {
    pub pc: usize,
    pub stack_len: usize,
    pub cycle: u64,
}

#[derive(Debug, Clone)]
pub struct VmResult {
    pub pass: bool,
    pub value: i32,
    pub cycles: u64,
}

impl Default for VmResult {
    fn default() -> Self {
        Self {
            pass: true,
            value: 0,
            cycles: 0,
        }
    }
}

pub struct FluxVM {
    stack: Vec<i32>,
    registers: [i32; 8],
    vector_unit: VectorUnit,
    bytecode: Vec<u8>,
    pc: usize,
    cycle_count: u64,
    max_cycles: u64,
    constraints: Vec<Constraint>,
    result: VmResult,
    handler: EffectHandler,
    provenance: ProvenanceLog,
    proof_ctx: ProofContext,
    memory: BoundedMemory,
    stream: StreamState,
    checkpoints: Vec<Checkpoint>,
    call_stack: Vec<usize>,
    /// Set when `push_value` was given more values than the stack holds.
    overfull: bool,
}

impl Default for FluxVM {
    fn default() -> Self {
        Self::new()
    }
}

impl FluxVM {
    pub fn new() -> Self {
        Self {
            stack: Vec::with_capacity(STACK_LIMIT),
            registers: [0i32; 8],
            vector_unit: VectorUnit::new(),
            bytecode: Vec::new(),
            pc: 0,
            cycle_count: 0,
            max_cycles: MAX_CYCLES,
            constraints: Vec::new(),
            result: VmResult::default(),
            handler: EffectHandler::new(),
            provenance: ProvenanceLog::new(),
            proof_ctx: ProofContext::new(),
            memory: BoundedMemory::new(),
            stream: StreamState::new(),
            checkpoints: Vec::new(),
            call_stack: Vec::new(),
            overfull: false,
        }
    }

    // ── Configuration ──

    pub fn load_bytecode(&mut self, bc: &[u8]) {
        self.bytecode = bc.to_vec();
        self.pc = 0;
    }

    pub fn load_constraints(&mut self, constraints: Vec<Constraint>) {
        self.constraints = constraints;
    }

    pub fn set_handler(&mut self, handler: EffectHandler) {
        self.handler = handler;
    }

    pub fn set_max_cycles(&mut self, max: u64) {
        self.max_cycles = max;
    }

    /// Put a value on the stack before a run. More than `STACK_LIMIT` values
    /// make the next `run` fail with `StackOverflow`.
    pub fn push_value(&mut self, v: i32) {
        if self.push(v).is_err() {
            self.overfull = true;
        }
    }

    // ── Stack helpers ──

    #[inline]
    fn pop(&mut self) -> FluxResult<i32> {
        self.stack.pop().ok_or(FluxError::StackUnderflow)
    }

    #[inline]
    fn push(&mut self, v: i32) -> FluxResult<()> {
        if self.stack.len() >= STACK_LIMIT {
            return Err(FluxError::StackOverflow);
        }
        self.stack.push(v);
        Ok(())
    }

    /// The next `N` immediate bytes; a program that ends inside them is an error.
    fn imm<const N: usize>(&mut self) -> FluxResult<[u8; N]> {
        let bytes = self
            .bytecode
            .get(self.pc..self.pc + N)
            .and_then(|b| <[u8; N]>::try_from(b).ok())
            .ok_or(FluxError::Unfinished)?;
        self.pc += N;
        Ok(bytes)
    }

    /// Pop a value that has to fit in a narrower type; it is never cut off.
    fn pop_as<T: TryFrom<i32>>(&mut self) -> FluxResult<T> {
        T::try_from(self.pop()?).map_err(|_| FluxError::Overflow)
    }

    /// True if `v` satisfies every loaded constraint. Each one is recorded.
    fn check_all(&mut self, v: i32) -> bool {
        let mut pass = true;
        for c in &self.constraints {
            let ok = c.check(v);
            self.proof_ctx.prove_range(v, c.lo, c.hi, ok);
            pass &= ok;
        }
        pass
    }

    fn tick(&mut self) -> FluxResult<()> {
        self.cycle_count += 1;
        if self.cycle_count > self.max_cycles {
            return Err(FluxError::CycleLimitExceeded);
        }
        Ok(())
    }

    // ── Execution ──

    /// Run the loaded program.
    ///
    /// The stack and registers are kept from before; everything else that
    /// belongs to one run (result, proof chain, events, stream, call and
    /// checkpoint stacks) starts empty. `pass` is true only if the program
    /// reached `HALT` and no check failed. A program that stops anywhere else
    /// is an error.
    pub fn run(&mut self) -> FluxResult<VmResult> {
        self.cycle_count = 0;
        self.pc = 0;
        self.result = VmResult::default();
        self.call_stack.clear();
        self.checkpoints.clear();
        self.proof_ctx.reset();
        self.handler.reset();
        self.stream.reset();
        let outcome = self.run_inner();
        self.result.cycles = self.cycle_count;
        if outcome.is_err() {
            self.result.pass = false;
        }
        outcome.map(|()| self.result.clone())
    }

    fn run_inner(&mut self) -> FluxResult<()> {
        if self.overfull {
            return Err(FluxError::StackOverflow);
        }
        while self.pc < self.bytecode.len() {
            self.tick()?;

            let op_byte = self.bytecode[self.pc];
            let op = OpCode::from_u8(op_byte).ok_or(FluxError::InvalidOpCode(op_byte))?;
            self.pc += 1;

            self.execute(op)?;

            if self.handler.is_halted() {
                self.result.pass = false;
            }
            if !self.result.pass {
                return Ok(());
            }
            if op == OpCode::Halt {
                if self.stream.is_open() && self.stream.buffer_len() > 0 {
                    return Err(FluxError::Unfinished);
                }
                return Ok(());
            }
        }
        Err(FluxError::Unfinished)
    }

    fn execute(&mut self, op: OpCode) -> FluxResult<()> {
        match op {
            // ── Stack ops ──
            OpCode::Push => {
                let val = i32::from_le_bytes(self.imm()?);
                self.push(val)?;
            }
            OpCode::Pop => {
                self.pop()?;
            }
            OpCode::Dup => {
                let v = self
                    .stack
                    .last()
                    .copied()
                    .ok_or(FluxError::StackUnderflow)?;
                self.push(v)?;
            }
            OpCode::Swap => {
                let len = self.stack.len();
                if len < 2 {
                    return Err(FluxError::StackUnderflow);
                }
                self.stack.swap(len - 1, len - 2);
            }
            OpCode::Over => {
                let len = self.stack.len();
                if len < 2 {
                    return Err(FluxError::StackUnderflow);
                }
                let v = self.stack[len - 2];
                self.push(v)?;
            }
            OpCode::Drop => {
                self.pop()?;
            }
            OpCode::LoadConst => {
                let val = i32::from_le_bytes(self.imm()?);
                self.stack.clear();
                self.push(val)?;
            }
            OpCode::Nop => {}

            // ── Arithmetic ──
            OpCode::Add => {
                let b = self.pop()?;
                let a = self.pop()?;
                self.push(a.checked_add(b).ok_or(FluxError::Overflow)?)?;
            }
            OpCode::Sub => {
                let b = self.pop()?;
                let a = self.pop()?;
                self.push(a.checked_sub(b).ok_or(FluxError::Overflow)?)?;
            }
            OpCode::Mul => {
                let b = self.pop()?;
                let a = self.pop()?;
                self.push(a.checked_mul(b).ok_or(FluxError::Overflow)?)?;
            }
            OpCode::Div => {
                let b = self.pop()?;
                let a = self.pop()?;
                if b == 0 {
                    return Err(FluxError::DivisionByZero);
                }
                if a == i32::MIN && b == -1 {
                    return Err(FluxError::Overflow);
                }
                self.push(a / b)?;
            }
            OpCode::Saturate => {
                let hi = self.pop()?;
                let lo = self.pop()?;
                let v = self.pop()?;
                if lo > hi {
                    return Err(FluxError::Overflow);
                }
                self.push(v.clamp(lo, hi))?;
            }
            OpCode::Min => {
                let b = self.pop()?;
                let a = self.pop()?;
                self.push(a.min(b))?;
            }
            OpCode::Max => {
                let b = self.pop()?;
                let a = self.pop()?;
                self.push(a.max(b))?;
            }
            OpCode::Abs => {
                let v = self.pop()?;
                if v == i32::MIN {
                    return Err(FluxError::Overflow);
                }
                self.push(v.abs())?;
            }

            // ── Register ──
            OpCode::LoadReg => {
                let reg = self.imm::<1>()?[0] as usize;
                if reg >= 8 {
                    return Err(FluxError::InvalidRegister(reg as u8));
                }
                self.push(self.registers[reg])?;
            }
            OpCode::StoreReg => {
                let reg = self.imm::<1>()?[0] as usize;
                let v = self.pop()?;
                if reg >= 8 {
                    return Err(FluxError::InvalidRegister(reg as u8));
                }
                self.registers[reg] = v;
            }
            OpCode::LoadRegVec => {
                let reg = self.imm::<1>()?[0] as usize;
                if reg >= 4 {
                    return Err(FluxError::InvalidRegister(reg as u8));
                }
                let vreg = self.vector_unit.store(reg as u8)?;
                for lane in &vreg {
                    self.push(*lane as i32)?;
                }
            }
            OpCode::StoreRegVec => {
                let reg = self.imm::<1>()?[0] as usize;
                if reg >= 4 {
                    return Err(FluxError::InvalidRegister(reg as u8));
                }
                let mut data = [0i8; 8];
                for i in (0..8).rev() {
                    data[i] = self.pop_as()?;
                }
                self.vector_unit.load(reg as u8, data)?;
            }

            // ── Constraint ──
            OpCode::RangeCheck => {
                if self.constraints.is_empty() {
                    return Err(FluxError::NoConstraint);
                }
                let value = self.pop()?;
                let pass = self.check_all(value);
                self.push(i32::from(pass))?;
                if !pass {
                    self.result.pass = false;
                }
            }
            OpCode::BatchCheck => {
                if self.constraints.is_empty() {
                    return Err(FluxError::NoConstraint);
                }
                let count_i32 = self.pop()?;
                if count_i32 < 0 {
                    return Err(FluxError::InvalidJump(count_i32 as usize));
                }
                // a batch of nothing checks nothing, and fewer values than
                // announced is a broken program
                let count = count_i32 as usize;
                if count == 0 || count > self.stack.len() {
                    return Err(FluxError::StackUnderflow);
                }
                let mut pass_count = 0i32;
                for _ in 0..count {
                    let v = self.pop()?;
                    if self.check_all(v) {
                        pass_count += 1;
                    }
                }
                if pass_count != count_i32 {
                    self.result.pass = false;
                }
                self.push(pass_count)?;
            }
            OpCode::AccumulateMask => {
                let mask = self.pop_as()?;
                self.handler.accumulate_mask(mask);
                self.push(self.handler.mask() as i32)?;
            }
            OpCode::ClassifySeverity => {
                let mask = self.pop_as()?;
                use crate::check::classify_mask;
                let sev = classify_mask(mask);
                self.push(sev as i32)?;
            }
            OpCode::Prove => {
                let v = self.pop()?;
                let hash = self.proof_ctx.prove_value(v);
                // Push first 4 bytes of hash as i32
                let val = i32::from_le_bytes([hash[0], hash[1], hash[2], hash[3]]);
                self.push(val)?;
            }
            OpCode::QueryBackward => {
                return Err(FluxError::NotImplemented("QUERY_BACKWARD"));
            }
            OpCode::Simplify => {
                // Pop and push — identity for now (simplification is constraint-dependent)
                let v = self.pop()?;
                self.push(v)?;
            }
            OpCode::Validate => {
                let v = self.pop()?;
                let pass = v != 0;
                self.push(if pass { 1 } else { 0 })?;
                if !pass {
                    self.result.pass = false;
                }
            }
            OpCode::HashCommit => {
                let root = self.proof_ctx.commit();
                let val = i32::from_le_bytes([root[0], root[1], root[2], root[3]]);
                self.push(val)?;
            }
            OpCode::Seal => {
                let root = self.proof_ctx.seal()?;
                let val = i32::from_le_bytes([root[0], root[1], root[2], root[3]]);
                self.push(val)?;
            }

            // ── Vector/SIMD ──
            OpCode::VecLoad => {
                // Load 8 values from stack into vector reg
                let reg = self.pop_as()?;
                let mut data = [0i8; 8];
                for i in (0..8).rev() {
                    data[i] = self.pop_as()?;
                }
                self.vector_unit.load(reg, data)?;
            }
            OpCode::VecStore => {
                let reg = self.pop_as()?;
                let data = self.vector_unit.store(reg)?;
                for lane in &data {
                    self.push(*lane as i32)?;
                }
            }
            OpCode::VecRangeCheck => {
                let hi = self.pop_as()?;
                let lo = self.pop_as()?;
                let reg = self.pop_as()?;
                let mask = self.vector_unit.range_check(reg, lo, hi)?;
                self.proof_ctx.prove_vector(mask, lo, hi);
                if mask != 0xff {
                    self.result.pass = false;
                }
                self.push(mask as i32)?;
            }
            OpCode::VecMaskMerge => {
                let b: u8 = self.pop_as()?;
                let a: u8 = self.pop_as()?;
                self.push(i32::from(a & b))?;
            }
            OpCode::VecReduce => {
                let reg = self.pop_as()?;
                let sum = self.vector_unit.reduce(reg)?;
                self.push(sum)?;
            }
            OpCode::VecGather => {
                return Err(FluxError::NotImplemented("VEC_GATHER"));
            }

            // ── Control ──
            OpCode::FwdJump => {
                let offset = u16::from_le_bytes(self.imm()?) as usize;
                if self.pc + offset > self.bytecode.len() {
                    return Err(FluxError::InvalidJump(self.pc + offset));
                }
                self.pc += offset;
            }
            OpCode::CondJump => {
                let offset = u16::from_le_bytes(self.imm()?) as usize;
                let cond = self.pop()?;
                if cond != 0 {
                    if self.pc + offset > self.bytecode.len() {
                        return Err(FluxError::InvalidJump(self.pc + offset));
                    }
                    self.pc += offset;
                }
            }
            OpCode::CallBounded => {
                let target = u16::from_le_bytes(self.imm()?) as usize;
                if target > self.bytecode.len() {
                    return Err(FluxError::InvalidJump(target));
                }
                if self.call_stack.len() >= crate::memory::STACK_LIMIT {
                    return Err(FluxError::StackOverflow);
                }
                self.call_stack.push(self.pc);
                self.pc = target;
            }
            OpCode::Ret => {
                self.pc = self.call_stack.pop().ok_or(FluxError::StackUnderflow)?;
            }
            OpCode::Halt => {
                self.result.cycles = self.cycle_count;
                // Don't break here — caller will check
            }
            OpCode::Checkpoint => {
                if self.checkpoints.len() >= crate::memory::STACK_LIMIT {
                    return Err(FluxError::StackOverflow);
                }
                self.checkpoints.push(Checkpoint {
                    pc: self.pc,
                    stack_len: self.stack.len(),
                    cycle: self.cycle_count,
                });
                self.provenance.record(
                    self.cycle_count,
                    "checkpoint",
                    &self.cycle_count.to_le_bytes(),
                );
            }

            // ── Effects ──
            OpCode::SetHandler => {
                let mode = self.pop()?;
                self.handler.mode = match mode {
                    0 => crate::effects::EffectMode::Silent,
                    1 => crate::effects::EffectMode::Log,
                    2 => crate::effects::EffectMode::Halt,
                    3 => crate::effects::EffectMode::Broadcast,
                    _ => return Err(FluxError::InvalidOpCode(OpCode::SetHandler as u8)),
                };
            }
            OpCode::EmitEvent => {
                let severity = self.pop()?;
                self.handler.emit(
                    crate::effects::Severity::from(severity),
                    "user_event",
                    self.cycle_count,
                );
            }
            OpCode::Rollback => {
                if let Some(cp) = self.checkpoints.pop() {
                    self.stack.truncate(cp.stack_len);
                    self.pc = cp.pc;
                }
            }
            OpCode::GetResult => {
                self.push(if self.result.pass { 1 } else { 0 })?;
            }

            // ── Parallel: use ParallelBatch from Rust ──
            OpCode::ParDispatch | OpCode::ParMerge | OpCode::ParBarrier | OpCode::ParReduce => {
                return Err(FluxError::NotImplemented("PAR_*: use ParallelBatch"));
            }

            // ── Provenance ──
            OpCode::SnapRecord => {
                let tag_val = self.pop()?;
                self.provenance.record(
                    self.cycle_count,
                    &format!("snap_{}", tag_val),
                    &tag_val.to_le_bytes(),
                );
            }
            OpCode::SnapQuery => {
                // Push log length
                self.push(self.provenance.len() as i32)?;
            }
            OpCode::SnapHash => {
                let hash = self.provenance.hash();
                let val = i32::from_le_bytes([hash[0], hash[1], hash[2], hash[3]]);
                self.push(val)?;
            }
            OpCode::SnapVerify => {
                return Err(FluxError::NotImplemented("SNAP_VERIFY"));
            }

            // ── Streaming ──
            OpCode::StreamOpen => {
                let batch_size = self.pop()?;
                self.stream.open(batch_size.max(1) as usize)?;
            }
            OpCode::StreamCheck => {
                let value = self.pop()?;
                self.stream.push(value)?;
            }
            OpCode::StreamBatch => {
                if !self.stream.is_open() {
                    return Err(FluxError::StreamNotOpen);
                }
                let lo = self.pop()?;
                let hi = self.pop()?;
                let total = self.stream.buffer_len();
                if total == 0 {
                    return Err(FluxError::StackUnderflow);
                }
                for &v in self.stream.pending() {
                    self.proof_ctx.prove_range(v, lo, hi, v >= lo && v <= hi);
                }
                let pass_count = self.stream.check_range(lo, hi);
                if pass_count != total {
                    self.result.pass = false;
                }
                self.push(pass_count as i32)?;
            }
            OpCode::StreamClose => {
                if self.stream.buffer_len() > 0 {
                    return Err(FluxError::Unfinished);
                }
                self.stream.close()?;
            }
        }

        Ok(())
    }

    // ── Accessors ──

    pub fn result(&self) -> &VmResult {
        &self.result
    }

    pub fn proof_certificate(&self) -> Option<ProofCertificate> {
        ProofCertificate::from_context(&self.proof_ctx, self.cycle_count)
    }

    pub fn provenance_log(&self) -> &ProvenanceLog {
        &self.provenance
    }

    pub fn stack(&self) -> &[i32] {
        &self.stack
    }

    pub fn registers(&self) -> &[i32; 8] {
        &self.registers
    }

    pub fn cycles(&self) -> u64 {
        self.cycle_count
    }

    pub fn memory(&self) -> &BoundedMemory {
        &self.memory
    }

    pub fn memory_mut(&mut self) -> &mut BoundedMemory {
        &mut self.memory
    }

    pub fn vector_unit(&self) -> &VectorUnit {
        &self.vector_unit
    }

    pub fn vector_unit_mut(&mut self) -> &mut VectorUnit {
        &mut self.vector_unit
    }

    pub fn stream(&self) -> &StreamState {
        &self.stream
    }

    pub fn handler(&self) -> &EffectHandler {
        &self.handler
    }

    pub fn reset(&mut self) {
        self.stack.clear();
        self.registers = [0i32; 8];
        self.vector_unit = VectorUnit::new();
        self.bytecode.clear();
        self.pc = 0;
        self.cycle_count = 0;
        self.constraints.clear();
        self.result = VmResult::default();
        self.handler.reset();
        self.provenance.reset();
        self.proof_ctx.reset();
        self.memory.reset();
        self.stream.reset();
        self.checkpoints.clear();
        self.call_stack.clear();
        self.overfull = false;
    }

    /// Built-in benchmark: run constraint checks N times, return checks/sec
    pub fn benchmark(&mut self, iterations: u64) -> f64 {
        if self.constraints.is_empty() {
            self.load_constraints(aviation_preset());
        }
        let start = std::time::Instant::now();
        for _ in 0..iterations {
            for c in &self.constraints {
                let _ = c.check(42);
            }
        }
        let elapsed = start.elapsed().as_secs_f64();
        if elapsed > 0.0 {
            (iterations as f64 * self.constraints.len() as f64) / elapsed
        } else {
            0.0
        }
    }
}
