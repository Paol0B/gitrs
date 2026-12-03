//! `.gitlab-ci.yml` loading and validation for the supported subset (SPEC §11.3).
//! Anything outside the subset is an error that names the keyword, never silently ignored.

use std::collections::{HashMap, HashSet};

use serde_json::{Map, Value};

use super::rules;

type Obj = Map<String, Value>;

#[derive(Debug, Clone, PartialEq)]
pub struct Var {
    pub key: String,
    pub value: String,
    pub raw: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum When {
    OnSuccess,
    OnFailure,
    Always,
    Manual,
}

impl When {
    pub fn as_str(&self) -> &'static str {
        match self {
            When::OnSuccess => "on_success",
            When::OnFailure => "on_failure",
            When::Always => "always",
            When::Manual => "manual",
        }
    }

    fn parse(s: &str) -> Option<When> {
        [When::OnSuccess, When::OnFailure, When::Always, When::Manual]
            .into_iter()
            .find(|w| w.as_str() == s)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ImageDef {
    pub name: String,
    pub alias: Option<String>,
    pub entrypoint: Option<Vec<String>>,
    pub command: Option<Vec<String>>,
    pub variables: Vec<Var>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Need {
    pub job: String,
    pub artifacts: bool,
    pub optional: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ArtifactsDef {
    pub name: Option<String>,
    pub paths: Vec<String>,
    pub exclude: Vec<String>,
    pub when: String,
    pub expire_in: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CacheDef {
    pub key: String,
    pub paths: Vec<String>,
    pub policy: String,
    pub when: String,
    pub untracked: bool,
    pub fallback_keys: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct JobDef {
    pub name: String,
    pub stage: String,
    pub stage_idx: usize,
    pub image: Option<ImageDef>,
    pub services: Vec<ImageDef>,
    pub before_script: Vec<String>,
    pub script: Vec<String>,
    pub after_script: Vec<String>,
    /// Job-level only, after default/extends merge.
    pub variables: Vec<Var>,
    pub tags: Vec<String>,
    pub when: When,
    pub allow_failure: bool,
    /// None = plain stage ordering; Some(vec![]) = may start immediately.
    pub needs: Option<Vec<Need>>,
    /// None = default behaviour.
    pub dependencies: Option<Vec<String>>,
    pub timeout_secs: Option<u64>,
    pub retry: u32,
    pub artifacts: Option<ArtifactsDef>,
    pub cache: Vec<CacheDef>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PipelineDef {
    pub stages: Vec<String>,
    pub variables: Vec<Var>,
    /// Sorted by stage, then name.
    pub jobs: Vec<JobDef>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ParseOutcome {
    Pipeline(PipelineDef),
    /// `workflow:rules` decided not to create a pipeline.
    Filtered,
}

const MAX_FILE_BYTES: usize = 1 << 20;
const MAX_TOTAL_BYTES: usize = 4 << 20;
const MAX_INCLUDES: usize = 20;
const MAX_EXTENDS_DEPTH: usize = 11;
/// Bounds the copies made by `extends`/`default`, which the YAML budget cannot see.
const MAX_EXPANDED_NODES: usize = 200_000;
const TOP_UNSUPPORTED: &[&str] = &[
    "image",
    "services",
    "cache",
    "before_script",
    "after_script",
    "types",
    "pages",
    "spec",
];
const JOB_KEYS: &[&str] = &[
    "stage",
    "image",
    "services",
    "script",
    "before_script",
    "after_script",
    "variables",
    "tags",
    "when",
    "allow_failure",
    "needs",
    "dependencies",
    "timeout",
    "retry",
    "extends",
    "rules",
    "artifacts",
    "cache",
];
const DEFAULT_KEYS: &[&str] = &[
    "image",
    "services",
    "before_script",
    "after_script",
    "tags",
    "timeout",
    "retry",
    "cache",
    "artifacts",
];

struct Rule {
    cond: Option<String>,
    when: Option<String>,
}

/// `vars`: predefined + project + pipeline variables available to `rules:if` (later entries win).
/// `load_local`: returns the content of a repository file for `include:local` (path as written,
/// leading '/' allowed) or an error text.
pub fn parse(
    yaml: &str,
    vars: &[(String, String)],
    load_local: &mut dyn FnMut(&str) -> Result<String, String>,
) -> Result<ParseOutcome, String> {
    let mut counts = (0, yaml.len());
    let doc = expand(load(yaml, ".gitlab-ci.yml")?, load_local, &mut counts)?;

    let mut stages = vec!["build".to_string(), "test".into(), "deploy".into()];
    let (mut globals, mut default, mut workflow) = (vec![], Obj::new(), None);
    let mut raw = Obj::new();
    for (k, v) in doc {
        match k.as_str() {
            "stages" => stages = strings(&v, "stages")?,
            "variables" => globals = variables(&v, "variables", true)?,
            "default" => {
                default = obj(&v, "default")?.clone();
                check_keys(&default, DEFAULT_KEYS, "default", "")?;
            }
            "workflow" => {
                let w = obj(&v, "workflow")?;
                check_keys(w, &["rules"], "workflow", "workflow:")?;
                workflow = w
                    .get("rules")
                    .map(|r| parse_rules(r, "workflow", &["always", "never"]))
                    .transpose()?;
            }
            _ if TOP_UNSUPPORTED.contains(&k.as_str()) => {
                return Err(format!("unsupported top-level keyword: {k}"));
            }
            _ => {
                raw.insert(k, v);
            }
        }
    }
    // `.pre` is always first and `.post` always last.
    let mut all = vec![".pre".to_string()];
    for s in stages {
        if s != ".pre" && s != ".post" && !all.contains(&s) {
            all.push(s);
        }
    }
    all.push(".post".into());

    let mut ext = Extends {
        raw: &raw,
        memo: HashMap::new(),
        stack: vec![],
        left: MAX_EXPANDED_NODES,
    };
    let mut cands = vec![];
    for (name, v) in &raw {
        if name.starts_with('.') {
            continue; // hidden: template only, may hold any value
        }
        if !v.is_object() {
            return Err(format!("jobs:{name} config should be a hash"));
        }
        ext.resolve(name)?;
        let mut job = ext.memo[name].0.clone();
        for (k, dv) in &default {
            if !job.contains_key(k) {
                ext.charge(size(dv))?;
                job.insert(k.clone(), dv.clone());
            }
        }
        cands.push(job_def(name, &job, &all)?);
    }
    check_needs(&cands)?;

    let caller = |k: &str| {
        vars.iter()
            .rev()
            .find(|(n, _)| n == k)
            .map(|(_, v)| v.clone())
    };
    // Precedence: caller (project/pipeline) variables, then job yaml variables, then global ones.
    if let Some(list) = &workflow {
        let look = |k: &str| caller(k).or_else(|| find(&globals, k));
        match matched(list, &look, "workflow")? {
            Some(r) if r.when.as_deref() != Some("never") => {}
            _ => return Ok(ParseOutcome::Filtered),
        }
    }
    let mut jobs = vec![];
    for (mut def, list) in cands {
        if let Some(list) = &list {
            let look = |k: &str| {
                caller(k)
                    .or_else(|| find(&def.variables, k))
                    .or_else(|| find(&globals, k))
                    .or_else(|| match k {
                        "CI_JOB_NAME" => Some(def.name.clone()),
                        "CI_JOB_STAGE" => Some(def.stage.clone()),
                        _ => None,
                    })
            };
            match matched(list, &look, &format!("jobs:{}", def.name))?.map(|r| r.when.as_deref()) {
                None | Some(Some("never")) => continue,
                Some(Some(w)) => def.when = When::parse(w).expect("validated"),
                Some(None) => {} // GitLab falls back to the job-level `when`
            }
        }
        jobs.push(def);
    }

    let present: HashSet<String> = jobs.iter().map(|j| j.name.clone()).collect();
    for j in &mut jobs {
        if let Some(needs) = &mut j.needs {
            if let Some(n) = needs
                .iter()
                .find(|n| !n.optional && !present.contains(&n.job))
            {
                return Err(format!(
                    "'{}' job needs '{}' job, but '{}' does not exist in the pipeline. This might be because of \
                     the rules keyword. To need a job that sometimes does not exist in the pipeline, use needs:optional.",
                    j.name, n.job, n.job
                ));
            }
            needs.retain(|n| present.contains(&n.job));
        }
        if let Some(deps) = &mut j.dependencies {
            deps.retain(|d| present.contains(d));
        }
    }
    // A pipeline with only `.pre`/`.post` jobs does not run on GitLab either.
    if jobs.iter().all(|j| j.stage == ".pre" || j.stage == ".post") {
        return Err("No stages / jobs for this pipeline.".into());
    }
    jobs.sort_by(|a, b| (a.stage_idx, &a.name).cmp(&(b.stage_idx, &b.name)));
    Ok(ParseOutcome::Pipeline(PipelineDef {
        stages: all,
        variables: globals,
        jobs,
    }))
}

/// GitLab-style human durations ("3600", "1h 30m", "2 hours", "1 day 2 hours"). "never" -> None.
pub fn parse_duration(s: &str) -> Option<u64> {
    let s = s.trim().to_ascii_lowercase();
    if s.is_empty() || s == "never" {
        return None;
    }
    let (mut rest, mut total) = (s.as_str(), 0f64);
    loop {
        rest = rest.trim_start_matches(|c: char| c.is_whitespace() || c == ',');
        if let Some(r) = rest.strip_prefix("and")
            && r.starts_with(char::is_whitespace)
        {
            rest = r;
            continue;
        }
        if rest.is_empty() {
            return Some(total.round() as u64);
        }
        let n = rest.len()
            - rest
                .trim_start_matches(|c: char| c.is_ascii_digit() || c == '.')
                .len();
        let num: f64 = rest[..n].parse().ok()?;
        rest = rest[n..].trim_start();
        let u = rest.len()
            - rest
                .trim_start_matches(|c: char| c.is_ascii_alphabetic())
                .len();
        let mult = match &rest[..u] {
            "" | "s" | "sec" | "secs" | "second" | "seconds" => 1,
            "m" | "min" | "mins" | "minute" | "minutes" => 60,
            "h" | "hr" | "hrs" | "hour" | "hours" => 3600,
            "d" | "day" | "days" => 86_400,
            "w" | "wk" | "wks" | "week" | "weeks" => 604_800,
            "mo" | "mos" | "month" | "months" => 2_592_000,
            "y" | "yr" | "yrs" | "year" | "years" => 31_557_600,
            _ => return None,
        };
        total += num * mult as f64;
        rest = &rest[u..];
    }
}

fn load(src: &str, file: &str) -> Result<Obj, String> {
    if src.len() > MAX_FILE_BYTES {
        return Err(format!("{file}: file is larger than 1 MiB"));
    }
    let opts = serde_saphyr::options! {
        budget: serde_saphyr::budget! {
            max_depth: 64,
            max_documents: 2,
            max_events: 500_000,
            max_nodes: 100_000,
            max_aliases: 10_000,
            max_anchors: 10_000,
            max_total_scalar_bytes: 4 << 20,
            max_recorded_anchor_bytes: 4 << 20,
            // One anchor reused by every job is normal; the replay and byte limits stop bombs.
            enforce_alias_anchor_ratio: false,
        },
        alias_limits: serde_saphyr::alias_limits! { max_total_replayed_events: 100_000 },
        duplicate_keys: serde_saphyr::options::DuplicateKeyPolicy::LastWins,
        leading_zero_numbers_as_strings: true,
        reject_unsupported_tags: true,
    };
    let docs: Vec<Value> = serde_saphyr::from_multiple_with_options(src, opts).map_err(|e| {
        let e = e.to_string();
        format!(
            "{file}: {}",
            e.lines()
                .next()
                .unwrap_or_default()
                .trim_start_matches("error: ")
        )
    })?;
    let mut docs = docs.into_iter();
    match (docs.next(), docs.next()) {
        (Some(Value::Object(m)), None) => Ok(m),
        (Some(Value::Object(h)), Some(_)) if h.contains_key("spec") => {
            Err(format!("{file}: unsupported top-level keyword: spec"))
        }
        (Some(_), Some(_)) => Err(format!("{file}: multiple YAML documents are not supported")),
        _ => Err(format!("{file}: content should be a hash")),
    }
}

/// Resolves `include:local` like GitLab: included files first (in order), then the including file
/// deep-merged on top.
fn expand(
    mut doc: Obj,
    load_local: &mut dyn FnMut(&str) -> Result<String, String>,
    counts: &mut (usize, usize),
) -> Result<Obj, String> {
    let Some(inc) = doc.remove("include") else {
        return Ok(doc);
    };
    let mut merged = Obj::new();
    for item in match inc {
        Value::Array(a) => a,
        v => vec![v],
    } {
        let path = match item {
            Value::String(s) => s,
            Value::Object(m) => {
                check_keys(&m, &["local"], "include", "include:")?;
                m.get("local")
                    .and_then(Value::as_str)
                    .ok_or("include:local should be a string")?
                    .to_string()
            }
            _ => return Err("include config should be a string, a hash or an array".into()),
        };
        if path.contains("://") {
            return Err(format!("include:remote is not supported ({path})"));
        }
        if path.contains('*') {
            return Err(format!(
                "include:local wildcard paths are not supported ({path})"
            ));
        }
        if !(path.ends_with(".yml") || path.ends_with(".yaml")) {
            return Err(format!(
                "Included file `{path}` does not have YAML extension!"
            ));
        }
        counts.0 += 1;
        if counts.0 > MAX_INCLUDES {
            return Err(format!("Maximum of {MAX_INCLUDES} includes are allowed"));
        }
        let src = load_local(&path).map_err(|e| format!("Local file `{path}`: {e}"))?;
        counts.1 += src.len();
        if counts.1 > MAX_TOTAL_BYTES {
            return Err("included files are larger than 4 MiB in total".into());
        }
        let sub = expand(load(&src, &path)?, load_local, counts)?;
        deep_merge(&mut merged, sub);
    }
    deep_merge(&mut merged, doc);
    Ok(merged)
}

/// Hashes are merged recursively; arrays and scalars are replaced.
fn deep_merge(base: &mut Obj, over: Obj) {
    for (k, v) in over {
        match (base.get_mut(&k), v) {
            (Some(Value::Object(b)), Value::Object(o)) => deep_merge(b, o),
            (_, v) => {
                base.insert(k, v);
            }
        }
    }
}

fn size(v: &Value) -> usize {
    1 + match v {
        Value::Array(a) => a.iter().map(size).sum(),
        Value::Object(m) => m.values().map(size).sum(),
        _ => 0,
    }
}

/// `extends` resolution with memoisation: name -> (merged hash, depth, node count).
struct Extends<'a> {
    raw: &'a Obj,
    memo: HashMap<String, (Obj, usize, usize)>,
    stack: Vec<String>,
    left: usize,
}

impl Extends<'_> {
    fn charge(&mut self, n: usize) -> Result<(), String> {
        self.left = self
            .left
            .checked_sub(n)
            .ok_or("configuration is too large after extends/default expansion")?;
        Ok(())
    }

    fn resolve(&mut self, name: &str) -> Result<(), String> {
        if self.memo.contains_key(name) {
            return Ok(());
        }
        if self.stack.iter().any(|s| s == name) {
            return Err(format!("{name}: circular dependency detected in `extends`"));
        }
        if self.stack.len() > MAX_EXTENDS_DEPTH {
            return Err(format!("{name}: nesting too deep in `extends`"));
        }
        let mut own = self.raw[name]
            .as_object()
            .expect("checked by caller")
            .clone();
        let parents = match own.remove("extends") {
            None => vec![],
            Some(Value::String(s)) => vec![s],
            Some(v) => strings(&v, &format!("jobs:{name}:extends"))?,
        };
        self.stack.push(name.to_string());
        let (mut base, mut depth) = (Obj::new(), 0);
        for p in &parents {
            match self.raw.get(p) {
                Some(Value::Object(_)) => self.resolve(p)?,
                Some(_) => return Err(format!("{name}: invalid base hash in `extends` (`{p}`)")),
                None => return Err(format!("{name}: unknown key in `extends` (`{p}`)")),
            }
            let (m, d, n) = &self.memo[p];
            self.left = self
                .left
                .checked_sub(*n)
                .ok_or("configuration is too large after extends expansion")?;
            depth = depth.max(d + 1);
            deep_merge(&mut base, m.clone());
        }
        self.stack.pop();
        if depth > MAX_EXTENDS_DEPTH {
            return Err(format!("{name}: nesting too deep in `extends`"));
        }
        deep_merge(&mut base, own);
        let n = 1 + base.values().map(size).sum::<usize>();
        self.memo.insert(name.to_string(), (base, depth, n));
        Ok(())
    }
}

fn job_def(name: &str, m: &Obj, stages: &[String]) -> Result<(JobDef, Option<Vec<Rule>>), String> {
    let ctx = format!("jobs:{name}");
    let at = |k: &str| format!("{ctx}:{k}");
    check_keys(m, JOB_KEYS, &ctx, "")?;
    let stage = m
        .get("stage")
        .map(|v| string(v, &at("stage")))
        .transpose()?
        .unwrap_or_else(|| "test".into());
    let stage_idx = stages.iter().position(|s| *s == stage).ok_or_else(|| {
        format!(
            "{ctx} chosen stage {stage} does not exist; available stages are {}",
            stages.join(", ")
        )
    })?;
    let script_of = |k: &str| {
        m.get(k)
            .map(|v| script(v, &at(k)))
            .transpose()
            .map(Option::unwrap_or_default)
    };
    let script = script_of("script")?;
    if script.is_empty() {
        return Err(format!("{ctx} config should implement the script: keyword"));
    }
    // GitLab rejects job-level `when` together with `rules` (a rule's own `when` applies instead).
    if m.contains_key("when") && m.contains_key("rules") {
        return Err(format!(
            "{ctx} config key may not be used with `rules`: when"
        ));
    }
    let when = match m.get("when") {
        None => When::OnSuccess,
        Some(v) => v.as_str().and_then(When::parse).ok_or_else(|| {
            format!(
                "{ctx}:when {} is not supported; use on_success, on_failure, always or manual",
                v
            )
        })?,
    };
    // A job-level `when: manual` defaults to allow_failure; one set by rules does not.
    let allow_failure = match m.get("allow_failure") {
        None => when == When::Manual,
        Some(Value::Bool(b)) => *b,
        Some(v) => {
            if let Value::Object(o) = v {
                check_keys(o, &[], &ctx, "allow_failure:")?;
            }
            return Err(format!("{ctx}:allow_failure should be a boolean"));
        }
    };
    let retry = match m.get("retry") {
        None => 0,
        Some(Value::Number(n)) if n.as_u64().is_some_and(|r| r <= 2) => {
            n.as_u64().unwrap_or_default() as u32
        }
        Some(v) => {
            if let Value::Object(o) = v {
                check_keys(o, &[], &ctx, "retry:")?;
            }
            return Err(format!("{ctx}:retry should be an integer between 0 and 2"));
        }
    };
    let timeout_secs = m
        .get("timeout")
        .map(|v| {
            v.as_str()
                .and_then(parse_duration)
                .ok_or_else(|| format!("{ctx}:timeout config should be a duration"))
        })
        .transpose()?;
    let needs = m
        .get("needs")
        .map(|v| {
            let a = v
                .as_array()
                .ok_or_else(|| format!("{ctx}:needs config should be an array"))?;
            a.iter()
                .map(|n| need(n, &ctx))
                .collect::<Result<Vec<_>, _>>()
        })
        .transpose()?;
    let rules = m.get("rules").map(|v| {
        parse_rules(
            v,
            &ctx,
            &["on_success", "on_failure", "always", "manual", "never"],
        )
    });
    let def = JobDef {
        name: name.to_string(),
        stage,
        stage_idx,
        image: m
            .get("image")
            .map(|v| image(v, &ctx, "image"))
            .transpose()?,
        services: match m.get("services") {
            None => vec![],
            Some(Value::Array(a)) => a
                .iter()
                .map(|s| image(s, &ctx, "services"))
                .collect::<Result<_, _>>()?,
            Some(_) => return Err(format!("{ctx}:services config should be an array")),
        },
        before_script: script_of("before_script")?,
        script,
        after_script: script_of("after_script")?,
        variables: m
            .get("variables")
            .map(|v| variables(v, &at("variables"), false))
            .transpose()?
            .unwrap_or_default(),
        tags: m
            .get("tags")
            .map(|v| strings(v, &at("tags")))
            .transpose()?
            .unwrap_or_default(),
        when,
        allow_failure,
        needs,
        dependencies: m
            .get("dependencies")
            .map(|v| strings(v, &at("dependencies")))
            .transpose()?,
        timeout_secs,
        retry,
        artifacts: m.get("artifacts").map(|v| artifacts(v, &ctx)).transpose()?,
        cache: m
            .get("cache")
            .map(|v| caches(v, &ctx))
            .transpose()?
            .unwrap_or_default(),
    };
    Ok((def, rules.transpose()?))
}

/// Static checks over all visible jobs, before rules (as GitLab's YAML processor does).
fn check_needs(cands: &[(JobDef, Option<Vec<Rule>>)]) -> Result<(), String> {
    let idx: HashMap<&str, usize> = cands
        .iter()
        .map(|(j, _)| (j.name.as_str(), j.stage_idx))
        .collect();
    for (j, _) in cands {
        let needs = j.needs.as_deref().unwrap_or_default();
        let mut seen = HashSet::new();
        for n in needs {
            if !seen.insert(&n.job) {
                return Err(format!(
                    "{} has the following needs duplicated: {}.",
                    j.name, n.job
                ));
            }
            match idx.get(n.job.as_str()) {
                None if n.optional => {}
                None => return Err(format!("{} job: undefined need: {}", j.name, n.job)),
                // Same-stage needs are allowed; later stages are not.
                Some(&s) if s > j.stage_idx => {
                    return Err(format!(
                        "{} job: need {} is not defined in current or prior stages",
                        j.name, n.job
                    ));
                }
                _ => {}
            }
        }
        for d in j.dependencies.iter().flatten() {
            let Some(&s) = idx.get(d.as_str()) else {
                return Err(format!("{} job: undefined dependency: {d}", j.name));
            };
            if !needs.is_empty() {
                if !needs.iter().any(|n| n.job == *d) {
                    return Err(format!(
                        "jobs:{} dependencies the {d} should be part of needs",
                        j.name
                    ));
                }
            } else if s >= j.stage_idx {
                return Err(format!(
                    "{} job: dependency {d} is not defined in prior stages",
                    j.name
                ));
            }
        }
    }
    // Cycles can only form through same-stage needs; Kahn's algorithm finds them.
    let pos: HashMap<&str, usize> = cands
        .iter()
        .enumerate()
        .map(|(i, (j, _))| (j.name.as_str(), i))
        .collect();
    let (mut indeg, mut users) = (vec![0usize; cands.len()], vec![vec![]; cands.len()]);
    for (i, (j, _)) in cands.iter().enumerate() {
        for n in j.needs.iter().flatten() {
            if let Some(&p) = pos.get(n.job.as_str()) {
                indeg[i] += 1;
                users[p].push(i);
            }
        }
    }
    let mut ready: Vec<usize> = (0..cands.len()).filter(|&i| indeg[i] == 0).collect();
    let mut done = 0;
    while let Some(i) = ready.pop() {
        done += 1;
        for &u in &users[i] {
            indeg[u] -= 1;
            if indeg[u] == 0 {
                ready.push(u);
            }
        }
    }
    if done < cands.len() {
        return Err("The pipeline has circular dependencies".into());
    }
    Ok(())
}

fn parse_rules(v: &Value, ctx: &str, allowed_when: &[&str]) -> Result<Vec<Rule>, String> {
    let list = v
        .as_array()
        .ok_or_else(|| format!("{ctx}:rules config should be an array of hashes"))?;
    list.iter()
        .map(|r| {
            let r = obj(r, &format!("{ctx}:rules:rule"))?;
            check_keys(r, &["if", "when"], ctx, "rules:")?;
            let cond = r
                .get("if")
                .map(|c| string(c, &format!("{ctx}:rules:if")))
                .transpose()?;
            if let Some(c) = &cond {
                rules::eval(c, &|_| None).map_err(|e| format!("{ctx}:rules:if {e}"))?;
            }
            let when = match r.get("when") {
                None => None,
                Some(w) => match w.as_str() {
                    Some(s) if allowed_when.contains(&s) => Some(s.to_string()),
                    _ => return Err(format!("{ctx}:rules:when {w} is not supported")),
                },
            };
            Ok(Rule { cond, when })
        })
        .collect()
}

fn matched<'r>(
    list: &'r [Rule],
    look: &dyn Fn(&str) -> Option<String>,
    ctx: &str,
) -> Result<Option<&'r Rule>, String> {
    for r in list {
        let hit = match &r.cond {
            None => true,
            Some(c) => rules::eval(c, look).map_err(|e| format!("{ctx}:rules:if {e}"))?,
        };
        if hit {
            return Ok(Some(r));
        }
    }
    Ok(None)
}

fn need(v: &Value, ctx: &str) -> Result<Need, String> {
    match v {
        Value::String(s) => Ok(Need {
            job: s.clone(),
            artifacts: true,
            optional: false,
        }),
        Value::Object(m) => {
            check_keys(m, &["job", "artifacts", "optional"], ctx, "needs:")?;
            let flag = |k: &str, d: bool| {
                m.get(k).map_or(Ok(d), |b| {
                    b.as_bool()
                        .ok_or_else(|| format!("{ctx}:needs:{k} should be a boolean"))
                })
            };
            Ok(Need {
                job: string(
                    m.get("job").unwrap_or(&Value::Null),
                    &format!("{ctx}:needs:job"),
                )?,
                artifacts: flag("artifacts", true)?,
                optional: flag("optional", false)?,
            })
        }
        _ => Err(format!(
            "{ctx}:needs config should contain strings or hashes"
        )),
    }
}

fn image(v: &Value, ctx: &str, key: &str) -> Result<ImageDef, String> {
    let what = format!("{ctx}:{key}");
    let m = match v {
        Value::String(s) => {
            return Ok(ImageDef {
                name: s.clone(),
                alias: None,
                entrypoint: None,
                command: None,
                variables: vec![],
            });
        }
        Value::Object(m) => m,
        _ => return Err(format!("{what} config should be a string or a hash")),
    };
    let allowed: &[&str] = if key == "image" {
        &["name", "entrypoint"]
    } else {
        &["name", "entrypoint", "command", "alias", "variables"]
    };
    check_keys(m, allowed, ctx, &format!("{key}:"))?;
    let list = |k: &str| {
        m.get(k)
            .map(|x| strings(x, &format!("{what}:{k}")))
            .transpose()
    };
    Ok(ImageDef {
        name: string(
            m.get("name").unwrap_or(&Value::Null),
            &format!("{what}:name"),
        )?,
        alias: m
            .get("alias")
            .map(|x| string(x, &format!("{what}:alias")))
            .transpose()?,
        entrypoint: list("entrypoint")?,
        command: list("command")?,
        variables: m
            .get("variables")
            .map(|x| variables(x, &format!("{what}:variables"), false))
            .transpose()?
            .unwrap_or_default(),
    })
}

fn variables(v: &Value, what: &str, global: bool) -> Result<Vec<Var>, String> {
    let scalar = |v: &Value| match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    };
    obj(v, what)?
        .iter()
        .map(|(k, v)| {
            let bad = || format!("{what}:{k} should be a string, a number or a hash");
            let (value, raw) = match v {
                Value::Object(o) => {
                    let allowed: &[&str] = if global {
                        &["value", "description", "expand"]
                    } else {
                        &["value", "expand"]
                    };
                    check_keys(o, allowed, what, &format!("{k}:"))?;
                    let value = o
                        .get("value")
                        .map(|x| scalar(x).ok_or_else(bad))
                        .transpose()?
                        .unwrap_or_default();
                    let expand = o.get("expand").map(|e| {
                        e.as_bool()
                            .ok_or_else(|| format!("{what}:{k}:expand should be a boolean"))
                    });
                    (value, !expand.transpose()?.unwrap_or(true))
                }
                v => (scalar(v).ok_or_else(bad)?, false),
            };
            Ok(Var {
                key: k.clone(),
                value,
                raw,
            })
        })
        .collect()
}

fn artifacts(v: &Value, ctx: &str) -> Result<ArtifactsDef, String> {
    let what = format!("{ctx}:artifacts");
    let m = obj(v, &what)?;
    check_keys(
        m,
        &["paths", "exclude", "name", "when", "expire_in"],
        ctx,
        "artifacts:",
    )?;
    let list = |k: &str| {
        m.get(k)
            .map(|x| strings(x, &format!("{what}:{k}")))
            .transpose()
            .map(Option::unwrap_or_default)
    };
    let expire_in = m
        .get("expire_in")
        .map(|e| string(e, &format!("{what}:expire_in")))
        .transpose()?;
    if let Some(e) = &expire_in
        && e != "never"
        && parse_duration(e).is_none()
    {
        return Err(format!("{what}:expire_in should be a duration"));
    }
    Ok(ArtifactsDef {
        name: m
            .get("name")
            .map(|n| string(n, &format!("{what}:name")))
            .transpose()?,
        paths: list("paths")?,
        exclude: list("exclude")?,
        when: one_of(
            m.get("when"),
            &["on_success", "on_failure", "always"],
            &format!("{what}:when"),
        )?,
        expire_in,
    })
}

fn caches(v: &Value, ctx: &str) -> Result<Vec<CacheDef>, String> {
    let what = format!("{ctx}:cache");
    let list: Vec<&Value> = match v {
        Value::Array(a) => a.iter().collect(),
        v => vec![v],
    };
    if list.len() > 4 {
        return Err(format!(
            "{what} config no more than 4 caches can be created"
        ));
    }
    list.into_iter()
        .map(|c| {
            let m = obj(c, &what)?;
            check_keys(
                m,
                &[
                    "key",
                    "paths",
                    "policy",
                    "when",
                    "untracked",
                    "fallback_keys",
                ],
                ctx,
                "cache:",
            )?;
            let list = |k: &str| {
                m.get(k)
                    .map(|x| strings(x, &format!("{what}:{k}")))
                    .transpose()
                    .map(Option::unwrap_or_default)
            };
            let key = match m.get("key") {
                None => "default".to_string(),
                Some(Value::Object(k)) => {
                    check_keys(k, &[], ctx, "cache:key:")?;
                    return Err(format!("{what}:key should be a string"));
                }
                Some(k) => string(k, &format!("{what}:key"))?,
            };
            if key.contains('/')
                || key.to_ascii_lowercase().contains("%2f")
                || key == "."
                || key == ".."
            {
                return Err(format!(
                    "{what}:key cannot contain \"/\" or be \".\" or \"..\""
                ));
            }
            Ok(CacheDef {
                key,
                paths: list("paths")?,
                policy: one_of(
                    m.get("policy"),
                    &["pull-push", "pull", "push"],
                    &format!("{what}:policy"),
                )?,
                when: one_of(
                    m.get("when"),
                    &["on_success", "on_failure", "always"],
                    &format!("{what}:when"),
                )?,
                untracked: m.get("untracked").map_or(Ok(false), |b| {
                    b.as_bool()
                        .ok_or_else(|| format!("{what}:untracked should be a boolean"))
                })?,
                fallback_keys: list("fallback_keys")?,
            })
        })
        .collect()
}

/// A string from `allowed`; the first entry is the default.
fn one_of(v: Option<&Value>, allowed: &[&str], what: &str) -> Result<String, String> {
    match v {
        None => Ok(allowed[0].to_string()),
        Some(v) => match v.as_str() {
            Some(s) if allowed.contains(&s) => Ok(s.to_string()),
            _ => Err(format!(
                "{what} {v} is not supported; use one of: {}",
                allowed.join(", ")
            )),
        },
    }
}

/// `script` shapes: a string, or an array of strings and arrays of strings (flattened one level).
fn script(v: &Value, what: &str) -> Result<Vec<String>, String> {
    let bad = || format!("{what} config should be a string or a nested array of strings");
    match v {
        Value::String(s) => Ok(vec![s.clone()]),
        Value::Array(a) => a.iter().try_fold(vec![], |mut out, x| {
            match x {
                Value::String(s) => out.push(s.clone()),
                Value::Array(_) => out.extend(strings(x, what).map_err(|_| bad())?),
                _ => return Err(bad()),
            }
            Ok(out)
        }),
        _ => Err(bad()),
    }
}

fn check_keys(m: &Obj, allowed: &[&str], ctx: &str, prefix: &str) -> Result<(), String> {
    let bad: Vec<String> = m
        .keys()
        .filter(|k| !allowed.contains(&k.as_str()))
        .map(|k| format!("{prefix}{k}"))
        .collect();
    if bad.is_empty() {
        return Ok(());
    }
    Err(format!(
        "{ctx} config contains unknown or unsupported keys: {}",
        bad.join(", ")
    ))
}

fn obj<'a>(v: &'a Value, what: &str) -> Result<&'a Obj, String> {
    v.as_object()
        .ok_or_else(|| format!("{what} config should be a hash"))
}

fn string(v: &Value, what: &str) -> Result<String, String> {
    v.as_str()
        .map(str::to_string)
        .ok_or_else(|| format!("{what} config should be a string"))
}

fn strings(v: &Value, what: &str) -> Result<Vec<String>, String> {
    v.as_array()
        .and_then(|a| a.iter().map(|x| x.as_str().map(str::to_string)).collect())
        .ok_or_else(|| format!("{what} config should be an array of strings"))
}

fn find(vars: &[Var], k: &str) -> Option<String> {
    vars.iter().find(|v| v.key == k).map(|v| v.value.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run_with(
        y: &str,
        vars: &[(&str, &str)],
        files: &[(&str, &str)],
    ) -> Result<ParseOutcome, String> {
        let vars: Vec<(String, String)> = vars
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        let mut load = |p: &str| {
            files
                .iter()
                .find(|(n, _)| *n == p)
                .map(|(_, c)| c.to_string())
                .ok_or_else(|| format!("{p} not found"))
        };
        parse(y, &vars, &mut load)
    }

    fn pipe(y: &str, vars: &[(&str, &str)]) -> PipelineDef {
        match run_with(y, vars, &[]) {
            Ok(ParseOutcome::Pipeline(p)) => p,
            other => panic!("expected a pipeline, got {other:?}"),
        }
    }

    fn err(y: &str) -> String {
        run_with(y, &[], &[]).expect_err("expected an error")
    }

    fn job<'a>(p: &'a PipelineDef, name: &str) -> &'a JobDef {
        p.jobs
            .iter()
            .find(|j| j.name == name)
            .unwrap_or_else(|| panic!("no job {name}"))
    }

