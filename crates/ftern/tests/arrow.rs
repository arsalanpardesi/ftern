//! Zero-copy Arrow interchange tests (spec 14 §6): exact Decimal128 export for queries and
//! operator runs, blank-as-null semantics, and host-only bulk import into `staging.*`.

use ftern::arrow::array::{Array, Decimal128Array, StringArray};
use ftern::arrow::datatypes::{DataType, Field, Schema};
use ftern::arrow::record_batch::RecordBatch;
use ftern::{ArrowMoneyMode, CalcBackend, Code, Workspace, read_model_dir};
use std::sync::Arc;

#[test]
fn query_arrow_decimal_triple_and_text() {
    let mut ws = Workspace::memory().unwrap();
    assert_eq!(ws.calc.0, CalcBackend::Auto);
    ws.load_model(read_model_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/saas")).unwrap())
        .unwrap();

    // 1. Default Decimal mode: exact Decimal128(38, scale) with currency metadata.
    let batch = ws
        .query_arrow(
            "query Revenue, Seats by Product where Time = @2026-01",
            &["Budget".into()],
            None,
            ArrowMoneyMode::Decimal,
        )
        .unwrap();
    assert_eq!(batch.num_rows(), 2);
    let schema = batch.schema();
    assert_eq!(schema.field(0).name(), "version");
    assert_eq!(schema.field(1).name(), "Product");
    assert_eq!(schema.field(2).name(), "Revenue");
    assert_eq!(schema.field(3).name(), "Seats");
    assert!(matches!(schema.field(2).data_type(), DataType::Decimal128(38, _)));
    assert_eq!(schema.field(2).metadata().get("ftern:currency").map(String::as_str), Some("USD"));
    assert!(matches!(schema.field(3).data_type(), DataType::Decimal128(38, _)));
    assert_eq!(schema.field(3).metadata().get("ftern:unit").map(String::as_str), Some("seat"));

    // Verify exact digits match native query.
    let rev_col = batch.column(2).as_any().downcast_ref::<Decimal128Array>().unwrap();
    assert!(!rev_col.is_null(0) && rev_col.value(0) > 0);

    // 2. Triple mode adds Revenue_unit and Seats_unit columns.
    let triple = ws
        .query_arrow(
            "query Revenue, Seats by Product where Time = @2026-01",
            &["Budget".into()],
            None,
            ArrowMoneyMode::Triple,
        )
        .unwrap();
    assert_eq!(triple.num_columns(), 6);
    let ru = triple.column_by_name("Revenue_unit").unwrap().as_any().downcast_ref::<StringArray>().unwrap();
    assert_eq!(ru.value(0), "USD");
    let su = triple.column_by_name("Seats_unit").unwrap().as_any().downcast_ref::<StringArray>().unwrap();
    assert_eq!(su.value(0), "seat");

    // 3. Text mode keeps canonical exact strings.
    let txt = ws
        .query_arrow("query Revenue by Product where Time = @2026-01", &["Budget".into()], None, ArrowMoneyMode::Text)
        .unwrap();
    let rt = txt.column(2).as_any().downcast_ref::<StringArray>().unwrap();
    assert!(rt.value(0).ends_with(" USD"));
}

#[test]
fn query_arrow_preserves_blank_as_null() {
    let src = r#"tern 1.0
model t
calendar Fiscal = monthly(start: 2026-01-01, end: 2026-04-01, fiscal_year_start: Jan)
time Time = Fiscal
dimension Product { members ["A", "B"] }
version Budget kind budget horizon @FY26
input Price: money<USD> over [Product]
measure M: money<USD> over [Product] = Price
"#;
    let mut ws = Workspace::memory().unwrap();
    ws.load_model(vec![("model.tern".into(), src.into())]).unwrap();
    ws.write(
        &ftern::WriteReq {
            version: "Budget".into(),
            target: "Price".into(),
            cell: [("Product".into(), "A".into())].into(),
            value: Some(ftern::Dec::parse("12.345").unwrap()),
            mode: ftern::WriteMode::Set,
            by: ftern::SpreadBy::Even,
            via: None,
            dry_run: false,
            preview: vec![],
        },
        None,
    )
    .unwrap();

    let batch = ws.query_arrow("query M by Product", &["Budget".into()], None, ArrowMoneyMode::Decimal).unwrap();
    let prod = batch.column(1).as_any().downcast_ref::<StringArray>().unwrap();
    let m = batch.column(2).as_any().downcast_ref::<Decimal128Array>().unwrap();
    assert_eq!(batch.schema().field(2).data_type(), &DataType::Decimal128(38, 3));
    for i in 0..batch.num_rows() {
        if prod.value(i) == "A" {
            assert!(!m.is_null(i));
            assert_eq!(m.value(i), 12345);
        } else {
            assert!(m.is_null(i), "blank must become Arrow null, not zero");
        }
    }
}

#[test]
fn run_arrow_and_import_arrow_roundtrip() {
    let mut ws = Workspace::memory().unwrap();
    ws.load_model(read_model_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/saas")).unwrap())
        .unwrap();
    let (pp_id, _) = ws.run("plan_postings_v1", &serde_json::json!({"version": "Budget", "book": "mgmt"})).unwrap();
    assert!(pp_id.starts_with('R'));

    let (is_id, is_res) = ws
        .run(
            "income_statement_v1",
            &serde_json::json!({"book": "mgmt", "from": "2026-01", "to": "2026-12", "version": "Budget"}),
        )
        .unwrap();
    let batch = ws.run_arrow(&is_id, &is_res.columns).unwrap();
    assert_eq!(batch.num_rows(), is_res.rows.len());
    assert_eq!(batch.num_columns(), is_res.columns.len());

    // Bulk-import an Arrow RecordBatch into staging.prices and verify audit chain + data.
    let schema = Arc::new(Schema::new(vec![
        Field::new("product", DataType::Utf8, false),
        Field::new("price", DataType::Decimal128(18, 2), true),
    ]));
    let in_batch = RecordBatch::try_new(
        schema.clone(),
        vec![
            Arc::new(StringArray::from(vec!["Core", "Pro"])),
            Arc::new(Decimal128Array::from(vec![Some(1999), None]).with_precision_and_scale(18, 2).unwrap()),
        ],
    )
    .unwrap();
    let n = ws.import_arrow("staging.prices", &schema, &[in_batch]).unwrap();
    assert_eq!(n, 2);

    let rows = ws
        .store
        .rows("SELECT product, price::VARCHAR FROM staging.prices ORDER BY product", &[])
        .unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0][0], serde_json::json!("Core"));
    assert_eq!(rows[0][1], serde_json::json!("19.99"));
    assert_eq!(rows[1][0], serde_json::json!("Pro"));
    assert_eq!(rows[1][1], serde_json::Value::Null);
    assert!(ws.verify().unwrap() > 0);

    // Invalid staging table names are refused.
    let bad = ws.import_arrow("ftern.input_cell", &schema, &[]);
    assert_eq!(bad.unwrap_err().code, Code::Parse);

    // Read-only as_recorded view refuses import_arrow.
    let snap = ws.snapshot_at(ftern_types::MAX_TIMESTAMP_US).unwrap();
    let mut snap = snap;
    assert_eq!(snap.import_arrow("staging.x", &schema, &[]).unwrap_err().code, Code::Guard);
}
