//! GitLab-style request parameters: query string, JSON or form body, all merged
//! (Grape accepts any of them), plus offset pagination with GitLab headers.

use axum::extract::{FromRequest, Request};
use axum::http::{HeaderMap, HeaderValue, header};
use axum::response::{IntoResponse, Response};
use serde_json::{Map, Value};

use crate::error::{ApiError, ApiResult};

#[derive(Debug, Default, Clone)]
pub struct Params {
    pub map: Map<String, Value>,
    pub path: String,
    pub query: String,
}

const MAX_BODY: usize = 4 << 20;

impl<S: Send + Sync> FromRequest<S> for Params {
    type Rejection = ApiError;

    async fn from_request(req: Request, _state: &S) -> Result<Self, Self::Rejection> {
        let path = req.uri().path().to_string();
        let query = req.uri().query().unwrap_or("").to_string();
        let ctype = req
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_ascii_lowercase();
        let mut map = parse_form(&query);
        // Not the `Bytes` extractor: its 2 MB default limit would shadow MAX_BODY.
        let body = axum::body::to_bytes(req.into_body(), MAX_BODY)
            .await
            .map_err(|e| {
                if e.into_inner().is::<http_body_util::LengthLimitError>() {
                    ApiError::too_large("Request body too large")
                } else {
                    ApiError::bad_request("invalid body")
                }
            })?;
        if !body.is_empty() {
            if ctype.starts_with("application/json")
                || (ctype.is_empty() && body.first() == Some(&b'{'))
            {
                match serde_json::from_slice::<Value>(&body) {
                    Ok(Value::Object(o)) => map.extend(o),
                    Ok(_) => return Err(ApiError::bad_request("JSON body must be an object")),
                    Err(_) => return Err(ApiError::bad_request("invalid JSON body")),
                }
            } else if ctype.starts_with("application/x-www-form-urlencoded") || ctype.is_empty() {
                let s = std::str::from_utf8(&body)
                    .map_err(|_| ApiError::bad_request("invalid form body"))?;
                map.extend(parse_form(s));
            }
        }
        Ok(Params { map, path, query })
    }
}

/// Parses `a=1&b[]=2&b[]=3&c[d]=4&v[][key]=K&v[][value]=V` into JSON.
/// How much of a refused request body is still read (and dropped) past the limit.
pub fn drain_cap(limit: u64) -> u64 {
    limit.saturating_mul(2).max(64 << 20)
}

/// Reads and drops the rest of a refused upload, at most `cap` bytes. Reverse proxies such as
/// nginx are not full-duplex: a response sent before the request body is consumed reaches the
/// client as a 502 instead of the actual error.
pub async fn drain_field(mut field: axum::extract::multipart::Field<'_>, mut cap: u64) {
    while let Ok(Some(chunk)) = field.chunk().await {
        let Some(left) = cap.checked_sub(chunk.len() as u64) else {
            return;
        };
        cap = left;
    }
}

pub fn parse_form(s: &str) -> Map<String, Value> {
    let mut map = Map::new();
    let pairs: Vec<(String, String)> = serde_urlencoded::from_str(s).unwrap_or_default();
    for (k, v) in pairs {
        let v = Value::String(v);
        if let Some(base) = k.strip_suffix("[]") {
            let e = map
                .entry(base.to_string())
                .or_insert_with(|| Value::Array(vec![]));
            if let Value::Array(a) = e {
                a.push(v);
            }
        } else if let Some((base, rest)) = k.split_once("[]")
            && let Some(field) = rest.strip_prefix('[').and_then(|r| r.strip_suffix(']'))
        {
            let e = map
                .entry(base.to_string())
                .or_insert_with(|| Value::Array(vec![]));
            if let Value::Array(a) = e {
                let need_new = match a.last() {
                    Some(Value::Object(o)) => o.contains_key(field),
                    _ => true,
                };
                if need_new {
                    a.push(Value::Object(Map::new()));
                }
                if let Some(Value::Object(o)) = a.last_mut() {
                    o.insert(field.to_string(), v);
                }
            }
        } else if let Some((base, rest)) = k.split_once('[')
            && let Some(field) = rest.strip_suffix(']')
        {
            let e = map
                .entry(base.to_string())
                .or_insert_with(|| Value::Object(Map::new()));
            if let Value::Object(o) = e {
                o.insert(field.to_string(), v);
            }
        } else {
            map.insert(k, v);
        }
    }
    map
}

