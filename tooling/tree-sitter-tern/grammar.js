/**
 * Tree-sitter grammar for Tern (spec 05 §12-13). It is structural: a file is a sequence of
 * declarations, each headed by its keyword and holding tokens and balanced () [] {} groups.
 * That parses every valid model (the checker, not this grammar, decides validity) and gives
 * editors declarations, names, types, calls, literals and comments to highlight and fold.
 */
const DECL = ['tern', 'model', 'uses', 'import', 'calendar', 'time', 'unit', 'currency', 'dimension', 'relation',
  'version', 'input', 'measure', 'metric', 'check', 'fn', 'solve', 'source', 'statement', 'post', 'period_map', 'set'];
const KEYWORDS = ['if', 'then', 'elif', 'else', 'let', 'in', 'and', 'or', 'not', 'is', 'over', 'by', 'where', 'within',
  'sparse', 'for', 'as', 'as_recorded', 'order', 'limit', 'kind', 'horizon', 'opening', 'actuals_through', 'parent',
  'members', 'member', 'name', 'attribute', 'level', 'hierarchy', 'default', 'ordered', 'valid', 'from', 'to', 'via',
  'dr', 'cr', 'dims', 'split', 'line', 'subtotal', 'format', 'stock', 'flow', 'required', 'shared', 'round',
  'max_iter', 'tolerance', 'jacobi', 'pack', 'minor', 'query', 'blank', 'true', 'false'];
const TYPES = ['number', 'bool', 'text', 'date', 'period', 'timestamp', 'money', 'quantity', 'fx_rate'];

module.exports = grammar({
  name: 'tern',
  extras: $ => [/\s/, $.comment, $.block_comment],
  word: $ => $.identifier,

  rules: {
    source_file: $ => repeat($.declaration),

    declaration: $ => prec.right(seq(field('keyword', $.decl_keyword), repeat($._part))),

    decl_keyword: _ => choice(...DECL),

    _part: $ => choice($._token, $.group),

    group: $ => choice(
      seq('(', repeat(choice($._part, $.declaration)), ')'),
      seq('[', repeat(choice($._part, $.declaration)), ']'),
      seq('{', repeat(choice($._part, $.declaration)), '}'),
    ),

    _token: $ => choice($.keyword, $.type, $.call, $.identifier, $.quoted_name, $.string, $.number, $.date,
      $.period_literal, $.operator, $.punctuation),

    call: $ => prec(2, seq(field('function', $.identifier), $.arguments)),
    arguments: $ => seq(token.immediate('('), repeat(choice($._part, $.declaration)), ')'),

    keyword: _ => choice(...KEYWORDS),
    type: _ => choice(...TYPES),
    identifier: _ => /[A-Za-z_][A-Za-z0-9_]*/,
    quoted_name: _ => /`[^`\n]*`/,
    string: _ => /"([^"\\\n]|\\.)*"/,
    number: _ => /\d+(\.\d+)?%?/,
    date: _ => token(prec(2, /\d{4}-\d{2}-\d{2}/)),
    period_literal: _ => /@[A-Za-z0-9_.\-]+/,
    operator: _ => choice('??', '!=', '<=', '>=', '->', '+', '-', '*', '/', '^', '=', '<', '>', 'if?'),
    punctuation: _ => choice(',', ':', '.', '?'),

    comment: _ => token(seq('#', /[^\[\n][^\n]*|/)),
    block_comment: _ => token(seq('#[', /([^\]]|\][^#])*/, ']#')),
  },
});
