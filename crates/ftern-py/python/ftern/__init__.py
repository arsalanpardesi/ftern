"""ftern for Python (spec 14 §2).

    import ftern
    ws = ftern.open("plan.ftern")              # or ftern.memory()
    ws.load_model("model/")
    ws.write("Budget", "Seats", {"Product": "Core", "Time": "2026-01"}, "120")
    r = ws.query("query Revenue by Product where Time = @FY26", versions=["Budget"])
    r.rows[0]["Revenue"]                       # Money(amount=Decimal('43200.00'), currency='USD')
    run = ws.run("balance_sheet_v1", book="mgmt", period="2026-12", version="Budget")
    run.identity_ok, run.summary["assets"]

Amounts are exact: money is `ftern.Money` (a `decimal.Decimal` and a currency), quantities
are `ftern.Quantity`, plain numbers are `Decimal`. Floats are refused as inputs; convert
with `Decimal(str(x))` if you really mean the float's digits.

Every method maps onto one agent verb, so Python, the CLI, MCP and HTTP behave the same.
"""

from __future__ import annotations

import json
import os
from decimal import Decimal, InvalidOperation
from typing import Any, Dict, Iterable, List, NamedTuple, Optional, Sequence, Tuple, Union

from . import _ftern

__all__ = [
    "ArrowStream", "FternError", "Money", "Quantity", "Workspace", "QueryResult", "Run",
    "open", "memory", "init", "templates", "add_template", "remove_template", "test_template", "spec_version", "value",
]

ArrowStream = _ftern.ArrowStream


class FternError(Exception):
    """An ftern error. `code` is the FTERN_* code; `fix` says what to do about it."""

    def __init__(self, envelope: Dict[str, Any]):
        self.envelope = envelope
        self.code: str = envelope.get("code", "FTERN_INTERNAL")
        self.message: str = envelope.get("message", "")
        self.fix: Optional[str] = envelope.get("fix")
        self.cells: List[str] = envelope.get("cells") or []
        super().__init__(f"{self.code}: {self.message}" + (f" (fix: {self.fix})" if self.fix else ""))


class Money(NamedTuple):
    amount: Decimal
    currency: str

    def __str__(self) -> str:
        return f"{self.amount} {self.currency}"


class Quantity(NamedTuple):
    amount: Decimal
    unit: str

    def __str__(self) -> str:
        return f"{self.amount} {self.unit}"


def value(text: Any) -> Any:
    """Turn ftern's canonical text (`"1200.00 USD"`, `"40 seat"`, `"0.25"`) into Python."""
    if not isinstance(text, str):
        return text
    head, _, tail = text.partition(" ")
    try:
        amount = Decimal(head)
    except InvalidOperation:
        return text
    if not tail:
        return amount
    if len(tail) == 3 and tail.isalpha() and tail.isupper():
        return Money(amount, tail)
    if "/" in tail and tail[:3].isalpha() and tail[:3].isupper():
        return Money(amount, tail)  # a rate such as USD/seat keeps its unit in the currency
    return Quantity(amount, tail)


def _arg(v: Any) -> Any:
    if isinstance(v, float):
        raise TypeError("floats are not exact; pass a Decimal or a string such as '12.50'")
    if isinstance(v, (Money, Quantity)):
        return str(v.amount)
    if isinstance(v, Decimal):
        return str(v)
    if isinstance(v, bool) or v is None:
        return v
    if isinstance(v, int):
        return str(v)
    if isinstance(v, dict):
        return {k: _arg(x) for k, x in v.items()}
    if isinstance(v, (list, tuple)):
        return [_arg(x) for x in v]
    return v


def _convert(obj: Any) -> Any:
    if isinstance(obj, dict):
        return {k: _convert(v) for k, v in obj.items()}
    if isinstance(obj, list):
        return [_convert(v) for v in obj]
    return value(obj)


class QueryResult:
    """Rows of a Tern query: one dict per output cell, with `version` and dimension keys."""

    def __init__(self, reply: Dict[str, Any]):
        detail = reply.get("detail", {})
        self.columns: List[str] = ["version"] + list(detail.get("columns", []))
        self.rows: List[Dict[str, Any]] = [_convert(r) for r in detail.get("first_page", [])]
        self.cite: Dict[str, Any] = reply.get("cite", {})

    def __iter__(self):
        return iter(self.rows)

    def __len__(self) -> int:
        return len(self.rows)

    def __repr__(self) -> str:
        return f"QueryResult({len(self.rows)} rows, columns={self.columns})"

    def to_pandas(self, money_as: str = "decimal"):
        """A pandas DataFrame. `money_as="decimal"` (default) keeps Decimal amounts;
        `"triple"` adds a currency/unit column per measure; `"float"` is display only."""
        import pandas as pd  # optional dependency: pip install ftern[pandas]

        out = []
        for r in self.rows:
            row = {}
            for k, v in r.items():
                if isinstance(v, (Money, Quantity)):
                    if money_as == "float":
                        row[k] = float(v.amount)
                    else:
                        row[k] = v.amount
                    if money_as == "triple":
                        row[k + "_unit"] = v[1]
                else:
                    row[k] = v
            out.append(row)
        if money_as == "float":
            import warnings

            warnings.warn("float amounts are for display only; ftern's numbers are exact decimals")
        return pd.DataFrame(out, columns=None if out else self.columns)


