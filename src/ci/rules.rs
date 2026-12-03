//! GitLab CI `rules:if` expressions.

use regex::{Regex, RegexBuilder};

const MAX_NESTING: usize = 64;

/// A sub-expression value: GitLab's evaluator works on nil, strings, booleans and regexps.
enum Val {
    Nil,
    Str(String),
    Bool(bool),
    Re(Regex),
}

impl Val {
    /// Truth value (GitLab's `present?`): undefined and blank strings are false.
    fn present(&self) -> bool {
        match self {
            Val::Nil => false,
            Val::Str(s) => !s.trim().is_empty(),
            Val::Bool(b) => *b,
            Val::Re(_) => true,
        }
    }
}

/// Evaluate a GitLab CI `rules:if` expression.
///
/// Quoted strings are compared literally: `$VAR` inside quotes is not expanded, and there are
/// no escape sequences (as in GitLab's lexer).
pub fn eval(expr: &str, vars: &dyn Fn(&str) -> Option<String>) -> Result<bool, String> {
    let mut p = P {
        s: expr,
        i: 0,
        depth: 0,
        vars,
    };
    let v = p.or()?;
    p.ws();
    if p.i < p.s.len() {
        return Err(p.err("unexpected token"));
    }
    Ok(v.present())
}

/// Recursive-descent parser that evaluates while parsing (every operand is parsed, so syntax
/// errors are reported even in branches that do not decide the result).
struct P<'a> {
    s: &'a str,
    i: usize,
    depth: usize,
    vars: &'a dyn Fn(&str) -> Option<String>,
}

impl<'a> P<'a> {
    fn rest(&self) -> &'a str {
        &self.s[self.i..]
    }

    fn ws(&mut self) {
        self.i = self.s.len() - self.rest().trim_start().len();
    }

    fn eat(&mut self, tok: &str) -> bool {
        self.ws();
        let hit = self.rest().starts_with(tok);
        if hit {
            self.i += tok.len();
        }
        hit
    }

    fn err(&self, msg: &str) -> String {
        format!("invalid expression: {msg} at position {}", self.i)
    }

    fn or(&mut self) -> Result<Val, String> {
        let mut v = self.and()?;
        while self.eat("||") {
            let r = self.and()?;
            v = Val::Bool(v.present() || r.present());
        }
        Ok(v)
    }

    fn and(&mut self) -> Result<Val, String> {
        let mut v = self.cmp()?;
        while self.eat("&&") {
            let r = self.cmp()?;
            v = Val::Bool(v.present() && r.present());
        }
        Ok(v)
    }

    fn cmp(&mut self) -> Result<Val, String> {
        if self.eat("(") {
            self.depth += 1;
            if self.depth > MAX_NESTING {
                return Err(self.err("parentheses nested too deeply"));
            }
            let v = self.or()?;
            if !self.eat(")") {
                return Err(self.err("missing `)`"));
            }
            self.depth -= 1;
            return Ok(v);
        }
        let l = self.atom()?;
        for op in ["==", "!=", "=~", "!~"] {
            if self.eat(op) {
                let r = self.atom()?;
                return Ok(Val::Bool(match op {
                    "==" => same(&l, &r),
                    "!=" => !same(&l, &r),
                    "=~" => self.matches(l, r)?,
                    _ => !self.matches(l, r)?,
                }));
            }
        }
        Ok(l)
    }

    fn atom(&mut self) -> Result<Val, String> {
        self.ws();
        let r = self.rest();
        if let Some(q @ ('"' | '\'')) = r.chars().next() {
            let end = r[1..]
                .find(q)
                .ok_or_else(|| self.err("unterminated string"))?;
            let s = r[1..1 + end].to_string();
            self.i += end + 2;
            return Ok(Val::Str(s));
        }
        if r.starts_with('/') {
            // The literal ends at the first unescaped `/`.
            let b = r.as_bytes();
            let mut j = 1;
            while j < b.len() && b[j] != b'/' {
                j += if b[j] == b'\\' { 2 } else { 1 };
            }
            if j >= b.len() {
                return Err(self.err("unterminated regular expression"));
            }
            let flags = r[j + 1..].len()
                - r[j + 1..]
                    .trim_start_matches(|c: char| c.is_ascii_alphanumeric())
                    .len();
            let re = regex(&r[1..j], &r[j + 1..j + 1 + flags]).map_err(|e| self.err(&e))?;
            self.i += j + 1 + flags;
            return Ok(Val::Re(re));
        }
        if let Some(v) = r.strip_prefix('$') {
            let (name, used) = match v.strip_prefix('{') {
                Some(inner) => {
                    let end = inner
                        .find('}')
                        .ok_or_else(|| self.err("unterminated `${`"))?;
                    (&inner[..end], end + 2)
                }
                None => {
                    let n = v.len()
                        - v.trim_start_matches(|c: char| c.is_ascii_alphanumeric() || c == '_')
                            .len();
                    (&v[..n], n)
                }
            };
            if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
                return Err(self.err("invalid variable name"));
            }
            let val = (self.vars)(name).map_or(Val::Nil, Val::Str);
            self.i += 1 + used;
            return Ok(val);
        }
        if let Some(after) = r.strip_prefix("null")
            && !after.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_')
        {
            self.i += 4;
            return Ok(Val::Nil);
        }
        Err(self.err("expected a variable, string, regular expression or null"))
    }

    /// `=~`: an undefined left side matches as `""`; an undefined right side never matches.
    fn matches(&self, l: Val, r: Val) -> Result<bool, String> {
        let re = match r {
            Val::Nil => return Ok(false),
            Val::Re(re) => re,
            // A variable on the right must hold a `/pattern/flags` literal.
            Val::Str(s) => {
                let mut p = P {
                    s: &s,
                    i: 0,
                    depth: 0,
                    vars: self.vars,
                };
                match p.atom() {
                    Ok(Val::Re(re)) if p.rest().trim().is_empty() => re,
                    Err(e) => return Err(e),
                    _ => return Err(format!("`{s}` is not a regular expression literal")),
                }
            }
            Val::Bool(_) => return Err(self.err("right side of `=~` must be a regular expression")),
        };
        match l {
            Val::Nil => Ok(re.is_match("")),
            Val::Str(s) => Ok(re.is_match(&s)),
            _ => Err(self.err("left side of `=~` must be a variable or string")),
        }
    }
}

