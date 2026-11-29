#!/usr/bin/env python3
"""Rebuild the small extracts in data/ from the Charles River Home Furnishings dataset.

The notebook needs two things the trial balance report alone cannot give:

1. The opening balance entry and the year-end close entries. The report nets the
   opening balances into January 2024, and the close entries into each December. On accounts that post on both sides they cannot be
   separated from December's own activity. The source's journal has them as 1 opening entry
   and 6 close entries (two per year).
2. Units sold by product line, so revenue can be split into volume and price.

Both come from the dataset's published release, which is CC BY-SA 4.0 (see data/README.md):

    gh release download v2027.1 --repo mmcodesso/CharlesRiver_Database --pattern CharlesRiver_csv.zip
    unzip CharlesRiver_csv.zip -d CharlesRiver_csv
    python3 notebooks/trial-balance/extract_source_data.py CharlesRiver_csv

It reads only, writes only data/opening_balance_entry.csv,
data/year_end_close_entries.csv and data/sales_volume_by_month.csv, and checks that the GL reproduces
data/trial-balance-by-period.csv to the cent before writing anything.
"""
import collections
import csv
import pathlib
import sys
from decimal import Decimal as D

HERE = pathlib.Path(__file__).resolve().parent
DATA = HERE / "data"
PRODUCT_BY_ACCOUNT = {
    "4010": "Furniture",
    "4020": "Lighting",
    "4030": "Textiles",
    "4040": "Accessories",
    "4080": "DesignServices",
}


def rows(src, table):
    with open(src / f"{table}.csv", newline="") as f:
        yield from csv.DictReader(f)


def main(src):
    src = pathlib.Path(src)
    account = {r["AccountID"]: r["AccountNumber"] for r in rows(src, "Account")}
    journal = {r["EntryNumber"]: r["EntryType"] for r in rows(src, "JournalEntry")}
    close_entries = {n: t for n, t in journal.items() if t.startswith("Year-End Close")}
    opening_entries = {n for n, t in journal.items() if t == "Opening"}
    invoice_qty = {r["SalesInvoiceLineID"]: D(r["Quantity"]) for r in rows(src, "SalesInvoiceLine")}

    tb = collections.defaultdict(lambda: [D(0), D(0)])
    closes = []
    opening = []
    volume = collections.defaultdict(lambda: [D(0), D(0)])
    for r in rows(src, "GLEntry"):
        a = account[r["AccountID"]]
        y, p = r["FiscalYear"], r["FiscalPeriod"]
        dr, cr = D(r["Debit"]), D(r["Credit"])
        tb[(y, p, a)][0] += dr
        tb[(y, p, a)][1] += cr
        if r["VoucherType"] == "JournalEntry" and r["VoucherNumber"] in opening_entries:
            opening.append((r["PostingDate"], r["VoucherNumber"], a, dr, cr))
        if r["VoucherType"] == "JournalEntry" and r["VoucherNumber"] in close_entries:
            closes.append((y, p, r["VoucherNumber"], close_entries[r["VoucherNumber"]], a, dr, cr))
        elif a in PRODUCT_BY_ACCOUNT and r["VoucherType"] == "SalesInvoice":
            line = str(int(float(r["SourceLineID"])))
            v = volume[(y, p, PRODUCT_BY_ACCOUNT[a], a)]
            v[0] += invoice_qty[line]
            v[1] += cr - dr

    # The release must be the same data as the trial balance in this folder.
    q = lambda x: x.quantize(D("0.01"))
    with open(DATA / "trial-balance-by-period.csv", newline="") as f:
        report = {(r["FiscalYear"], r["FiscalPeriod"], r["AccountNumber"]): (D(r["DebitAmount"]), D(r["CreditAmount"])) for r in csv.DictReader(f)}
    mismatched = [k for k in set(tb) | set(report) if tuple(map(q, tb.get(k, (D(0), D(0))))) != tuple(map(q, report.get(k, (D(0), D(0)))))]
    if mismatched:
        sys.exit(f"the release does not reproduce trial-balance-by-period.csv ({len(mismatched)} account-periods differ); nothing written")

    key = lambda t: (int(t[0]), int(t[1]))
    with open(DATA / "opening_balance_entry.csv", "w", newline="") as f:
        w = csv.writer(f, lineterminator="\n")
        w.writerow(["PostingDate", "EntryNumber", "AccountNumber", "Debit", "Credit"])
        for d, n, a, dr, cr in sorted(opening, key=lambda o: o[2]):
            w.writerow([d, n, a, f"{q(dr)}", f"{q(cr)}"])
    with open(DATA / "year_end_close_entries.csv", "w", newline="") as f:
        w = csv.writer(f, lineterminator="\n")
        w.writerow(["FiscalYear", "FiscalPeriod", "EntryNumber", "EntryType", "AccountNumber", "Debit", "Credit"])
        for y, p, n, t, a, dr, cr in sorted(closes, key=lambda c: (key(c), c[2], c[4])):
            w.writerow([y, p, n, t, a, f"{q(dr)}", f"{q(cr)}"])
    with open(DATA / "sales_volume_by_month.csv", "w", newline="") as f:
        w = csv.writer(f, lineterminator="\n")
        w.writerow(["FiscalYear", "FiscalPeriod", "Product", "RevenueAccount", "Units", "UnitOfMeasure", "NetSales"])
        for (y, p, prod, a), (units, sales) in sorted(volume.items(), key=lambda kv: (key(kv[0]), kv[0][2])):
            uom = "hours" if prod == "DesignServices" else "units"
            w.writerow([y, p, prod, a, f"{units.quantize(D('0.01'))}", uom, f"{q(sales)}"])
    print(f"checked {len(report)} account-periods against the release: all match")
    print(f"wrote {len(opening)} opening lines, {len(closes)} close lines and {len(volume)} product-months to {DATA.relative_to(HERE.parents[1])}")


if __name__ == "__main__":
    if len(sys.argv) != 2:
        sys.exit(__doc__)
    main(sys.argv[1])