    fn names(p: &PipelineDef) -> Vec<&str> {
        p.jobs.iter().map(|j| j.name.as_str()).collect()
    }

    #[test]
    fn two_stage_pipeline() {
        let p = pipe(
            r#"
stages: [build, test]
variables:
  GLOBAL: "1"
  NUM: 42
  RAW: { value: "$X", expand: false, description: d }
build:
  stage: build
  image: rust:1
  tags: [docker]
  script: cargo build
  artifacts:
    name: bin
    paths: [target/release/app]
    exclude: ["*.d"]
    expire_in: 1 week
  cache: { key: cargo, paths: [target/], policy: pull }
test:
  image: { name: rust:1, entrypoint: [""] }
  services: [postgres:16, { name: redis, alias: cache, command: [redis-server], variables: { A: b } }]
  needs: [build, { job: build-docs, artifacts: false, optional: true }]
  dependencies: [build]
  before_script: [echo before]
  script: [echo a, [echo b, echo c]]
  after_script: echo after
  variables: { JOB: x }
  timeout: 1h 30m
  retry: 2
"#,
            &[],
        );
        assert_eq!(p.stages, [".pre", "build", "test", ".post"]);
        assert_eq!(names(&p), ["build", "test"]);
        assert_eq!(p.variables.len(), 3);
        assert!(p.variables.contains(&Var {
            key: "NUM".into(),
            value: "42".into(),
            raw: false
        }));
        assert!(p.variables.contains(&Var {
            key: "RAW".into(),
            value: "$X".into(),
            raw: true
        }));
        let b = job(&p, "build");
        assert_eq!((b.stage.as_str(), b.stage_idx), ("build", 1));
        assert_eq!(b.script, ["cargo build"]);
        assert_eq!(b.image.as_ref().unwrap().name, "rust:1");
        assert_eq!(b.needs, None);
        assert_eq!(b.when, When::OnSuccess);
        assert!(!b.allow_failure);
        let a = b.artifacts.as_ref().unwrap();
        assert_eq!(
            a,
            &ArtifactsDef {
                name: Some("bin".into()),
                paths: vec!["target/release/app".into()],
                exclude: vec!["*.d".into()],
                when: "on_success".into(),
                expire_in: Some("1 week".into()),
            }
        );
        assert_eq!(b.cache[0].key, "cargo");
        assert_eq!(
            (b.cache[0].policy.as_str(), b.cache[0].when.as_str()),
            ("pull", "on_success")
        );
        let t = job(&p, "test");
        assert_eq!((t.stage.as_str(), t.stage_idx), ("test", 2));
        assert_eq!(t.script, ["echo a", "echo b", "echo c"]);
        assert_eq!(t.before_script, ["echo before"]);
        assert_eq!(t.after_script, ["echo after"]);
        assert_eq!(
            t.image.as_ref().unwrap().entrypoint,
            Some(vec![String::new()])
        );
        assert_eq!(t.services.len(), 2);
        assert_eq!(t.services[1].alias.as_deref(), Some("cache"));
        assert_eq!(
            t.services[1].variables,
            [Var {
                key: "A".into(),
                value: "b".into(),
                raw: false
            }]
        );
        // The optional need on a job that does not exist is dropped.
        assert_eq!(
            t.needs,
            Some(vec![Need {
                job: "build".into(),
                artifacts: true,
                optional: false
            }])
        );
        assert_eq!(t.dependencies, Some(vec!["build".into()]));
        assert_eq!(
            t.variables,
            [Var {
                key: "JOB".into(),
                value: "x".into(),
                raw: false
            }]
        );
        assert_eq!((t.timeout_secs, t.retry), (Some(5400), 2));
    }

