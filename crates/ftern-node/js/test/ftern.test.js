'use strict';
const test = require('node:test');
const assert = require('node:assert');
const fs = require('fs');
const os = require('os');
const path = require('path');
const ftern = require('..');

async function ws() {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'ftern-node-'));
  await ftern.init(path.join(dir, 'm'), 'retail');
  const w = await ftern.open(path.join(dir, 'plan.ftern'), { actor: 'node-test' });
  await w.loadModel(path.join(dir, 'm'));
  return { w, dir };
}

test('exact amounts, never numbers', async () => {
  const { w } = await ws();
  await w.write('Budget', 'Margin', { Category: 'Home' }, '0.41');
  const r = await w.query('query GrossMarginPct where Time = @FY26', { versions: ['Budget'] });
  assert.ok(typeof r.rows[0].GrossMarginPct === 'string');
  const s = await w.query('query sum(Sales over Region, Category) as S where Time = @2026-01', { versions: ['Budget'] });
  assert.ok(s.rows[0].S instanceof ftern.Money);
  assert.strictEqual(s.rows[0].S.currency, 'USD');
  assert.deepStrictEqual(JSON.parse(JSON.stringify(new ftern.Money('12.50', 'USD'))), { coef: '1250', scale: 2, ccy: 'USD' });
  await assert.rejects(() => w.write('Budget', 'Margin', { Category: 'Home' }, 0.4), TypeError);
});

test('statements tie and errors are structured', async () => {
  const { w } = await ws();
  const pp = await w.run('plan_postings_v1', { version: 'Budget', book: 'mgmt' });
  assert.ok(pp.identityOk);
  const bs = await w.run('balance_sheet_v1', { book: 'mgmt', period: '2026-12', version: 'Budget' });
  assert.ok(bs.identityOk);
  await assert.rejects(() => w.query('query Sales - Rent'), (e) => e instanceof ftern.FternError && e.code === 'FTERN_REPLICATE');
  assert.ok((await w.verify()) > 0);
});

test('functions, time travel and xlsx', async () => {
  const { w, dir } = await ws();
  assert.strictEqual(await w.defineFunction('fn twice(x: money<C>) -> money<C> = x + x'), 'twice');
  const t = await w.testFunction('twice(2.25 USD)');
  assert.strictEqual(t[0].result.toString(), '4.50 USD');
  const past = w.asRecorded('2000-01-01');
  assert.ok(past.readOnly);
  const f = path.join(dir, 'stores.xlsx');
  assert.strictEqual((await w.exportTemplate('Stores', 'Budget', f)).rows, 2);
  assert.strictEqual((await w.importFile(f)).cells, 24);
  assert.deepStrictEqual(ftern.templates().slice(0, 2), ['saas', 'retail']);
});