impl Params {
    pub fn from_map(map: Map<String, Value>) -> Self {
        Params {
            map,
            ..Default::default()
        }
    }
    pub fn has(&self, k: &str) -> bool {
        self.map.contains_key(k)
    }
    pub fn value(&self, k: &str) -> Option<&Value> {
        self.map.get(k).filter(|v| !v.is_null())
    }
    pub fn str(&self, k: &str) -> Option<String> {
        match self.map.get(k)? {
            Value::String(s) => Some(s.clone()),
            Value::Number(n) => Some(n.to_string()),
            Value::Bool(b) => Some(b.to_string()),
            _ => None,
        }
    }
    /// Non-empty trimmed string.
    pub fn text(&self, k: &str) -> Option<String> {
        self.str(k)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    }
    pub fn req(&self, k: &str) -> ApiResult<String> {
        match self.str(k) {
            Some(s) if !s.trim().is_empty() => Ok(s),
            Some(_) => Err(ApiError::param(format!("{k} is empty"))),
            None => Err(ApiError::param(format!("{k} is missing"))),
        }
    }
    pub fn i64(&self, k: &str) -> ApiResult<Option<i64>> {
        match self.map.get(k) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::Number(n)) => n
                .as_i64()
                .map(Some)
                .ok_or_else(|| ApiError::param(format!("{k} is invalid"))),
            Some(Value::String(s)) if s.is_empty() => Ok(None),
            Some(Value::String(s)) => s
                .trim()
                .parse()
                .map(Some)
                .map_err(|_| ApiError::param(format!("{k} is invalid"))),
            _ => Err(ApiError::param(format!("{k} is invalid"))),
        }
    }
    pub fn req_i64(&self, k: &str) -> ApiResult<i64> {
        self.i64(k)?
            .ok_or_else(|| ApiError::param(format!("{k} is missing")))
    }
    pub fn bool(&self, k: &str) -> ApiResult<Option<bool>> {
        match self.map.get(k) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::Bool(b)) => Ok(Some(*b)),
            Some(Value::Number(n)) => Ok(Some(n.as_i64() != Some(0))),
            Some(Value::String(s)) => match s.to_ascii_lowercase().as_str() {
                "true" | "1" | "yes" | "t" | "on" => Ok(Some(true)),
                "false" | "0" | "no" | "f" | "off" | "" => Ok(Some(false)),
                _ => Err(ApiError::param(format!("{k} is invalid"))),
            },
            _ => Err(ApiError::param(format!("{k} is invalid"))),
        }
    }
    pub fn flag(&self, k: &str) -> ApiResult<bool> {
        Ok(self.bool(k)?.unwrap_or(false))
    }
    /// Array or comma-separated string → list of strings.
    pub fn list(&self, k: &str) -> Option<Vec<String>> {
        match self.map.get(k)? {
            Value::Array(a) => Some(
                a.iter()
                    .filter_map(|v| match v {
                        Value::String(s) => Some(s.trim().to_string()),
                        Value::Number(n) => Some(n.to_string()),
                        _ => None,
                    })
                    .filter(|s| !s.is_empty())
                    .collect(),
            ),
            Value::String(s) => Some(
                s.split(',')
                    .map(|x| x.trim().to_string())
                    .filter(|x| !x.is_empty())
                    .collect(),
            ),
            Value::Null => Some(vec![]),
            Value::Number(n) => Some(vec![n.to_string()]),
            _ => None,
        }
    }
    pub fn ids(&self, k: &str) -> ApiResult<Option<Vec<i64>>> {
        match self.list(k) {
            None => Ok(None),
            Some(v) => v
                .iter()
                .filter(|s| s.as_str() != "0")
                .map(|s| {
                    s.parse::<i64>()
                        .map_err(|_| ApiError::param(format!("{k} is invalid")))
                })
                .collect::<ApiResult<Vec<_>>>()
                .map(Some),
        }
    }
    pub fn page(&self) -> ApiResult<Page> {
        let page = self.i64("page")?.unwrap_or(1).max(1);
        let per_page = self.i64("per_page")?.unwrap_or(20).clamp(1, 100);
        Ok(Page { page, per_page })
    }
    /// `order_by` restricted to an allow-list (400 otherwise, C29); `sort` asc/desc (default desc).
    pub fn order(
        &self,
        allowed: &[(&str, &'static str)],
        default: &'static str,
    ) -> ApiResult<(&'static str, &'static str)> {
        let col = match self.str("order_by") {
            None => default,
            Some(o) => allowed
                .iter()
                .find(|(k, _)| *k == o)
                .map(|(_, c)| *c)
                .ok_or_else(|| ApiError::param("order_by does not have a valid value"))?,
        };
        let dir = match self.str("sort").as_deref() {
            Some("asc") => "ASC",
            None | Some("desc") => "DESC",
            Some(_) => return Err(ApiError::param("sort does not have a valid value")),
        };
        Ok((col, dir))
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Page {
    pub page: i64,
    pub per_page: i64,
}

impl Page {
    pub fn offset(&self) -> i64 {
        (self.page - 1) * self.per_page
    }
    pub fn limit(&self) -> i64 {
        self.per_page
    }
}

/// JSON array response with GitLab pagination headers. `total = None` omits the
/// total headers (GitLab does this for commits); `has_more` decides X-Next-Page then.
pub fn paginated(
    base_url: &str,
    p: &Params,
    page: Page,
    items: Vec<Value>,
    total: Option<i64>,
) -> Response {
    let has_more = match total {
        Some(t) => page.page * page.per_page < t,
        None => items.len() as i64 == page.per_page,
    };
    let mut r = axum::Json(Value::Array(items)).into_response();
    let h = r.headers_mut();
    pagination_headers(h, base_url, p, page, total, has_more);
    r
}

pub fn pagination_headers(
    h: &mut HeaderMap,
    base_url: &str,
    p: &Params,
    page: Page,
    total: Option<i64>,
    has_more: bool,
) {
    let set = |h: &mut HeaderMap, k: &'static str, v: String| {
        if let Ok(v) = HeaderValue::from_str(&v) {
            h.insert(k, v);
        }
    };
    set(h, "x-page", page.page.to_string());
    set(h, "x-per-page", page.per_page.to_string());
    set(
        h,
        "x-next-page",
        if has_more {
            (page.page + 1).to_string()
        } else {
            String::new()
        },
    );
    set(
        h,
        "x-prev-page",
        if page.page > 1 {
            (page.page - 1).to_string()
        } else {
            String::new()
        },
    );
    let mut links = vec![];
    let link = |n: i64, rel: &str| {
        let mut q: Vec<(String, String)> = serde_urlencoded::from_str(&p.query).unwrap_or_default();
        q.retain(|(k, _)| k != "page" && k != "per_page");
        q.push(("page".into(), n.to_string()));
        q.push(("per_page".into(), page.per_page.to_string()));
        let qs = serde_urlencoded::to_string(&q).unwrap_or_default();
        format!("<{base_url}{}?{qs}>; rel=\"{rel}\"", p.path)
    };
    if page.page > 1 {
        links.push(link(page.page - 1, "prev"));
    }
    if has_more {
        links.push(link(page.page + 1, "next"));
    }
    links.push(link(1, "first"));
    if let Some(t) = total {
        let pages = ((t + page.per_page - 1) / page.per_page).max(1);
        set(h, "x-total", t.to_string());
        set(h, "x-total-pages", pages.to_string());
        links.push(link(pages, "last"));
    }
    set(h, "link", links.join(", "));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn form_parsing() {
        let m = parse_form("a=1&b[]=2&b[]=3&c[d]=4&v[][key]=K&v[][value]=V&v[][key]=K2");
        assert_eq!(m["a"], "1");
        assert_eq!(m["b"], serde_json::json!(["2", "3"]));
        assert_eq!(m["c"]["d"], "4");
        assert_eq!(
            m["v"],
            serde_json::json!([{"key":"K","value":"V"},{"key":"K2"}])
        );
        let p = Params::from_map(m);
        assert_eq!(p.ids("b").unwrap(), Some(vec![2, 3]));
        assert_eq!(p.i64("a").unwrap(), Some(1));
    }
}