    #[test]
    fn anchors_and_merge_keys() {
        let p = pipe(
            r#"
.setup: &setup
  - echo setup
.base: &base
  image: alpine
  tags: [small]
  variables: { A: "1" }
job:
  <<: *base
  variables: { B: "2" }
  script: [*setup, make]
"#,
            &[],
        );
        let j = job(&p, "job");
        assert_eq!(j.image.as_ref().unwrap().name, "alpine");
        assert_eq!(j.tags, ["small"]);
        // `<<` is a shallow merge: the job's own `variables` replaces the anchor's.
        assert_eq!(
            j.variables,
            [Var {
                key: "B".into(),
                value: "2".into(),
                raw: false
            }]
        );
        assert_eq!(j.script, ["echo setup", "make"]);
    }

    #[test]
    fn extends_and_default() {
        let p = pipe(
            r#"
default:
  image: debian
  before_script: [echo default]
  tags: [shared]
  retry: 1
.a:
  variables: { A: a, SHARED: a }
  script: [from-a]
  tags: [a-tag]
.b:
  extends: .a
  variables: { B: b, SHARED: b }
build:
  extends: [.b]
  image: alpine
  variables: { C: c }
test:
  extends: build
  script: [own]
"#,
            &[],
        );
        let b = job(&p, "build");
        assert_eq!(b.image.as_ref().unwrap().name, "alpine");
        assert_eq!(b.script, ["from-a"]);
        assert_eq!(b.tags, ["a-tag"]);
        assert_eq!(b.before_script, ["echo default"]);
        assert_eq!(b.retry, 1);
        let mut vars: Vec<_> = b
            .variables
            .iter()
            .map(|v| format!("{}={}", v.key, v.value))
            .collect();
        vars.sort();
        assert_eq!(vars, ["A=a", "B=b", "C=c", "SHARED=b"]);
        let t = job(&p, "test");
        assert_eq!(t.script, ["own"]);
        assert_eq!(t.image.as_ref().unwrap().name, "alpine");
        assert!(
            err(".a: { extends: .b }\n.b: { extends: .a }\nj: { extends: .a, script: x }\n")
                .contains("circular")
        );
        assert!(err("j: { extends: .missing, script: x }\n").contains(".missing"));
        assert!(err(".a: [x]\nj: { extends: .a, script: x }\n").contains("invalid base hash"));
        let chain = |n: usize| {
            let mut y = String::from(".t0: { script: x }\n");
            for i in 1..n {
                y += &format!(".t{i}: {{ extends: .t{} }}\n", i - 1);
            }
            y + &format!("job: {{ extends: .t{} }}\n", n - 1)
        };
        assert_eq!(job(&pipe(&chain(11), &[]), "job").script, ["x"]);
        assert!(err(&chain(12)).contains("nesting too deep"));
    }

