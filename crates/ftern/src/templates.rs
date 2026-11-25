//! Sector starter models (`ftern init --template`, `ftern.init()` in the bindings).

/// Starter models by sector: `(name, description, [(file, source)])`. Each one is tested end
/// to end (crates/ftern/tests/templates.rs): it loads, evaluates on its default assumptions,
/// and its plan postings give a balance sheet that balances.
/// `(file name, source)`.
pub type TemplateFiles = &'static [(&'static str, &'static str)];

pub const TEMPLATES: &[(&str, &str, TemplateFiles)] = &[
    (
        "saas",
        "Subscription software: seats x price, payroll, capex, ARR KPIs",
        &[
            ("model.tern", include_str!("../../../examples/saas/model.tern")),
            ("functions.tern", include_str!("../../../examples/saas/functions.tern")),
        ],
    ),
    (
        "retail",
        "Stores x sales per store by category, margin, inventory days, wages and rent",
        &[
            ("model.tern", include_str!("../../../examples/retail/model.tern")),
            ("functions.tern", include_str!("../../../examples/retail/functions.tern")),
        ],
    ),
    (
        "manufacturing",
        "Volume x price, bill of materials, labor hours, overhead absorption, capacity",
        &[
            ("model.tern", include_str!("../../../examples/manufacturing/model.tern")),
            ("functions.tern", include_str!("../../../examples/manufacturing/functions.tern")),
        ],
    ),
    (
        "services",
        "Professional services: headcount x utilization x bill rate, bonuses, receivable days",
        &[
            ("model.tern", include_str!("../../../examples/services/model.tern")),
            ("functions.tern", include_str!("../../../examples/services/functions.tern")),
        ],
    ),
    (
        "real_estate",
        "Area x occupancy x rent, property costs, NOI, mortgage interest, cap-rate value",
        &[
            ("model.tern", include_str!("../../../examples/real_estate/model.tern")),
            ("functions.tern", include_str!("../../../examples/real_estate/functions.tern")),
        ],
    ),
    (
        "lending",
        "A loan book roll-forward, yields, cost of funds, provisions, net interest margin",
        &[
            ("model.tern", include_str!("../../../examples/lending/model.tern")),
            ("functions.tern", include_str!("../../../examples/lending/functions.tern")),
        ],
    ),
    (
        "healthcare",
        "Visits x payer mix x reimbursement, price concessions, staffing, claims days",
        &[
            ("model.tern", include_str!("../../../examples/healthcare/model.tern")),
            ("functions.tern", include_str!("../../../examples/healthcare/functions.tern")),
        ],
    ),
    (
        "energy",
        "Power generation: MW x capacity factor x hours x price, O&M, depreciation",
        &[
            ("model.tern", include_str!("../../../examples/energy/model.tern")),
            ("functions.tern", include_str!("../../../examples/energy/functions.tern")),
        ],
    ),
];

/// Write a template into `dir`. Refuses to overwrite an existing file.
pub fn write_template(name: &str, dir: &str) -> crate::Result<Vec<String>> {
    use ftern_types::{Code, Error};
    let (_, _, files) = TEMPLATES.iter().find(|t| t.0 == name).ok_or_else(|| {
        Error::new(
            Code::Name,
            format!(
                "unknown template {name}; one of {}",
                TEMPLATES.iter().map(|t| t.0).collect::<Vec<_>>().join(", ")
            ),
        )
    })?;
    std::fs::create_dir_all(dir).map_err(|e| Error::new(Code::Io, e.to_string()))?;
    for (f, _) in *files {
        let p = std::path::Path::new(dir).join(f);
        if p.exists() {
            return Err(Error::new(Code::Io, format!("{} already exists", p.display())));
        }
    }
    let mut out = vec![];
    for (f, src) in *files {
        let p = std::path::Path::new(dir).join(f);
        std::fs::write(&p, src).map_err(|e| Error::new(Code::Io, e.to_string()))?;
        out.push(p.display().to_string());
    }
    Ok(out)
}
