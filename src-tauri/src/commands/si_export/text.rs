//! The text files of an SI export (ADR-021 B12 amendment, items 5, 6 and 8): `INDEX.csv`,
//! `JOB_INFO.txt`, the xyz files of `SI_geometries/` and `README.txt`. Pure: facts in, text out.
//!
//! One rendering of each value, shared by the three files that carry it: a number is Rust's
//! shortest round-trip form (`{}` of `f64`), a NULL is an empty field (`NA` on an xyz line 2) —
//! never `0`. `INDEX.csv` alone guards its free-text fields against spreadsheet formulas
//! ([`formula_guard`]); `JOB_INFO.txt` and the xyz are plain text.

use crate::commands::reparse::StaleReason;
use crate::commands::si_export::plan::JobFacts;

/// The `INDEX.csv` header, exactly (item 5). `JOB_INFO.txt` uses the same keys in the same order.
pub const INDEX_COLUMNS: [&str; 19] = [
    "code",
    "job_id",
    "title",
    "group",
    "status",
    "method",
    "E_Eh",
    "G_Eh",
    "H_Eh",
    "ZPE_Eh",
    "T_K",
    "n_imag",
    "converged",
    "constrained",
    "kind",
    "created_utc",
    "completed_utc",
    "path",
    "files",
];

/// The free-text columns `INDEX.csv` guards: `title`, `group`, `method` (item 5).
pub const GUARDED_COLUMNS: [usize; 3] = [2, 3, 5];

/// The UTF-8 byte-order mark `INDEX.csv` starts with.
pub const BOM: char = '\u{feff}';

/// A number as every SI file writes it: Rust's shortest round-trip form.
pub fn number(x: f64) -> String {
    format!("{x}")
}

/// An optional value as an `INDEX.csv` / `JOB_INFO.txt` field: empty when absent, never `0`.
fn field<T: ToString>(value: Option<T>) -> String {
    value.map(|v| v.to_string()).unwrap_or_default()
}

fn opt_number(x: Option<f64>) -> String {
    x.map(number).unwrap_or_default()
}

/// The 19 values of a job's row, unguarded, in [`INDEX_COLUMNS`] order (item 5). `files` is the count
/// of ORCA artifacts copied into the job's directory (`None` when it has none).
pub fn row_values(facts: &JobFacts, files: Option<usize>) -> [String; 19] {
    [
        field(facts.code.as_ref()),
        facts.job_id.clone(),
        facts.title.clone(),
        facts.group(),
        facts.status.clone(),
        facts.method.clone(),
        opt_number(facts.e_eh),
        opt_number(facts.g_eh),
        opt_number(facts.h_eh),
        opt_number(facts.zpe_eh),
        opt_number(facts.t_k),
        field(facts.n_imag),
        field(facts.converged),
        facts.constrained.to_string(),
        field(facts.kind.map(|k| k.as_str())),
        facts.created_utc.clone(),
        field(facts.completed_utc.as_ref()),
        field(facts.placement.dir()),
        field(files),
    ]
}

/// Spreadsheet formula injection (item 5): a free-text field starting with `=` `+` `-` `@` or `'` is
/// prefixed with one `'` (guarding `'` too keeps the rule reversible: strip one leading `'`).
pub fn formula_guard(text: &str) -> String {
    if text.starts_with(['=', '+', '-', '@', '\'']) {
        format!("'{text}")
    } else {
        text.to_string()
    }
}

/// An RFC 4180 field: quoted when it holds `,` `"` CR or LF, a `"` doubled.
fn csv_field(text: &str) -> String {
    if text.contains([',', '"', '\r', '\n']) {
        format!("\"{}\"", text.replace('"', "\"\""))
    } else {
        text.to_string()
    }
}

fn csv_record(fields: impl IntoIterator<Item = String>) -> String {
    let mut record = fields.into_iter().map(|f| csv_field(&f)).collect::<Vec<_>>().join(",");
    record.push_str("\r\n");
    record
}

/// `INDEX.csv` (item 5): a BOM, the header, one record per row (the rows already in folder order),
/// RFC 4180, every record ended by CRLF, the guarded columns guarded.
pub fn index_csv(rows: &[[String; 19]]) -> String {
    let mut text = String::new();
    text.push(BOM);
    text.push_str(&csv_record(INDEX_COLUMNS.iter().map(|c| c.to_string())));
    for row in rows {
        text.push_str(&csv_record(row.iter().enumerate().map(|(i, v)| if GUARDED_COLUMNS.contains(&i) { formula_guard(v) } else { v.clone() })));
    }
    text
}