fn same(a: &Val, b: &Val) -> bool {
    match (a, b) {
        (Val::Nil, Val::Nil) => true,
        (Val::Str(a), Val::Str(b)) => a == b,
        _ => false,
    }
}

/// GitLab compiles patterns with RE2 and passes `/…/flags` as inline flags; Rust's `regex`
/// has the same syntax and semantics.
fn regex(pat: &str, flags: &str) -> Result<Regex, String> {
    if let Some(c) = flags.chars().find(|c| !"ismU".contains(*c)) {
        return Err(format!("unknown regular expression flag `{c}`"));
    }
    let src = if flags.is_empty() {
        pat.to_string()
    } else {
        format!("(?{flags}){pat}")
    };
    // Patterns are untrusted: cap the compiled size.
    RegexBuilder::new(&src)
        .size_limit(1 << 20)
        .build()
        .map_err(|e| format!("invalid regular expression /{pat}/: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(expr: &str) -> Result<bool, String> {
        let vars = |k: &str| match k {
            "BRANCH" => Some("main".to_string()),
            "TAG" => Some("v1.2.3".to_string()),
            "EMPTY" => Some(String::new()),
            "BLANK" => Some("  ".to_string()),
            "RE" => Some("/^v\\d+/".to_string()),
            "NOT_RE" => Some("plain".to_string()),
            _ => None,
        };
        eval(expr, &vars)
    }

    fn t(expr: &str) -> bool {
        ev(expr).unwrap_or_else(|e| panic!("{expr}: {e}"))
    }

    #[test]
    fn comparisons_and_null() {
        assert!(t(r#"$BRANCH == "main""#));
        assert!(t("${BRANCH} == 'main'"));
        assert!(t(r#"$BRANCH != "dev""#));
        assert!(t("$UNDEF == null"));
        assert!(t("null == $UNDEF"));
        assert!(!t("$EMPTY == null"));
        assert!(t(r#"$EMPTY == """#));
        assert!(!t(r#"$UNDEF == """#));
        assert!(t("$BRANCH != null"));
        assert!(t(r#""a" == "a""#));
        // Variables inside quotes are not expanded.
        assert!(!t(r#"$BRANCH == "$BRANCH""#));
    }

    #[test]
    fn bare_variables() {
        assert!(t("$BRANCH"));
        assert!(!t("$EMPTY"));
        assert!(!t("$BLANK"));
        assert!(!t("$UNDEF"));
    }

    #[test]
    fn regex_matching() {
        assert!(t("$TAG =~ /^v\\d+\\.\\d+/"));
        assert!(t("$BRANCH =~ /MAIN/i"));
        assert!(!t("$BRANCH =~ /MAIN/"));
        assert!(t("$BRANCH !~ /^release/"));
        assert!(!t("$UNDEF =~ /x/"));
        assert!(t("$UNDEF !~ /x/"));
        assert!(t("$UNDEF =~ /^$/"));
        assert!(t("$TAG =~ $RE"));
        assert!(!t("$TAG =~ $UNDEF"));
        assert!(t("$BRANCH =~ /a\\/b|main/"));
        // The literal ends at the first unescaped slash.
        assert!(t("$BRANCH =~ /main/ && $TAG =~ /v1/"));
        assert!(!t("$BRANCH =~ /x/ && $TAG =~ /v1/"));
    }

    #[test]
    fn boolean_operators_and_precedence() {
        assert!(t(r#"$BRANCH == "main" && $TAG"#));
        assert!(t(r#"$BRANCH == "dev" || $TAG == "v1.2.3""#));
        // && binds tighter than ||.
        assert!(t(r#"$BRANCH == "main" || $UNDEF && $UNDEF"#));
        assert!(!t(r#"($BRANCH == "main" || $UNDEF) && $UNDEF"#));
        assert!(t(r#"(($BRANCH == "dev") || ($TAG =~ /^v/)) && $BRANCH"#));
        // Operands are booleans: empty and undefined are false.
        assert!(!t("$EMPTY && $BRANCH"));
        assert!(t("$EMPTY || $BRANCH"));
        assert!(!t("$EMPTY || $UNDEF"));
    }

    #[test]
    fn errors() {
        for bad in [
            "",
            "$BRANCH ==",
            "$BRANCH == \"main",
            "$BRANCH =~ /(/",
            "$BRANCH =~ /x/g",
            "$BRANCH =~ /unterminated",
            "($BRANCH",
            "$BRANCH == \"a\" extra",
            "$BRANCH = \"a\"",
            "$TAG =~ $NOT_RE",
            "$TAG =~ \"x\"",
        ] {
            assert!(ev(bad).is_err(), "{bad:?} should fail");
        }
        let deep = format!("{}$BRANCH{}", "(".repeat(100_000), ")".repeat(100_000));
        assert!(ev(&deep).unwrap_err().contains("nested too deeply"));
        let ok = format!(
            "{}$BRANCH{}",
            "(".repeat(MAX_NESTING),
            ")".repeat(MAX_NESTING)
        );
        assert!(t(&ok));
        let long = vec!["$UNDEF"; 50_000].join(" || ");
        assert!(!t(&long));
    }
}