class Run:
    """An operator run: `summary`, `identity_ok`, `status`, `run_id`, paged `detail()`."""

    def __init__(self, ws: "Workspace", reply: Dict[str, Any]):
        self._ws = ws
        self.reply = reply
        s = reply.get("summary", {})
        self.summary: Dict[str, Any] = _convert(s)
        self.run_id: str = reply.get("cite", {}).get("run_id", s.get("run_id", ""))
        self.identity_ok: bool = bool(s.get("identity_ok", False))
        self.status: str = s.get("status", "")
        d = reply.get("detail", {})
        self.columns: List[str] = list(d.get("columns", []))
        self.first_page: List[Dict[str, Any]] = [
            dict(zip(self.columns, _convert(row))) if isinstance(row, list) else _convert(row) for row in d.get("first_page", [])
        ]

    def detail(self, offset: int = 0, limit: int = 1000) -> List[Dict[str, Any]]:
        rows = self._ws.call("detail", run_id=self.run_id, offset=offset, limit=limit)["rows"]
        return [dict(zip(self.columns, _convert(r))) for r in rows]

    def lineage(self, key: Optional[str] = None) -> List[Dict[str, Any]]:
        return _convert(self._ws.call("lineage", run_id=self.run_id, key=key)["rows"])

    def to_stream(self) -> "ArrowStream":
        """All detail rows of this run as a zero-copy Arrow PyCapsule stream."""
        return self._ws._native(self._ws._w.run_arrow, self.run_id, self.columns)

    def to_arrow(self):
        """All detail rows of this run as a zero-copy `pyarrow.Table` (exact `decimal128`)."""
        import pyarrow as pa  # optional dependency

        return pa.table(self.to_stream())

    def to_polars(self):
        """All detail rows of this run as a zero-copy `polars.DataFrame` (exact `Decimal`)."""
        import polars as pl  # optional dependency

        return pl.from_arrow(self.to_stream())

    def __repr__(self) -> str:
        return f"Run({self.run_id}, identity_ok={self.identity_ok}, status={self.status!r})"


