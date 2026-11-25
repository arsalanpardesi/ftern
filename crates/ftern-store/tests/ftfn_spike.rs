//! sql_pushdown_spec §4 / Q1–Q2: throughput of the ftern scalar functions on 10M rows.
//! Run with `cargo test --release -p ftern-store --test ftfn_spike -- --ignored --nocapture`.

use ftern_store::Store;
use std::time::Instant;

fn t(s: &Store, q: &str) -> u128 {
    let t = Instant::now();
    s.conn.execute_batch(q).unwrap();
    t.elapsed().as_millis()
}

#[test]
#[ignore]
fn spike_10m() {
    let s = Store::memory().unwrap();
    ftern_store::ftfn::register(&s.conn).unwrap();
    let n = 10_000_000;
    println!(
        "generate {}",
        t(
            &s,
            &format!(
                "CREATE TABLE staging.b AS SELECT range AS k, ((range % 997)::HUGEINT * 100) AS c1, 2::UTINYINT AS s1, 1250::HUGEINT AS c2, 2::UTINYINT AS s2 FROM range({n})"
            )
        )
    );
    println!(
        "plain mul-add {}",
        t(&s, "CREATE TABLE staging.p AS SELECT k, c1 * c2 + c1 AS m FROM staging.b")
    );
    println!(
        "to-struct only {}",
        t(&s, "CREATE TABLE staging.v AS SELECT k, ft_v(c1, s1) AS a, ft_v(c2, s2) AS b FROM staging.b")
    );
    println!(
        "ft_mul (struct in/out) {}",
        t(&s, "CREATE TABLE staging.m AS SELECT k, ft_mul(a, b) AS m FROM staging.v")
    );
    println!(
        "ft_add (struct in/out) {}",
        t(&s, "CREATE TABLE staging.a AS SELECT k, ft_add(a, b) AS m FROM staging.v")
    );
    println!(
        "ft_mul+ft_add, from pairs to pairs {}",
        t(
            &s,
            "CREATE TABLE staging.r AS SELECT k, ft_c(x) AS c, ft_s(x) AS s FROM (SELECT k, ft_add(ft_mul(ft_v(c1, s1), ft_v(c2, s2)), ft_v(c1, s1)) AS x FROM staging.b)"
        )
    );
    // Q2: two parallel columns vs the struct — the pair form is what the cache tables hold.
    println!(
        "group-by sum on pairs {}",
        t(
            &s,
            "CREATE TABLE staging.g AS SELECT k % 50400 AS g, max(s1) AS s, sum(c1) AS c FROM staging.b GROUP BY g"
        )
    );
    let chk: (String, String) = s
        .conn
        .query_row(
            "SELECT (SELECT c::VARCHAR FROM staging.r WHERE k = 12345), (SELECT s::VARCHAR FROM staging.r WHERE k = 12345)",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    println!("check k=12345: c={} s={}", chk.0, chk.1);
}

#[test]
fn hugeint_split_roundtrip() {
    let s = Store::memory().unwrap();
    ftern_store::ftfn::register(&s.conn).unwrap();
    for c in [
        "0",
        "1",
        "-1",
        "99999999999999999999999999999999999999",
        "-99999999999999999999999999999999999999",
        "18446744073709551616",
        "-18446744073709551617",
        "12345678901234567890123",
    ] {
        let back: String = s
            .conn
            .query_row(&format!("SELECT ft_c(ft_v({c}::HUGEINT, 3))::VARCHAR"), [], |r| r.get(0))
            .unwrap();
        assert_eq!(back, c);
    }
    let r: String = s
        .conn
        .query_row(
            "SELECT ft_c(ft_mul(ft_v(125, 2), ft_v(-3, 1)))::VARCHAR || '/' || ft_s(ft_mul(ft_v(125, 2), ft_v(-3, 1)))::VARCHAR",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(r, "-375/3");
    let blank: Option<String> = s
        .conn
        .query_row("SELECT ft_c(ft_add(ft_blank(), ft_blank()))::VARCHAR", [], |r| r.get(0))
        .unwrap();
    assert_eq!(blank, None);
    let e: bool = s.conn.query_row("SELECT ft_iserr(ft_div(ft_v(1, 0), ft_v(0, 0)))", [], |r| r.get(0)).unwrap();
    assert!(e);
}

#[test]
fn list_and_clamp_functions() {
    let s = Store::memory().unwrap();
    ftern_store::ftfn::register(&s.conn).unwrap();
    let q = |sql: &str| -> Option<String> { s.conn.query_row(&format!("SELECT ({sql})::VARCHAR"), [], |r| r.get(0)).unwrap() };
    assert_eq!(q("ft_c(ft_clamp(ft_int(5), ft_int(0), ft_int(10)))").as_deref(), Some("5"));
    assert_eq!(q("ft_c(ft_min_list(list_value(ft_int(5), ft_int(2))))").as_deref(), Some("2"));
    assert_eq!(q("ft_c(ft_coalesce(ft_blank(), ft_int(3)))").as_deref(), Some("3"));
    assert_eq!(q("ft_c(ft_add(ft_int(1), ft_int(2)))").as_deref(), Some("3"));
}

#[test]
fn ordered_window_list() {
    let s = Store::memory().unwrap();
    let r: String = s
        .conn
        .query_row(
            "SELECT string_agg(x::VARCHAR, ';' ORDER BY t) FROM (SELECT t, list(t ORDER BY t) OVER (PARTITION BY g ORDER BY t ROWS BETWEEN 2 PRECEDING AND CURRENT ROW) AS x FROM (SELECT (range * 7919) % 10 AS t, 1 AS g FROM range(10)))",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(r, "[0];[0, 1];[0, 1, 2];[1, 2, 3];[2, 3, 4];[3, 4, 5];[4, 5, 6];[5, 6, 7];[6, 7, 8];[7, 8, 9]");
}