    #[test]
    fn extends_amplification_is_bounded() {
        let items: Vec<String> = (0..2000).map(|i| format!("v{i}")).collect();
        let mut y = format!(".big: {{ tags: [{}] }}\n", items.join(", "));
        for i in 0..200 {
            y += &format!("j{i}: {{ extends: .big, script: x }}\n");
        }
        assert!(err(&y).contains("too large"));
    }

    #[test]
    fn unsupported_keywords_are_named() {
        let job_cases = [
            ("trigger: other", "trigger"),
            ("parallel: 2", "parallel"),
            ("environment: prod", "environment"),
            ("only: [main]", "only"),
            ("except: [main]", "except"),
            ("release: { tag_name: x }", "release"),
            ("pages: true", "pages"),
            ("secrets: {}", "secrets"),
            ("id_tokens: {}", "id_tokens"),
            ("resource_group: r", "resource_group"),
            ("inherit: { default: false }", "inherit"),
            ("interruptible: true", "interruptible"),
            ("coverage: /x/", "coverage"),
            ("hooks: {}", "hooks"),
            ("identity: google_cloud", "identity"),
            ("start_in: 1 hour", "start_in"),
            ("manual_confirmation: sure?", "manual_confirmation"),
            ("scirpt: typo", "scirpt"),
            ("rules: [{ changes: [a] }]", "rules:changes"),
            ("rules: [{ exists: [a] }]", "rules:exists"),
            (
                "rules: [{ if: $A, variables: { X: y } }]",
                "rules:variables",
            ),
            ("rules: [{ allow_failure: true }]", "rules:allow_failure"),
            ("rules: [{ needs: [] }]", "rules:needs"),
            ("rules: [{ when: delayed, start_in: 1h }]", "rules:start_in"),
            ("rules: [{ when: delayed }]", "delayed"),
            ("artifacts: { reports: { junit: x } }", "artifacts:reports"),
            ("artifacts: { expose_as: x }", "artifacts:expose_as"),
            ("artifacts: { public: false }", "artifacts:public"),
            ("artifacts: { access: none }", "artifacts:access"),
            ("artifacts: { untracked: true }", "artifacts:untracked"),
            ("cache: { key: { files: [Cargo.lock] } }", "cache:key:files"),
            ("cache: { key: { prefix: x } }", "cache:key:prefix"),
            ("cache: { unprotect: true }", "cache:unprotect"),
            ("retry: { max: 2, when: [script_failure] }", "retry:max"),
            ("retry: 3", "retry"),
            (
                "allow_failure: { exit_codes: [1] }",
                "allow_failure:exit_codes",
            ),
            ("when: delayed", "delayed"),
            ("when: never", "never"),
            (
                "image: { name: x, pull_policy: always }",
                "image:pull_policy",
            ),
            ("image: { name: x, docker: {} }", "image:docker"),
            ("image: { name: x, kubernetes: {} }", "image:kubernetes"),
            (
                "services: [{ name: x, pull_policy: always }]",
                "services:pull_policy",
            ),
            ("needs: [{ pipeline: other }]", "needs:pipeline"),
            (
                "needs: [{ project: g/p, job: x, ref: main }]",
                "needs:project",
            ),
            (
                "needs: [{ job: x, parallel: { matrix: [] } }]",
                "needs:parallel",
            ),
            ("variables: { A: { value: x, options: [x] } }", "A:options"),
            (
                "variables: { A: { value: x, description: d } }",
                "A:description",
            ),
            ("script: !reference [.x, script]", "!reference"),
        ];
        for (snippet, kw) in job_cases {
            let e = err(&format!("myjob:\n  script: x\n  {snippet}\n"));
            assert!(e.contains(kw), "{snippet}: {e}");
            if kw != "!reference" {
                assert!(e.contains("myjob"), "{snippet}: {e}");
            }
        }
        let top_cases = [
            ("image: alpine", "image"),
            ("services: [x]", "services"),
            ("cache: { paths: [x] }", "cache"),
            ("before_script: [x]", "before_script"),
            ("after_script: [x]", "after_script"),
            ("pages: { script: x }", "pages"),
            ("spec: { inputs: {} }", "spec"),
            ("include: https://example.com/ci.yml", "include:remote"),
            (
                "include: { remote: https://example.com/ci.yml }",
                "include:remote",
            ),
            (
                "include: { template: Auto-DevOps.gitlab-ci.yml }",
                "include:template",
            ),
            (
                "include: [{ project: g/p, file: ci.yml }]",
                "include:project",
            ),
            ("include: { component: x/y@1 }", "include:component"),
            ("default: { interruptible: true }", "interruptible"),
            ("default: { hooks: {} }", "hooks"),
            ("workflow: { name: x }", "workflow:name"),
            ("workflow: { rules: [{ changes: [a] }] }", "rules:changes"),
            ("variables: { A: { value: x, options: [x] } }", "options"),
        ];
        for (snippet, kw) in top_cases {
            let e = err(&format!("{snippet}\njob: {{ script: x }}\n"));
            assert!(e.contains(kw), "{snippet}: {e}");
        }
        // The usual `spec:` form is a header document.
        assert!(err("spec:\n  inputs: {}\n---\njob: { script: x }\n").contains("spec"));
        assert!(err("a: 1\n---\nb: 2\n").contains("multiple YAML documents"));
        assert!(err("job: x\n").contains("jobs:job config should be a hash"));
        assert!(err("job: { stage: build }\n").contains("script"));
    }