class Workspace:
    """A `.ftern` workspace. Use `ftern.open(path)` or `ftern.memory()`."""

    def __init__(self, native: Any):
        self._w = native

    # -- low level ---------------------------------------------------------------------
    def call(self, verb: str, **args: Any) -> Dict[str, Any]:
        """Call any agent verb; raises FternError when the reply is not ok."""
        reply = json.loads(self._w.call(verb, json.dumps(_arg({k: v for k, v in args.items() if v is not None}))))
        if not reply.get("ok"):
            raise FternError(reply.get("error", {}))
        return reply

    def _native(self, fn, *a):
        try:
            return fn(*a)
        except _ftern.FternError as e:
            raise FternError(json.loads(e.args[0])) from None

    @property
    def model_hash(self) -> Optional[str]:
        return self._w.model_hash

    @property
    def read_only(self) -> bool:
        return self._w.read_only

    # -- model -------------------------------------------------------------------------
    def load_model(self, model: Union[str, os.PathLike, Sequence[tuple]]) -> str:
        """Load a model directory, or `[(path, source), …]`. Returns the model hash."""
        if isinstance(model, (str, os.PathLike)):
            reply = json.loads(self._native(self._w.load_model, os.fspath(model)))
        else:
            reply = json.loads(self._native(self._w.load_model_files, json.dumps([list(f) for f in model])))
        if not reply.get("ok"):
            raise FternError(reply.get("error", {}))
        return reply["summary"]["model_hash"]

    def orient(self) -> Dict[str, Any]:
        return self.call("orient")

    def describe(self, name: str) -> Dict[str, Any]:
        return self.call("describe", name=name)

    def members(self, dim: str, search: Optional[str] = None) -> List[Dict[str, Any]]:
        return self.call("members", dim=dim, search=search, limit=500)["members"]

    # -- reads -------------------------------------------------------------------------
    def query(self, text: str, versions: Optional[Iterable[str]] = None, as_recorded: Optional[str] = None) -> QueryResult:
        return QueryResult(self.call("query", query=text, versions=list(versions or []), as_recorded=as_recorded, page_rows=1_000_000))

    def query_stream(
        self,
        text: str,
        versions: Optional[Iterable[str]] = None,
        as_recorded: Optional[str] = None,
        money_as: str = "decimal",
    ) -> "ArrowStream":
        """Run a Tern query and return a zero-copy Arrow PyCapsule stream (`__arrow_c_stream__`).
        `money_as="decimal"` (default) uses exact `Decimal128(38, scale)` with currency/unit
        field metadata; `"triple"` adds `<col>_unit`; `"text"` keeps canonical strings."""
        return self._native(self._w.query_arrow, text, list(versions or []), as_recorded, money_as)

    def query_arrow(
        self,
        text: str,
        versions: Optional[Iterable[str]] = None,
        as_recorded: Optional[str] = None,
        money_as: str = "decimal",
    ):
        """Run a Tern query and return a zero-copy `pyarrow.Table` (exact `decimal128`)."""
        import pyarrow as pa  # optional dependency

        return pa.table(self.query_stream(text, versions=versions, as_recorded=as_recorded, money_as=money_as))

    def query_polars(
        self,
        text: str,
        versions: Optional[Iterable[str]] = None,
        as_recorded: Optional[str] = None,
        money_as: str = "decimal",
    ):
        """Run a Tern query and return a zero-copy `polars.DataFrame` (exact `Decimal`)."""
        import polars as pl  # optional dependency

        return pl.from_arrow(self.query_stream(text, versions=versions, as_recorded=as_recorded, money_as=money_as))

    def explain(self, measure: str, cell: Dict[str, str], version: Optional[str] = None, depth: int = 2) -> Dict[str, Any]:
        return _convert(self.call("explain", measure=measure, cell=cell, version=version, depth=depth))

    def diff(
        self,
        left: str,
        right: Optional[str] = None,
        as_recorded_left: Optional[str] = None,
        as_recorded_right: Optional[str] = None,
        limit: int = 100,
    ) -> Dict[str, Any]:
        """Compare two versions (`left` vs `right`) or two `as_recorded` instants."""
        return _convert(
            self.call(
                "diff",
                left=left,
                right=right,
                as_recorded_left=as_recorded_left,
                as_recorded_right=as_recorded_right,
                limit=limit,
            )
        )

    def sql(self, select: str, limit: int = 1000) -> List[Dict[str, Any]]:
        r = self.call("sql", sql=select, limit=limit)
        return [dict(zip(r["columns"], row)) for row in r["rows"]]

    def verify(self) -> int:
        return self.call("verify")["summary"]["events"]

    def as_recorded(self, instant: str) -> "Workspace":
        """A read-only view of the workspace as it had been recorded at `instant` (UTC)."""
        return Workspace(self._native(self._w.as_recorded, instant))

    # -- writes ------------------------------------------------------------------------
    def write(self, version: str, input: str, cell: Dict[str, str], value: Any = None, mode: str = "set",
              by: Optional[str] = None, dry_run: bool = False, reason: Optional[str] = None,
              preview: Optional[List[str]] = None, via: Optional[str] = None) -> Dict[str, Any]:
        """Write an input: mode is set, spread, adjust, clear or breakback."""
        r = self.call("write", version=version, input=input, cell=cell, value=value, mode=mode, by=by,
                      dry_run=dry_run, reason=reason, preview=preview, via=via)
        return _convert({"summary": r["summary"], "changes": r.get("changes", []), "preview": r.get("preview", [])})

    def spread(self, version: str, input: str, cell: Dict[str, str], total: Any, by: str = "even", **kw) -> Dict[str, Any]:
        return self.write(version, input, cell, total, mode="spread", by=by, **kw)

    def hold(self, version: str, input: str, cell: Dict[str, str], held: bool = True) -> int:
        return self.call("hold", version=version, input=input, cell=cell, held=held)["cells"]

    def post_journal(self, entries: Union[Dict[str, Any], List[Dict[str, Any]]], dry_run: bool = False) -> List[str]:
        """Post one or more journal entries (all or none). Returns the entry ids."""
        if isinstance(entries, dict):
            entries = [entries]
        r = self.call("post", entries=entries, dry_run=dry_run)
        return r.get("entry_ids", [])

    def create_version(self, name: str, kind: str = "scenario", parent: Optional[str] = None) -> None:
        self.call("version", action="create", name=name, kind=kind, parent=parent)

    def lock_version(self, name: str) -> int:
        return self.call("version", action="lock", name=name)["summary"]["cells"]

    def data(self, kind: str, **args: Any) -> int:
        """Reference data: members, relation, rates, ownership, account_map, trial_balance,
        period_status (see the `data` verb)."""
        return self.call("data", kind=kind, **args)["summary"]["rows"]

    # -- operators ---------------------------------------------------------------------
    def run(self, operator: str, **args: Any) -> Run:
        return Run(self, self.call("run", operator=operator, args=args))

    def tools(self) -> Dict[str, Any]:
        return self.call("tools")

    # -- functions (spec 05 §4.9) ---------------------------------------------------------
    def functions(self, builtins: bool = False) -> Dict[str, Any]:
        return self.call("function", action="list", builtins=builtins)

    def define_function(self, source: str, description: str = "") -> str:
        self.call("function", action="check", source=source)
        return self.call("function", action="define", source=source, description=description)["summary"]["defined"]

    def test_function(self, call: str, source: Optional[str] = None, version: Optional[str] = None) -> List[Dict[str, Any]]:
        return _convert(self.call("function", action="test", call=call, source=source, version=version)["rows"])

    def remove_function(self, name: str) -> None:
        self.call("function", action="remove", name=name)

    # -- files (host only) -------------------------------------------------------------
    def import_file(self, path: Union[str, os.PathLike], mapping: Optional[str] = None) -> Dict[str, Any]:
        """Import xlsx/csv through a TOML mapping (text), or an ftern input template."""
        return json.loads(self._native(self._w.import_file, os.fspath(path), mapping))

    def export_query(self, text: str, path: Union[str, os.PathLike], versions: Optional[Iterable[str]] = None) -> Dict[str, Any]:
        return json.loads(self._native(self._w.export_query, text, list(versions or []), os.fspath(path)))

    def export_statement(self, operator: str, path: Union[str, os.PathLike], **args: Any) -> Dict[str, Any]:
        return json.loads(self._native(self._w.export_statement, operator, json.dumps(_arg(args)), os.fspath(path)))

    def export_template(self, input: str, version: str, path: Union[str, os.PathLike]) -> Dict[str, Any]:
        return json.loads(self._native(self._w.export_template, input, version, os.fspath(path)))

    def export_parquet(self, directory: Union[str, os.PathLike]) -> int:
        return self._native(self._w.export_parquet, os.fspath(directory))

    def import_arrow(self, table: Any, into: str) -> int:
        """Bulk-import an Arrow-compatible table (Polars DataFrame, PyArrow Table/RecordBatch,
        DuckDB relation, or ArrowStream) into `staging.<table>` (host only). Returns row count."""
        return self._native(self._w.import_arrow, table, into)

    @property
    def calc_backend(self) -> Tuple[str, int]:
        """Current `(calc_backend, pushdown_min_rows)`."""
        return self._w.calc_backend

    def set_calc_backend(self, mode: str, min_rows: int = 10_000) -> None:
        """Set and persist the workspace calculation backend (`"auto"`, `"native"`, `"shadow"`)."""
        self._native(self._w.set_calc_backend, mode, min_rows)

    def use_calc_backend(self, mode: str, min_rows: int = 10_000) -> None:
        """Override the calculation backend for this session only."""
        self._native(self._w.use_calc_backend, mode, min_rows)

    def __repr__(self) -> str:
        return f"<ftern.Workspace model={self.model_hash and self.model_hash[:12]} read_only={self.read_only}>"


