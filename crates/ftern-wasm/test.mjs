// Node smoke test of the generated package:
//   cargo build -p ftern-wasm --target wasm32-unknown-unknown --release
//   wasm-bindgen --target nodejs --out-dir <pkg> target/wasm32-unknown-unknown/release/ftern_wasm.wasm
//   FTERN_WASM_PKG=<pkg> node crates/ftern-wasm/test.mjs
import assert from 'node:assert';
import { createRequire } from 'node:module';
const require = createRequire(import.meta.url);
const w = require(process.env.FTERN_WASM_PKG + '/ftern_wasm.js');

const src = `tern 1.0
model w
calendar C = monthly(start: 2026-01-01, end: 2027-01-01)
time Time = C
dimension P { members ["a", "b"] }
version Plan kind budget
version Alt kind scenario parent Plan
input U: number over [P, Time] default 1
input R: money<USD> over [P] default 2.50 USD
measure Rev: money<USD> over [P, Time] = U * R
`;
assert.strictEqual(JSON.parse(w.check(JSON.stringify(src))).ok, true);
const bad = JSON.parse(w.check(JSON.stringify(src + 'measure Bad = Rev * Rev\n')));
assert.strictEqual(bad.code, 'FTERN_UNIT');
const m = new w.Model(JSON.stringify(src));
m.write(JSON.stringify({ version: 'Alt', input: 'U', cell: { P: 'a', Time: '2026-01' }, value: '4' }));
const q = JSON.parse(m.query('query Rev by P where Time = @2026-01', '["Alt"]'));
assert.strictEqual(q.rows[0].Rev, '10.00 USD');
assert.throws(() => m.write(JSON.stringify({ version: 'Alt', input: 'U', cell: { P: 'a', Time: '2026-01' }, value: 0.1 })));
assert.throws(() => m.query('query Nope', '[]'), (e) => JSON.parse(e.message).code === 'FTERN_NAME');
const v = JSON.parse(m.variance('Rev', 'Alt', 'Plan', 'P'));
assert.strictEqual(v.identity_ok, true);
assert.ok(JSON.parse(w.stdlib()).some((f) => f.name === 'collections_dso'));
console.log('ftern-wasm ok:', w.specVersion(), q.rows[0].Rev, v.summary.total_variance);
