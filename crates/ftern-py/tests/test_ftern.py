"""Python binding tests: run with `python -m pytest crates/ftern-py/tests` after `maturin develop`."""
import os
import tempfile
from decimal import Decimal
from pathlib import Path

import pytest

import ftern


@pytest.fixture()
def ws(tmp_path):
    ftern.init(tmp_path / "m", "saas")
    w = ftern.open(tmp_path / "plan.ftern", actor="pytest")
    w.load_model(tmp_path / "m")
    return w


def test_templates_and_version():
    names = [t[0] for t in ftern.templates()]
    assert {"saas", "retail", "manufacturing", "lending", "energy"} <= set(names)
    assert ftern.spec_version().count(".") == 2


def test_exact_money_round_trip(ws):
    ws.write("Budget", "SeatPrice", {"Product": "Core"}, Decimal("10.125"))
    ws.write("Budget", "Seats", {"Product": "Core", "Time": "2026-01"}, "120")
    r = ws.query("query Revenue by Product where Time = @2026-01", versions=["Budget"])
    core = next(x for x in r if x["Product"] == "Core")
    assert core["Revenue"] == ftern.Money(Decimal("1215.000"), "USD")
    assert isinstance(core["Revenue"].amount, Decimal)
    with pytest.raises(TypeError):
        ws.write("Budget", "SeatPrice", {"Product": "Core"}, 10.1)


def test_errors_are_structured(ws):
    with pytest.raises(ftern.FternError) as e:
        ws.query("query Revenue - Payroll")
    assert e.value.code == "FTERN_REPLICATE"
    assert e.value.fix
    with pytest.raises(ftern.FternError) as e:
        ws.post_journal({"book": "mgmt", "entity": "US", "period": "2026-01", "currency": "USD",
                         "lines": [{"account": "1000", "debit": "5.00"}, {"account": "4000", "credit": "4.00"}]})
    assert e.value.code == "FTERN_UNBALANCED"


def test_three_statements(ws):
    ws.post_journal({"book": "mgmt", "entity": "US", "period": "2026-01", "currency": "USD",
                     "lines": [{"account": "1000", "debit": "10000.00"}, {"account": "3000", "credit": "10000.00"}]})
    pp = ws.run("plan_postings_v1", version="Budget", book="mgmt")
    assert pp.identity_ok
    bs = ws.run("balance_sheet_v1", book="mgmt", period="2026-12", version="Budget")
    assert bs.identity_ok and isinstance(bs.summary["assets"], ftern.Money)
    assert bs.detail() and bs.run_id.startswith("R")
    assert ws.verify() > 0


def test_functions_and_time_travel(ws):
    name = ws.define_function("fn twice(x: money<C>) -> money<C> = x + x", "doubles an amount")
    assert name == "twice"
    assert ws.test_function("twice(21.50 USD)")[0]["result"] == ftern.Money(Decimal("43.00"), "USD")
    past = ws.as_recorded("2000-01-01")
    assert past.read_only
    with pytest.raises(ftern.FternError):
        past.query("query Revenue")


def test_xlsx_round_trip(ws, tmp_path):
    p = tmp_path / "seats.xlsx"
    info = ws.export_template("Seats", "Budget", p)
    assert info["rows"] == 2 and p.exists()
    assert ws.import_file(p)["cells"] == 24
    q = tmp_path / "q.xlsx"
    assert ws.export_query("query Revenue by Product where Time = @FY26", q, versions=["Budget"])["rows"] == 2


def test_pandas_optional(ws):
    pd = pytest.importorskip("pandas")
    df = ws.query("query Seats by Product, Time where Time in @FY26.Q1", versions=["Budget"]).to_pandas()
    assert len(df) == 6 and isinstance(df["Seats"].iloc[0], Decimal)


def test_user_templates(tmp_path, monkeypatch):
    monkeypatch.setenv("FTERN_TEMPLATES", str(tmp_path / "lib"))
    model = tmp_path / "model"
    ftern.init(model, "retail")
    (model / "plan.ftern").write_text("left behind")
    path = ftern.add_template("house", model, description="House model")
    assert ("house", "House model") in ftern.templates()
    passed, _warnings = ftern.test_template("house")
    assert any(p.startswith("evaluates") for p in passed)
    files = ftern.init(tmp_path / "m1", "house")
    assert sorted(os.path.basename(f) for f in files) == ["functions.tern", "model.tern"]
    with pytest.raises(ftern.FternError):
        ftern.add_template("saas", model)
    assert ftern.remove_template("house") == path
    assert "house" not in [t[0] for t in ftern.templates()]


def test_run_detail_pages_beyond_the_first_page(tmp_path):
    # Integers cross the binding as strings; offset and limit must still be honoured.
    ftern.init(tmp_path / "m", "saas")
    w = ftern.memory()
    w.load_model(tmp_path / "m")
    run = w.run("plan_postings_v1", version="Budget", book="mgmt")
    every = run.detail(limit=1000)
    assert len(every) > 60
    assert len(run.detail(limit=10)) == 10
    assert run.detail(offset=50, limit=1000) == every[50:]
    assert len(w.sql("SELECT unnest(generate_series(1, 300)) AS n", limit=250)) == 250


def test_default_calc_backend_is_auto(ws):
    assert ws.calc_backend == ("auto", 10_000)
    ws.use_calc_backend("native")
    assert ws.calc_backend == ("native", 10_000)
    ws.set_calc_backend("auto", 5_000)
    assert ws.calc_backend == ("auto", 5_000)


def test_arrow_stream_roundtrip_without_optional_deps(ws):
    stream = ws.query_stream("query Revenue, Seats by Product where Time = @2026-01", versions=["Budget"])
    assert stream.num_rows == 2
    assert stream.column_names == ["version", "Product", "Revenue", "Seats"]
    # Zero-copy PyCapsule import directly from ArrowStream into staging.*
    n = ws.import_arrow(stream, "staging.rev_snapshot")
    assert n == 2
    rows = ws.sql("SELECT Product, Revenue::VARCHAR AS rev FROM staging.rev_snapshot ORDER BY Product")
    assert len(rows) == 2
    assert rows[0]["Product"] == "Core"
    assert ws.verify() > 0


def test_arrow_pyarrow_optional(ws):
    pa = pytest.importorskip("pyarrow")
    tbl = ws.query_arrow("query Revenue by Product where Time = @2026-01", versions=["Budget"])
    assert tbl.num_rows == 2
    assert pa.types.is_decimal128(tbl.schema.field("Revenue").type)
    assert tbl.schema.field("Revenue").metadata.get(b"ftern:currency") == b"USD"
    assert ws.import_arrow(tbl, "staging.from_pa") == 2


def test_arrow_polars_optional(ws):
    pl = pytest.importorskip("polars")
    df = ws.query_polars("query Revenue by Product where Time = @2026-01", versions=["Budget"])
    assert df.height == 2
    assert isinstance(df.schema["Revenue"], pl.Decimal)
    assert ws.import_arrow(df, "staging.from_pl") == 2