def open(path: Union[str, os.PathLike], actor: str = "python", read_only: bool = False) -> Workspace:  # noqa: A001
    try:
        return Workspace(_ftern.Workspace.open(os.fspath(path), actor, read_only))
    except _ftern.FternError as e:
        raise FternError(json.loads(e.args[0])) from None


def memory(actor: str = "python") -> Workspace:
    return Workspace(_ftern.Workspace.memory(actor))


def _call(f, *args):
    try:
        return f(*args)
    except _ftern.FternError as e:
        raise FternError(json.loads(e.args[0])) from None


def init(directory: Union[str, os.PathLike], template: str = "saas") -> List[str]:
    """Write a template into a directory: a built-in name (see `templates()`), a template in
    your library, or a path to a template directory."""
    return _call(_ftern.init, os.fspath(directory), os.fspath(template))


def templates() -> List[tuple]:
    """`[(name, description), …]`: the built-in templates, then your library's."""
    return _call(_ftern.templates)


def add_template(name: str, directory: Union[str, os.PathLike], description: Optional[str] = None,
                 replace: bool = False) -> str:
    """Add a model directory to your template library (`$FTERN_TEMPLATES`, else
    `~/.config/ftern/templates`). The model must type-check. Returns the template's path."""
    return _call(_ftern.add_template, name, os.fspath(directory), description, replace)


def remove_template(name: str) -> str:
    """Remove a template from your library. Built-in templates cannot be removed."""
    return _call(_ftern.remove_template, name)


def test_template(template: Union[str, os.PathLike]) -> Tuple[List[str], List[str]]:
    """Load a template in memory, evaluate every version and run its tie test. Returns
    `(passed, warnings)`; raises `FternError` on the first failure."""
    return _call(_ftern.test_template, os.fspath(template))


def spec_version() -> str:
    return _ftern.spec_version()