/// A `JOB_INFO.txt` value on one line: `\` → `\\`, CR → `\r`, LF → `\n` (a title or a group name may
/// hold a line break; one `key: value` per line stays readable and reversible).
pub fn escape_line_value(value: &str) -> String {
    value.replace('\\', "\\\\").replace('\r', "\\r").replace('\n', "\\n")
}

/// The inverse of [`escape_line_value`]; `None` for a `\` followed by anything else.
pub fn unescape_line_value(value: &str) -> Option<String> {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next()? {
            '\\' => out.push('\\'),
            'r' => out.push('\r'),
            'n' => out.push('\n'),
            _ => return None,
        }
    }
    Some(out)
}

/// `JOB_INFO.txt` (item 8): one `key: value` line per [`INDEX_COLUMNS`] key, the same values and
/// formatting as the job's INDEX row (unguarded — this is plain text), LF line ends.
pub fn job_info(values: &[String; 19]) -> String {
    INDEX_COLUMNS.iter().zip(values).map(|(key, value)| format!("{key}: {}\n", escape_line_value(value))).collect()
}

/// An optional value on an xyz line 2: `NA` when absent.
fn or_na(value: Option<String>) -> String {
    value.unwrap_or_else(|| "NA".to_string())
}

/// An xyz's line 2 (item 6): `{code} job:{uuid} (Å) kind={kind} constrained={true|false}
/// E_Eh={…|NA} G_Eh={…|NA} n_imag={…|NA}`.
pub fn xyz_line2(facts: &JobFacts) -> String {
    format!(
        "{} job:{} (Å) kind={} constrained={} E_Eh={} G_Eh={} n_imag={}",
        field(facts.code.as_ref()),
        facts.job_id,
        or_na(facts.kind.map(|k| k.as_str().to_string())),
        facts.constrained,
        or_na(facts.e_eh.map(number)),
        or_na(facts.g_eh.map(number)),
        or_na(facts.n_imag.map(|n| n.to_string())),
    )
}

/// The xyz of a qualifying job (item 6): the atom count, line 2, then `{element} {x:.8} {y:.8} {z:.8}`
/// per atom in Å — the stored `final_geometry`, unconverted. `None` for a job that does not qualify.
pub fn xyz_text(facts: &JobFacts) -> Option<String> {
    let (geometry, _) = facts.geometry.as_ref()?;
    let mut text = format!("{}\n{}\n", geometry.elements.len(), xyz_line2(facts));
    for (element, [x, y, z]) in geometry.elements.iter().zip(&geometry.xyz_angstrom) {
        text.push_str(&format!("{element} {x:.8} {y:.8} {z:.8}\n"));
    }
    Some(text)
}

/// The stale-reason spelling of the README list (the serde names of [`StaleReason`]).
pub fn stale_reason_text(reason: StaleReason) -> &'static str {
    match reason {
        StaleReason::OldParserVersion => "old_parser_version",
        StaleReason::ParseFailed => "parse_failed",
    }
}

/// The `G_Eh` sentence, verbatim (item 8). No claim about qRRHO, its cut-off or the pressure.
pub const G_SENTENCE: &str = "`G_Eh` is ORCA's `freeEnergyG` from the last `$THERMOCHEMISTRY_Energies` block of \
`input.property.txt`, at `T_K`. OrcaStudio applies no correction of its own; which reference state ORCA's value \
refers to is not stated here.";

/// The `kind` caveat, verbatim (item 6).
pub const KIND_CAVEAT: &str =
    "kind is the search requested, not verified — check n_imag; geometries with constrained=true are not stationary points";

/// The heading of the stale list (item 6, MED-4).
pub const STALE_HEADING: &str = "Not assessed for SI_geometries (results from an older parser)";

