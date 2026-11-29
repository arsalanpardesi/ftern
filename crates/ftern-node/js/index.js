'use strict';
// ftern for Node. Amounts are `Money` / `Quantity` objects holding the exact
// decimal as a string (with `coef` and `scale` for exact arithmetic via BigInt); a JS number
// never carries money. Every method returns a promise.
const path = require('path');
const native = require(process.env.FTERN_NATIVE || path.join(__dirname, 'ftern.node'));

class FternError extends Error {
  constructor(env) {
    super(`${env.code}: ${env.message}${env.fix ? ` (fix: ${env.fix})` : ''}`);
    this.code = env.code; this.fix = env.fix; this.cells = env.cells || []; this.envelope = env;
  }
}

class Money {
  constructor(amount, currency) { this.amount = amount; this.currency = currency; }
  get ccy() { return this.currency; }
  get scale() { const i = this.amount.indexOf('.'); return i < 0 ? 0 : this.amount.length - i - 1; }
  get coef() { return this.amount.replace('.', '').replace(/^(-?)0+(?=\d)/, '$1'); }
  toString() { return `${this.amount} ${this.currency}`; }
  toJSON() { return { coef: this.coef, scale: this.scale, ccy: this.currency }; }
}
class Quantity extends Money { get unit() { return this.currency; } }

function value(t) {
  if (typeof t !== 'string') return t;
  const m = /^(-?\d+(?:\.\d+)?)(?: (.+))?$/.exec(t);
  if (!m) return t;
  if (!m[2]) return m[1];                       // plain numbers stay exact strings
  return /^[A-Z]{3}(\/|$)/.test(m[2]) ? new Money(m[1], m[2]) : new Quantity(m[1], m[2]);
}
const convert = (o) => Array.isArray(o) ? o.map(convert)
  : (o && typeof o === 'object') ? Object.fromEntries(Object.entries(o).map(([k, v]) => [k, convert(v)])) : value(o);

function arg(v) {
  if (typeof v === 'number') {
    // Integers up to 2^53 are exact; anything else is a binary float and is refused.
    if (Number.isSafeInteger(v)) return v;
    throw new TypeError('JS numbers with fractions are not exact; pass a string such as "12.50"');
  }
  if (v instanceof Money) return v.amount;
  if (typeof v === 'bigint') return v.toString();
  if (Array.isArray(v)) return v.map(arg);
  if (v && typeof v === 'object') return Object.fromEntries(Object.entries(v).filter(([, x]) => x !== undefined).map(([k, x]) => [k, arg(x)]));
  return v;
}
function wrap(fn) {
  try { return fn(); } catch (e) {
    let env; try { env = JSON.parse(e.message); } catch { throw e; }
    throw new FternError(env);
  }
}

class Workspace {
  constructor(n) { this._n = n; }
  get modelHash() { return this._n.modelHash; }
  get readOnly() { return this._n.readOnly; }
  async call(verb, args = {}) {
    const r = JSON.parse(this._n.call(verb, JSON.stringify(arg(args))));
    if (!r.ok) throw new FternError(r.error || {});
    return r;
  }
  async loadModel(dir) {
    const r = JSON.parse(wrap(() => this._n.loadModel(dir)));
    if (!r.ok) throw new FternError(r.error || {});
    return r.summary.model_hash;
  }
  async query(text, { versions = [], asRecorded } = {}) {
    const r = await this.call('query', { query: text, versions, as_recorded: asRecorded, page_rows: 1000000 });
    return { columns: ['version', ...r.detail.columns], rows: convert(r.detail.first_page), cite: r.cite };
  }
  async write(version, input, cell, value, opts = {}) {
    const r = await this.call('write', { version, input, cell, value, mode: opts.mode || 'set', by: opts.by, dry_run: !!opts.dryRun, reason: opts.reason, preview: opts.preview });
    return convert({ summary: r.summary, changes: r.changes, preview: r.preview });
  }
  async run(operator, args = {}) {
    const r = await this.call('run', { operator, args });
    const s = r.summary;
    return { runId: s.run_id, identityOk: !!s.identity_ok, status: s.status, summary: convert(s),
      columns: r.detail.columns, rows: convert(r.detail.first_page) };
  }
  async postJournal(entries, { dryRun = false } = {}) {
    const r = await this.call('post', { entries: Array.isArray(entries) ? entries : [entries], dry_run: dryRun });
    return r.entry_ids || [];
  }
  async lockVersion(name) { return (await this.call('version', { action: 'lock', name })).summary.cells; }
  async sql(select) { const r = await this.call('sql', { sql: select }); return r.rows.map((row) => Object.fromEntries(r.columns.map((c, i) => [c, row[i]]))); }
  async verify() { return (await this.call('verify')).summary.events; }
  async defineFunction(source, description = '') {
    await this.call('function', { action: 'check', source });
    return (await this.call('function', { action: 'define', source, description })).summary.defined;
  }
  async testFunction(call, source) { return convert((await this.call('function', { action: 'test', call, source })).rows); }
  asRecorded(instant) { return new Workspace(wrap(() => this._n.asRecorded(instant))); }
  async importFile(file, mapping) { return JSON.parse(wrap(() => this._n.importFile(file, mapping))); }
  async exportQuery(text, file, versions = []) { return JSON.parse(wrap(() => this._n.exportQuery(text, versions, file))); }
  async exportStatement(operator, file, args = {}) { return JSON.parse(wrap(() => this._n.exportStatement(operator, JSON.stringify(arg(args)), file))); }
  async exportTemplate(input, version, file) { return JSON.parse(wrap(() => this._n.exportTemplate(input, version, file))); }
}

module.exports = {
  FternError, Money, Quantity, Workspace, value,
  open: async (p, { actor = 'node', readOnly = false } = {}) => new Workspace(wrap(() => native.Workspace.open(p, actor, readOnly))),
  memory: async ({ actor = 'node' } = {}) => new Workspace(wrap(() => native.Workspace.memory(actor))),
  init: async (dir, template = 'saas') => wrap(() => native.init(dir, template)),
  templates: () => wrap(() => native.templates()),
  addTemplate: async (name, dir, { description, replace = false } = {}) => wrap(() => native.addTemplate(name, dir, description, replace)),
  removeTemplate: async (name) => wrap(() => native.removeTemplate(name)),
  testTemplate: async (template) => JSON.parse(wrap(() => native.testTemplate(template))),
  specVersion: () => native.specVersion(),
};