    #[test]
    fn many_aliases_of_one_anchor() {
        let mut y = String::from(
            ".defaults: &defaults\n  image: alpine\n  tags: [docker]\n.setup: &setup [echo setup]\n",
        );
        for i in 0..200 {
            y += &format!("job{i}:\n  <<: *defaults\n  script: *setup\n");
        }
        let p = pipe(&y, &[]);
        assert_eq!(p.jobs.len(), 200);
        assert!(
            p.jobs
                .iter()
                .all(|j| j.tags == ["docker"] && j.script == ["echo setup"])
        );
    }

    #[test]
    fn workflow_rules() {
        let y = r#"
variables: { DEPLOY: "yes" }
workflow:
  rules:
    - if: $CI_COMMIT_BRANCH == "skip"
      when: never
    - if: $CI_COMMIT_TAG || $DEPLOY == "yes"
job: { script: x }
"#;
        let run = |vars: &[(&str, &str)]| run_with(y, vars, &[]).unwrap();
        assert!(matches!(run(&[]), ParseOutcome::Pipeline(_)));
        assert_eq!(run(&[("CI_COMMIT_BRANCH", "skip")]), ParseOutcome::Filtered);
        // Caller variables override yaml variables.
        assert_eq!(run(&[("DEPLOY", "no")]), ParseOutcome::Filtered);
        assert!(matches!(
            run(&[("DEPLOY", "no"), ("CI_COMMIT_TAG", "v1")]),
            ParseOutcome::Pipeline(_)
        ));
        assert!(
            err("workflow: { rules: [{ when: manual }] }\njob: { script: x }\n").contains("manual")
        );
    }

