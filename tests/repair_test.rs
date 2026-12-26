use flux_vm_v3::jit::JitChecker;
use flux_vm_v3::{Constraint, ConstraintCheck, FluxVM, ParallelBatch};

const PUSH: u8 = 0x01;
const HALT: u8 = 0x29;

fn push(v: i32) -> Vec<u8> {
    let mut b = vec![PUSH];
    b.extend_from_slice(&v.to_le_bytes());
    b
}

/// Ok(true) is the only "pass".
fn passes(cons: &[(i32, i32)], code: &[u8]) -> bool {
    let mut vm = FluxVM::new();
    vm.load_constraints(
        cons.iter()
            .map(|&(l, h)| Constraint::new(l, h, "t"))
            .collect(),
    );
    vm.load_bytecode(code);
    matches!(vm.run(), Ok(r) if r.pass)
}

fn prog(parts: &[&[u8]]) -> Vec<u8> {
    parts.concat()
}

#[test]
fn batch_check_fails_on_a_bad_value() {
    let p = prog(&[&push(999), &push(1), &[0x16, HALT]]);
    assert!(!passes(&[(0, 100)], &p));
    let short = prog(&[&push(5), &push(3), &[0x16, HALT]]);
    assert!(!passes(&[(0, 100)], &short));
}

#[test]
fn range_check_uses_every_constraint_like_a_plain_loop() {
    let mut s = 7u64;
    let mut next = |m: u64| {
        s = s.wrapping_mul(6364136223846793005).wrapping_add(1);
        ((s >> 33) % m) as i32
    };
    for _ in 0..500 {
        let cons: Vec<(i32, i32)> = (0..1 + next(3))
            .map(|_| (next(20) - 10, next(20)))
            .collect();
        let v = next(30) - 15;
        let want = cons.iter().all(|&(l, h)| v >= l && v <= h);
        assert_eq!(passes(&cons, &prog(&[&push(v), &[0x15, HALT]])), want);
        assert_eq!(
            passes(&cons, &prog(&[&push(v), &push(1), &[0x16, HALT]])),
            want
        );
    }
}

#[test]
fn unfinished_or_impossible_programs_never_pass() {
    let c = [(0, 100)];
    assert!(!passes(&c, &[]));
    assert!(!passes(&c, &[PUSH, 1, 0])); // truncated operand
    assert!(!passes(&c, &push(1))); // no HALT
    assert!(!passes(&c, &[0x28, HALT])); // RET without a call
    assert!(!passes(&c, &[0x36, HALT])); // SnapVerify cannot verify
    assert!(!passes(&c, &[0x38, HALT])); // StreamCheck, no stream
                                         // EmitEvent(critical) in halt mode as the last instruction
    let p = prog(&[&push(2), &[0x2b], &push(3), &[0x2c, HALT]]);
    assert!(!passes(&c, &p));
    // a stream with values nobody checked
    let p = prog(&[&push(8), &[0x37], &push(999), &[0x38, 0x3a, HALT]]);
    assert!(!passes(&c, &p));
    // wrapped arithmetic must not slip into range
    let p = prog(&[
        &push(i32::MAX),
        &push(i32::MAX),
        &[0x09],
        &push(3),
        &[0x09, 0x15, HALT],
    ]);
    assert!(!passes(&c, &p));
}

#[test]
fn vector_values_are_not_truncated() {
    let mut p = Vec::new();
    for _ in 0..8 {
        p.extend(push(300));
    }
    p.extend(push(0));
    p.push(0x1f);
    p.extend([push(0), push(0), push(100)].concat());
    p.extend([0x21, HALT]);
    assert!(!passes(&[], &p));
}

#[test]
fn a_second_run_starts_clean() {
    let mut vm = FluxVM::new();
    vm.load_constraints(vec![Constraint::new(0, 10, "t")]);
    vm.load_bytecode(&[push(5), vec![0x15, 0x1e, HALT]].concat());
    assert!(vm.run().unwrap().pass);
    assert!(vm.run().unwrap().pass);
}

#[test]
fn too_many_pushed_values_are_an_error() {
    let mut vm = FluxVM::new();
    for _ in 0..300 {
        vm.push_value(1);
    }
    vm.load_bytecode(&[HALT]);
    assert!(vm.run().is_err());
}

#[test]
fn nan_bounds_and_empty_batches_are_not_a_pass() {
    assert!(JitChecker::from_pairs(&[(f64::NAN, f64::NAN)]).is_err());
    assert!(!ParallelBatch::new().dispatch().all_pass());
    let mut b = ParallelBatch::new();
    b.add(ConstraintCheck::new(1, 0, 2));
    assert!(b.dispatch().all_pass());
}

#[test]
fn ffi_batch_rejects_bad_sizes_and_flags_nan() {
    use flux_vm_v3::ffi::flux_check_batch;
    let lat = [f32::NAN, 0.0];
    let mut v = [9u8; 1];
    let call = |n, d, v: &mut [u8; 1]| unsafe {
        flux_check_batch(lat.as_ptr(), n, d, -1.0, 1.0, 10.0, 10.0, v.as_mut_ptr())
    };
    assert_eq!(call(-1, 2, &mut v), -1);
    assert_eq!(call(1, -2, &mut v), -1);
    assert_eq!(call(1, 0, &mut v), -1);
    assert_eq!(call(1, 2, &mut v), 0);
    assert_eq!(v[0], 1);
}

#[test]
fn stream_checks_are_recorded_in_the_hash_chain() {
    let root = |values: [i32; 2]| {
        let code = prog(&[
            &push(10),
            &[0x37],
            &push(values[0]),
            &[0x38],
            &push(values[1]),
            &[0x38],
            &push(100),
            &push(0),
            &[0x39, 0x29],
        ]);
        let mut vm = FluxVM::new();
        vm.load_bytecode(&code);
        assert!(vm.run().unwrap().pass);
        let cert = vm.proof_certificate().expect("a certificate");
        assert_eq!(cert.chain_length, 2);
        cert.root_hash
    };
    assert_ne!(root([5, 6]), root([5, 7]));
}
