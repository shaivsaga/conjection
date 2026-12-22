//! The bullet graph scale of dashboard/app.js, checked in node.
#![forbid(unsafe_code)]

mod common;

use common::{cases, repo, run, Rng};
use std::process::Command;

const SEED: u64 = 0x5CA1E;

#[test]
fn scale_is_linear_with_the_target_at_target_pct() {
    if Command::new("node").arg("--version").output().is_err() {
        eprintln!("SKIPPED scale: node is not installed");
        return;
    }
    let count = cases(600);
    let mut rows = String::new();
    for case in 0..count {
        let mut rng = Rng::new(SEED, case as u64);
        let baseline = (rng.below(2_000_001) as f64 - 1_000_000.0) / 1000.0;
        // Even cases rise to the target, odd cases fall to it.
        let distance = 1.0 + rng.below(1_000_000) as f64 / 1000.0;
        let target = baseline + if case % 2 == 0 { distance } else { -distance };
        let value = baseline + (target - baseline) * (rng.below(3001) as f64 / 1000.0 - 1.0);
        let step = distance * (1 + rng.below(1000)) as f64 / 4000.0;
        rows += &format!("[{baseline},{target},{value},{step}],");
    }
    let app = std::fs::read_to_string(repo().join("dashboard/app.js")).unwrap();
    let script = format!(
        "{app}
const rows = [{rows}];
const bad = [];
rows.forEach(([b, t, v, step], i) => {{
  const fail = (why) => bad.push(`case ${{i}}: ${{why}} baseline=${{b}} target=${{t}} value=${{v}}`);
  const toward = Math.sign(t - b);
  const [a, c, d] = [v, v + toward * step, v + 2 * toward * step].map((x) => position(x, b, t));
  if (!(a < c && c < d)) fail('not monotone');
  // Lie factor: equal value steps give equal page steps, the size the scale promises.
  const expected = (step / Math.abs(t - b)) * TARGET_PCT;
  for (const got of [c - a, d - c]) if (Math.abs(got / expected - 1) > 1e-9) fail(`lie factor ${{got / expected}}`);
  if (Math.abs(position(t, b, t) - TARGET_PCT) > 1e-9) fail('target is not at TARGET_PCT');
  if (position(b, b, t) !== 0) fail('baseline is not at 0');
  if (Math.abs(v - t) > 1e-6 && (position(v, b, t) > TARGET_PCT) !== ((v - t) * toward > 0)) fail('wrong side of the tick');
}});
console.log(rows.length + ' ' + bad.length);
console.log(bad.slice(0, 5).join('\\n'));
"
    );
    let out = run(
        Command::new("node").args(["--input-type=module", "-"]),
        script.as_bytes(),
    );
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success() && text.starts_with(&format!("{count} 0\n")),
        "seed {SEED:#x}: {text}{}",
        String::from_utf8_lossy(&out.stderr)
    );
    println!("scale: {count} cases");
}