    #[test]
    fn job_rules_and_manual_defaults() {
        let y = r#"
manual: { script: x, when: manual }
manual-forced: { script: x, when: manual, allow_failure: false }
rule-manual:
  script: x
  rules: [{ if: $CI_COMMIT_BRANCH =~ /^feat/ && $CI_JOB_NAME == "rule-manual", when: manual }, { when: never }]
job-var:
  script: x
  variables: { RUN: "1" }
  rules: [{ if: ($RUN == "1" || $X) && $CI_COMMIT_BRANCH != null }]
excluded: { script: x, rules: [] }
"#;
        let p = pipe(y, &[("CI_COMMIT_BRANCH", "feat/x")]);
        assert_eq!(
            names(&p),
            ["job-var", "manual", "manual-forced", "rule-manual"]
        );
        let m = job(&p, "manual");
        assert_eq!((m.when, m.allow_failure), (When::Manual, true));
        assert!(!job(&p, "manual-forced").allow_failure);
        let r = job(&p, "rule-manual");
        assert_eq!((r.when, r.allow_failure), (When::Manual, false));
        // GitLab rejects job-level `when` combined with `rules`.
        assert!(
            err("a: { script: x, when: manual, rules: [{ if: $X }] }\n")
                .contains("may not be used with `rules`: when")
        );
        assert_eq!(job(&p, "job-var").when, When::OnSuccess);
        let p = pipe(y, &[("CI_COMMIT_BRANCH", "main")]);
        assert_eq!(names(&p), ["job-var", "manual", "manual-forced"]);
        assert_eq!(
            err("a: { script: x, rules: [{ when: never }] }\n"),
            "No stages / jobs for this pipeline."
        );
        assert_eq!(
            err(".pre-job: { x: 1 }\np: { stage: .pre, script: x }\n"),
            "No stages / jobs for this pipeline."
        );
        assert!(err("a: { script: x, rules: [{ if: $A == }] }\n").contains("invalid expression"));
    }

