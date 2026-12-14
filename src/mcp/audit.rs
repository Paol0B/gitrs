//! Activity log (§10): one `mcp_calls` row per `tools/call` of a valid token, written before the
//! response. Arguments are stored reduced; response bodies never are.

use serde_json::{Value, json};

use crate::db;
use crate::state::App;

const ARGS_MAX: usize = 8 << 10;
const RESULT_MAX: usize = 1 << 10;
const TEXT_KEEP: usize = 500;

/// One `tools/call`, written once the size of the answer is known.
pub struct Record {
    pub token_id: i64,
    pub user_id: i64,
    pub project_id: Option<i64>,
    pub tool: String,
    /// The tool's level; -1 for a tool that does not exist.
    pub level: i64,
    pub args: Value,
    pub outcome: &'static str,
    pub error_code: Option<&'static str>,
    /// Block 1 of the answer (write and destructive tools, and errors), cut at 1 KiB.
    pub result: Option<String>,
    pub duration_ms: i64,
    pub client: Option<String>,
    pub ip: String,
}

fn chars(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

/// §10 reductions: secrets redacted, file contents as their size, long texts shortened.
pub fn reduce(tool: &str, args: &Value) -> Value {
    let mut v = args.clone();
    if let Some(o) = v.as_object_mut() {
        if tool == "set_variable" && o.contains_key("value") {
            o.insert("value".into(), json!("[redacted]"));
        }
        // Variables given to a pipeline: whatever their shape, only their names are kept.
        if let Some(vars) = o.get_mut("variables") {
            match vars {
                Value::Object(m) => m.values_mut().for_each(|v| *v = json!("[redacted]")),
                Value::Array(l) => {
                    for v in l.iter_mut() {
                        match v.get_mut("value") {
                            Some(x) => *x = json!("[redacted]"),
                            None => *v = json!("[redacted]"),
                        }
                    }
                }
                other => *other = json!("[redacted]"),
            }
        }
        if tool == "commit_files"
            && let Some(Value::Array(actions)) = o.get_mut("actions")
        {
            for a in actions.iter_mut() {
                if let Some(c) = a.get("content").and_then(Value::as_str) {
                    let n = c.len();
                    a["content"] = json!(format!("[{n} bytes]"));
                }
            }
        }
        for k in ["description", "body", "message"] {
            if let Some(Value::String(s)) = o.get(k) {
                let total = s.chars().count();
                if total > TEXT_KEEP {
                    let short = format!("{}… [{total} chars]", chars(s, TEXT_KEEP));
                    o.insert(k.into(), json!(short));
                }
            }
        }
    }
    let text = v.to_string();
    if text.len() > ARGS_MAX {
        return json!({"_truncated": chars(&text, ARGS_MAX)});
    }
    v
}

pub async fn write(app: &App, r: Record, response_bytes: i64) {
    let result = r.result.map(|text| {
        let mut end = text.len().min(RESULT_MAX);
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text[..end].to_string()
    });
    let res = sqlx::query(
        "INSERT INTO mcp_calls (token_id, user_id, project_id, tool, level, args, outcome, error_code, result, duration_ms, response_bytes, client, ip, created_at) \
         VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
    )
    .bind(r.token_id)
    .bind(r.user_id)
    .bind(r.project_id)
    .bind(&r.tool)
    .bind(r.level)
    .bind(reduce(&r.tool, &r.args).to_string())
    .bind(r.outcome)
    .bind(r.error_code)
    .bind(result)
    .bind(r.duration_ms)
    .bind(response_bytes)
    .bind(r.client)
    .bind(r.ip)
    .bind(db::now())
    .execute(&app.db)
    .await;
    if let Err(err) = res {
        tracing::error!(error = %err, tool = r.tool, "writing mcp_calls failed");
    }
}

/// Retention (`mcp.audit_retention`), run by the periodic housekeeping.
pub async fn expire(app: &App) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM mcp_calls WHERE created_at < ?")
        .bind(db::in_secs(-(app.cfg.mcp_audit_retention as i64)))
        .execute(&app.db)
        .await
        .map(|_| ())
}