/// `README.txt` (item 8): the layout, the columns and their units, what `E_Eh` is per job type, the
/// code rule, `kind`, `G_Eh`; with `allow_stale`, the stale jobs that have no xyz, by code and reason.
pub fn readme(root_name: &str, exported_at: &str, stale_without_geometry: &[(String, StaleReason)]) -> String {
    let mut text = format!(
        "OrcaStudio SI export\n\
         ====================\n\
         \n\
         Exported group: {root_name}\n\
         Exported at (UTC): {exported_at}\n\
         \n\
         Layout\n\
         ------\n\
         INDEX.csv       one row per calculation (drafts excluded), in folder order\n\
         manifest.json   the machine-readable record (manifest_version 2), drafts included\n\
         SI_geometries/  one .xyz per calculation whose optimised geometry qualifies (below)\n\
         <group>/        one directory per group, nested as the group tree, named after the group\n\
         \x20               (transliterated to ASCII, at most 60 characters; -2, -3, ... when two\n\
         \x20               sibling names collide). In it, the group's own calculations, each in\n\
         \x20               CODE_title_jobid8/ (the code, the title, the first 8 characters of the job\n\
         \x20               id) with its ORCA artifacts and JOB_INFO.txt. The .gbw, the densities and\n\
         \x20               the cubes are not copied; manifest.json lists them as omitted.\n\
         A calculation still queued or running, and one without a job directory, has a code and an\n\
         INDEX.csv row but no directory.\n\
         \n\
         Folder order: the group tree from the exported group; inside a group, its own calculations\n\
         (by creation time) before its sub-groups (by name).\n\
         \n\
         Codes\n\
         -----\n\
         Every calculation has a code PREFIX-NNN (for example E2-034; wider above 999). A code is\n\
         assigned once, by the first SI export that includes the calculation, and never changes and\n\
         is never reused, even when the calculation is moved to another group or deleted: it names a\n\
         calculation, not a folder. If the OrcaStudio database is restored from a backup older than\n\
         the latest SI export, the codes assigned since are not in it: re-seed it from the latest\n\
         exported INDEX.csv (\"Import codes from INDEX.csv\") before the next export.\n\
         \n\
         INDEX.csv\n\
         ---------\n\
         UTF-8 with a byte-order mark, RFC 4180 (a field holding a comma, a quote or a line break is\n\
         quoted), CRLF line ends. A title, group or method starting with = + - @ or ' is prefixed with\n\
         one ' so that a spreadsheet does not read it as a formula; numbers are never prefixed. An\n\
         empty field means the value is not known, never zero. Numbers are written in the shortest\n\
         form that reads back to the same double-precision value.\n\
         \n\
         code           the calculation's code\n\
         job_id         OrcaStudio's job id (a UUID)\n\
         title          the job title\n\
         group          the group path from the exported group, joined by \" / \"\n\
         status         the job status at export: queued, running, cancelling, completed, parsed,\n\
         \x20              failed, cancelled or lost\n\
         method         every \"!\" line of the ORCA input, without the \"!\", joined by one space\n\
         E_Eh           the energy, hartree (Eh) — what it is per job type: below\n\
         G_Eh           the Gibbs free energy, Eh — below\n\
         H_Eh           the enthalpy, Eh\n\
         ZPE_Eh         the zero-point energy, Eh\n\
         T_K            the temperature of the thermochemistry, kelvin\n\
         n_imag         the number of imaginary frequencies (empty: no frequency calculation)\n\
         converged      true / false: the optimisation converged, as OrcaStudio's parser recorded it;\n\
         \x20              empty when the job is not a single optimisation or has no parsed results\n\
         constrained    true when the input's %geom block has a Constraints block\n\
         kind           ts / min for a calculation in SI_geometries, else empty (below)\n\
         created_utc    when the job was created (UTC)\n\
         completed_utc  when OrcaStudio saw the job finish (UTC)\n\
         path           the job's directory relative to this folder; empty when it has none\n\
         files          the number of ORCA artifacts copied into it (JOB_INFO.txt not counted)\n\
         \n\
         What E_Eh is, per job type: for an optimisation, the energy of its final geometry; for a\n\
         single point or a frequency-only job, the energy of its geometry; for a NEB, the energy of\n\
         the located transition state; for a 1-D relaxed scan, the energy of the last scan point;\n\
         empty for a 2-D scan, GOAT and SOLVATOR.\n\
         \n\
         {G_SENTENCE}\n\
         \n\
         JOB_INFO.txt\n\
         ------------\n\
         In each job directory: one \"key: value\" line per INDEX.csv column, the same values (not\n\
         formula-guarded). A line break inside a value is written \\n, a backslash \\\\.\n\
         \n\
         SI_geometries\n\
         -------------\n\
         One CODE_title_jobid.xyz per calculation whose status is parsed, whose optimisation\n\
         converged, that has a final geometry, and that is not an IRC, MD, scan, NEB or GOAT run.\n\
         The coordinates are the stored final geometry, in Å. Line 2:\n\
         CODE job:UUID (Å) kind=ts|min constrained=true|false E_Eh=... G_Eh=... n_imag=...\n\
         (NA = not known). kind=ts when the input asked for OptTS, else min.\n\
         {KIND_CAVEAT}\n"
    );
    if !stale_without_geometry.is_empty() {
        text.push_str(&format!("\n{STALE_HEADING}\n{}\n", "-".repeat(STALE_HEADING.chars().count())));
        text.push_str(
            "These calculations' results were stored by an older parser (or their last parse failed), so\n\
             their convergence verdict was not re-assessed; they have no .xyz here. Re-parse them in\n\
             OrcaStudio and export again to assess them.\n",
        );
        for (code, reason) in stale_without_geometry {
            text.push_str(&format!("{code}  {}\n", stale_reason_text(*reason)));
        }
    }
    text
}