    #[test]
    fn stages_and_needs_validation() {
        let p = pipe(
            "stages: [deploy, build]\nd: { stage: deploy, script: x }\np: { stage: .post, script: x }\n",
            &[],
        );
        assert_eq!(p.stages, [".pre", "deploy", "build", ".post"]);
        assert_eq!(job(&p, "p").stage_idx, 3);
        assert!(
            err("j: { stage: nope, script: x }\n")
                .contains("jobs:j chosen stage nope does not exist")
        );
        let base = "stages: [build, test]\nb: { stage: build, script: x }\n";
        // Same-stage needs are allowed; `needs: []` means "start immediately".
        let p = pipe(
            &format!(
                "{base}t1: {{ stage: test, script: x }}\nt2: {{ stage: test, script: x, needs: [t1] }}\nt3: {{ script: x, needs: [] }}\n"
            ),
            &[],
        );
        assert_eq!(job(&p, "t2").needs.as_ref().unwrap()[0].job, "t1");
        assert_eq!(job(&p, "t3").needs, Some(vec![]));
        assert!(
            err(&format!(
                "{base}t: {{ stage: test, script: x, needs: [nope] }}\n"
            ))
            .contains("undefined need: nope")
        );
        assert!(err(&format!("{base}t: {{ stage: test, script: x }}\nb2: {{ stage: build, script: x, needs: [t] }}\n"))
            .contains("need t is not defined in current or prior stages"));
        assert!(
            err(&format!(
                "{base}t: {{ stage: test, script: x, needs: [b, b] }}\n"
            ))
            .contains("duplicated")
        );
        assert!(
            err("a: { script: x, needs: [b] }\nb: { script: x, needs: [a] }\n")
                .contains("circular")
        );
        assert!(err("a: { script: x, needs: [a] }\n").contains("circular"));
        assert!(
            err(&format!(
                "{base}t: {{ stage: test, script: x, dependencies: [nope] }}\n"
            ))
            .contains("undefined dependency")
        );
        assert!(err(&format!("{base}t: {{ stage: test, script: x }}\nt2: {{ stage: test, script: x, dependencies: [t] }}\n"))
            .contains("not defined in prior stages"));
        assert!(err(&format!("{base}c: {{ stage: build, script: x }}\nt: {{ stage: test, script: x, needs: [b], dependencies: [c] }}\n"))
            .contains("should be part of needs"));
        // A need filtered out by rules is an error unless optional; dependencies are just dropped.
        let gated = format!("{base}g: {{ stage: build, script: x, rules: [{{ if: $RUN }}] }}\n");
        assert!(
            err(&format!(
                "{gated}t: {{ stage: test, script: x, needs: [g] }}\n"
            ))
            .contains("does not exist in the pipeline")
        );
        let p = pipe(
            &format!(
                "{gated}t: {{ stage: test, script: x, needs: [{{ job: g, optional: true }}, b], dependencies: [g, b] }}\n"
            ),
            &[],
        );
        assert_eq!(job(&p, "t").needs.as_ref().unwrap().len(), 1);
        assert_eq!(job(&p, "t").dependencies, Some(vec!["b".into()]));
    }

