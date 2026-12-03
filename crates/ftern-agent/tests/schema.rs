//! The verbs' argument schemas (spec 15 §2, §5): `tools/list` and `tools` advertise real
//! schemas. Each example is a call that works. Each required argument really is required.
//! The operator enum is the registry. The schemas add no way for data to leave the engine:
//! they are static, and the read-only tool list is unchanged.

use ftern::{OPERATORS, Workspace};
use ftern_agent::{Agent, VERBS, mcp, schema};
use serde_json::{Value as J, json};

/// The `saas` starter template, from the copy embedded in the `ftern` crate.
fn saas_files() -> Vec<(String, String)> {
    let (_, _, files) = ftern::templates::TEMPLATES.iter().find(|t| t.0 == "saas").unwrap();
    files.iter().map(|(p, c)| (p.to_string(), c.to_string())).collect()
}

fn saas() -> Agent {
    let mut ws = Workspace::memory().unwrap();
    ws.load_model(saas_files()).unwrap();
    Agent::new(ws, false)
}

fn example(verb: &str) -> J {
    schema::input_schema(verb).unwrap()["examples"][0].clone()
}

#[test]
fn every_verb_has_a_schema_whose_required_names_are_properties() {
    for (verb, _, _) in VERBS {
        let s = schema::input_schema(verb).unwrap_or_else(|| panic!("{verb} has no schema"));
        assert_eq!(s["type"], "object", "{verb}");
        let props = s["properties"].as_object().unwrap();
        for r in s["required"].as_array().unwrap() {
            assert!(props.contains_key(r.as_str().unwrap()), "{verb}: required {r} is not a property");
        }
        assert!(s["examples"][0].is_object(), "{verb}: no example");
    }
    assert!(schema::input_schema("no_such_verb").is_none());
}

#[test]
fn the_operator_enum_is_the_registry() {
    let s = schema::input_schema("run").unwrap();
    let listed: Vec<&str> = s["properties"]["operator"]["enum"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    let registry: Vec<&str> = OPERATORS.iter().map(|o| o.0).collect();
    assert_eq!(listed, registry);
    assert_eq!(listed.len(), 28);
}

#[test]
fn every_example_runs_on_the_saas_template() {
    let mut a = saas();
    let mut run_id = String::new();
    // In dependency order: `run` first, because `detail` and `lineage` need its run_id, and
    // `data` (period status) needs the book it posts to.
    let mut order: Vec<&str> = vec!["run"];
    order.extend(VERBS.iter().map(|v| v.0).filter(|v| *v != "run"));
    for verb in order {
        let mut args = example(verb);
        if matches!(verb, "detail" | "lineage") {
            args["run_id"] = json!(run_id);
        }
        if matches!(verb, "model_check" | "model_apply") {
            // The example's content is a placeholder; the call shape is what is tested.
            args["files"] = json!(saas_files().iter().map(|(p, c)| json!({"path": p, "content": c})).collect::<Vec<_>>());
        }
        if verb == "model_apply" {
            let c = a.call("model_check", &args);
            assert_eq!(c["summary"]["evaluates"], true, "model_check before model_apply: {}", c["scratch"]);
        }
        let r = a.call(verb, &args);
        assert_eq!(r["ok"], true, "{verb} example {args} failed: {r}");
        if verb == "run" {
            run_id = r["cite"]["run_id"].as_str().unwrap().to_string();
        }
    }
}

#[test]
fn every_required_argument_is_required() {
    for (verb, _, _) in VERBS {
        let s = schema::input_schema(verb).unwrap();
        for r in s["required"].as_array().unwrap() {
            let mut a = saas();
            let mut args = example(verb);
            args.as_object_mut().unwrap().remove(r.as_str().unwrap());
            let res = a.call(verb, &args);
            assert_eq!(res["ok"], false, "{verb} without {r} should fail: {res}");
        }
    }
}

#[test]
fn tools_list_carries_schemas_examples_and_the_operators() {
    let mut a = saas();
    let list = mcp::handle(&mut a, &json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"})).unwrap();
    let tools = list["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), VERBS.len());
    for t in tools {
        let name = t["name"].as_str().unwrap();
        let verb = name.strip_prefix("ftern_").unwrap();
        assert_eq!(t["inputSchema"], schema::input_schema(verb).unwrap(), "{name}");
        let desc = t["description"].as_str().unwrap();
        if !schema::input_schema(verb).unwrap()["properties"].as_object().unwrap().is_empty() {
            assert!(desc.contains("Example arguments: {"), "{name}: {desc}");
        }
    }
    let run = tools.iter().find(|t| t["name"] == "ftern_run").unwrap()["description"].as_str().unwrap();
    for (op, _, _) in OPERATORS {
        assert!(run.contains(op), "ftern_run does not name {op}");
    }
    let query = tools.iter().find(|t| t["name"] == "ftern_query").unwrap();
    assert!(
        query["inputSchema"]["properties"]["query"]["description"]
            .as_str()
            .unwrap()
            .contains("query Revenue by Product")
    );
    // The `tools` verb returns the same schemas.
    let cat = a.call("tools", &json!({}));
    for v in cat["verbs"].as_array().unwrap() {
        assert_eq!(v["input_schema"], schema::input_schema(v["name"].as_str().unwrap()).unwrap());
    }
}

#[test]
fn read_only_still_hides_the_writing_tools_and_refuses_example_writes() {
    let mut ro = Agent::new(saas().ws, true);
    let list = mcp::handle(&mut ro, &json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"})).unwrap();
    let names: Vec<&str> = list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    for hidden in ["ftern_hold", "ftern_version", "ftern_model_apply", "ftern_data"] {
        assert!(!names.contains(&hidden), "{hidden} is listed on a read-only server");
    }
    // The examples that write are refused read-only; the dry-run ones are not.
    for verb in ["hold", "version", "data", "run"] {
        let r = ro.call(verb, &example(verb));
        assert_eq!(r["error"]["code"], "FTERN_GUARD", "{verb}: {r}");
    }
    for verb in ["write", "post"] {
        assert_eq!(example(verb)["dry_run"], true, "{verb}'s example must be a dry run");
        assert_eq!(ro.call(verb, &example(verb))["ok"], true, "{verb} dry run read-only");
    }
}
