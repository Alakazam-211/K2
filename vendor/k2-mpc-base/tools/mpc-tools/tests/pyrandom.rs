//! `pyrandom` against CPython's `random.Random`, from tests/data/pyrandom/pyrandom.tsv (Python's
//! own outputs on fixed seeds and a fixed call script): every call gives the same integer, or the
//! same float bit for bit.

mod common;
use common::*;

use mpc_tools::pyrandom::PyRandom;

const TABLE: &str = include_str!("data/pyrandom/pyrandom.tsv");

/// A float from Python's `float.hex()` (`0x1.8p-1`, `-0x0.0p+0`, `0x0.0p+0`).
fn from_hex(s: &str) -> f64 {
    let (neg, s) = match s.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, s),
    };
    let s = s.strip_prefix("0x").expect("float.hex starts 0x");
    let (mant, exp) = s.split_once('p').expect("float.hex has an exponent");
    let (int, frac) = mant.split_once('.').unwrap_or((mant, ""));
    let mut bits: u64 = u64::from_str_radix(int, 16).unwrap();
    for c in frac.chars() {
        bits = (bits << 4) | u64::from(c.to_digit(16).unwrap());
    }
    let e: i32 = exp.parse().unwrap();
    let v = bits as f64 * 2f64.powi(e - 4 * frac.len() as i32);
    if neg {
        -v
    } else {
        v
    }
}

fn ints(args: &str) -> Vec<i128> {
    args.split(' ').map(|a| a.parse().unwrap()).collect()
}

#[test]
fn every_call_gives_pythons_number() {
    let rows = rows(TABLE);
    let mut wrong = Vec::new();
    let mut rng: Option<(String, PyRandom)> = None;
    for (i, r) in rows.iter().enumerate() {
        let (seed, op, args, want) = (&r[0], r[1].as_str(), r[2].as_str(), &r[3]);
        if rng.as_ref().map(|(s, _)| s) != Some(seed) {
            rng = Some((seed.clone(), PyRandom::new(seed.parse().unwrap())));
        }
        let g = &mut rng.as_mut().unwrap().1;
        let got = match op {
            "random" => {
                let v = g.random();
                if v.to_bits() == from_hex(want).to_bits() {
                    continue;
                }
                format!("{v:e}")
            }
            "uniform" => {
                let a: Vec<f64> = args.split(' ').map(from_hex).collect();
                let v = g.uniform(a[0], a[1]);
                if v.to_bits() == from_hex(want).to_bits() {
                    continue;
                }
                format!("{v:e}")
            }
            "getrandbits" => g.getrandbits(args.parse().unwrap()).to_string(),
            "randbelow" => g.randbelow(ints(args)[0]).to_string(),
            "randrange1" => g.randrange(ints(args)[0]).to_string(),
            "randrange2" => {
                let a = ints(args);
                g.randrange2(a[0], a[1]).to_string()
            }
            "randrange3" => {
                let a = ints(args);
                g.randrange3(a[0], a[1], a[2]).to_string()
            }
            "randint" => {
                let a = ints(args);
                g.randint(a[0], a[1]).to_string()
            }
            "choice" => g.choice_index(args.parse().unwrap()).to_string(),
            other => panic!("row {i}: unknown op {other}"),
        };
        if got != *want {
            wrong.push(format!(
                "row {i}: seed {seed} {op}({args}): python {want}, rust {got}"
            ));
        }
    }
    report("pyrandom.tsv", rows.len(), 3000, wrong);
}

#[test]
fn hex_reader() {
    assert_eq!(from_hex("0x1.8000000000000p-1"), 0.75);
    assert_eq!(from_hex("-0x1.0000000000000p+1"), -2.0);
    assert_eq!(from_hex("0x0.0p+0"), 0.0);
}