    #[test]
    fn include_local() {
        let files = [
            (
                "ci/base.yml",
                "include: [{ local: ci/vars.yml }]\nstages: [build, test]\n.tpl: { image: alpine, script: [base] }\nbuild: { stage: build, script: x, tags: [inc] }\n",
            ),
            ("ci/vars.yml", "variables: { FROM_INC: \"1\", OVER: inc }\n"),
            ("/ci/loop.yml", "include: /ci/loop.yml\n"),
            ("big.yml", "a: 1\n"),
        ];
        let main = "include: ci/base.yml\nvariables: { OVER: main }\nbuild: { tags: [main] }\ntest: { extends: .tpl }\n";
        let Ok(ParseOutcome::Pipeline(p)) = run_with(main, &[], &files) else {
            panic!()
        };
        assert_eq!(names(&p), ["build", "test"]);
        assert_eq!(job(&p, "build").tags, ["main"]);
        assert_eq!(job(&p, "build").script, ["x"]);
        assert_eq!(job(&p, "test").script, ["base"]);
        assert!(p.variables.contains(&Var {
            key: "FROM_INC".into(),
            value: "1".into(),
            raw: false
        }));
        assert!(p.variables.contains(&Var {
            key: "OVER".into(),
            value: "main".into(),
            raw: false
        }));
        let e = |y: &str| run_with(y, &[], &files).unwrap_err();
        assert!(e("include: /ci/loop.yml\nj: { script: x }\n").contains("Maximum of 20 includes"));
        assert!(e("include: missing.yml\nj: { script: x }\n").contains("missing.yml not found"));
        assert!(e("include: ci/base.txt\nj: { script: x }\n").contains("YAML extension"));
        assert!(e("include: 'ci/*.yml'\nj: { script: x }\n").contains("wildcard"));
        assert!(
            e("include: { remote: 'https://x/y.yml' }\nj: { script: x }\n")
                .contains("include:remote")
        );
    }

    #[test]
    fn yaml_bombs_are_rejected() {
        let mut y = String::from(
            "a: &a [\"lol\",\"lol\",\"lol\",\"lol\",\"lol\",\"lol\",\"lol\",\"lol\",\"lol\"]\n",
        );
        for (prev, cur) in ["a", "b", "c", "d", "e", "f", "g", "h"]
            .windows(2)
            .map(|w| (w[0], w[1]))
        {
            y += &format!(
                "{cur}: &{cur} [{}]\n",
                vec![format!("*{prev}"); 9].join(",")
            );
        }
        y += "job: { script: x }\n";
        assert!(err(&y).contains("alias replay limit"), "{}", err(&y));
        let big = "x".repeat(500_000);
        let y = format!(
            "a: &a \"{big}\"\nb: &b [{}]\nc: [{}]\njob: {{ script: x }}\n",
            ["*a"; 20].join(","),
            ["*b"; 20].join(",")
        );
        assert!(err(&y).contains("budget breached"));
        assert!(err(&"#".repeat(MAX_FILE_BYTES + 1)).contains("larger than 1 MiB"));
    }

    #[test]
    fn durations() {
        for (s, want) in [
            ("3600", Some(3600)),
            ("30 seconds", Some(30)),
            ("1h 30m", Some(5400)),
            ("1h30m", Some(5400)),
            ("2 hours", Some(7200)),
            ("90 min", Some(5400)),
            ("1 week", Some(604_800)),
            ("3 days", Some(259_200)),
            ("1 day 2 hours", Some(93_600)),
            ("1 hour and 30 minutes", Some(5400)),
            ("1.5h", Some(5400)),
            ("never", None),
            ("", None),
            ("soon", None),
            ("1 fortnight", None),
            ("-1h", None),
        ] {
            assert_eq!(parse_duration(s), want, "{s}");
        }
        assert!(err("j: { script: x, timeout: forever }\n").contains("timeout"));
        assert!(err("j: { script: x, artifacts: { expire_in: soon } }\n").contains("expire_in"));
        let p = pipe(
            "j: { script: x, artifacts: { expire_in: never, when: always } }\n",
            &[],
        );
        assert_eq!(
            job(&p, "j")
                .artifacts
                .as_ref()
                .unwrap()
                .expire_in
                .as_deref(),
            Some("never")
        );
    }

    #[test]
    fn accepts_its_own_ci_file() {
        let p = pipe(
            include_str!("../../.gitlab-ci.yml"),
            &[("CI_COMMIT_BRANCH", "main")],
        );
        assert_eq!(names(&p), ["cargo-deny", "web", "rust"]);
        let rust = p.jobs.iter().find(|j| j.name == "rust").unwrap();
        assert_eq!(rust.needs.as_ref().unwrap()[0].job, "web");
    }
}
