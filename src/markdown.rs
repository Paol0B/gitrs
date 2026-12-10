//! GitLab Flavored Markdown subset: comrak GFM with raw HTML disabled, plus `#iid`, `!iid`,
//! `~label`, `%milestone` and `@user` references turned into links (as AST nodes, so no HTML
//! injection is possible).

use comrak::nodes::{AstNode, NodeLink, NodeValue};
use comrak::{Arena, Options, format_html, parse_document};

use crate::models::Project;

fn options() -> Options<'static> {
    let mut o = Options::default();
    o.extension.strikethrough = true;
    o.extension.table = true;
    o.extension.autolink = true;
    o.extension.tasklist = true;
    o.extension.footnotes = true;
    o.extension.shortcodes = true;
    o.render.r#unsafe = false;
    o.render.escape = false;
    o.render.tasklist_classes = true;
    o
}

/// Renders markdown to sanitized HTML. `project` enables issue/MR references and relative upload links.
pub fn render(text: &str, project: Option<&Project>) -> String {
    if text.is_empty() {
        return String::new();
    }
    let arena = Arena::new();
    let opts = options();
    let root = parse_document(&arena, text, &opts);
    let base = project.map(|p| format!("/{}", p.full_path()));
    let mut texts = vec![];
    for node in root.descendants() {
        let in_link_or_code = node.ancestors().skip(1).any(|a| {
            matches!(
                a.data.borrow().value,
                NodeValue::Link(_)
                    | NodeValue::Image(_)
                    | NodeValue::Code(_)
                    | NodeValue::CodeBlock(_)
            )
        });
        match &mut node.data.borrow_mut().value {
            NodeValue::Text(_) if !in_link_or_code => texts.push(node),
            NodeValue::Link(l) | NodeValue::Image(l) => {
                // `/uploads/<secret>/<file>` as returned by the upload API is relative to the project.
                if let Some(b) = &base
                    && l.url.starts_with("/uploads/")
                {
                    l.url = format!("{b}{}", l.url);
                }
            }
            _ => {}
        }
    }
    for node in texts {
        linkify(&arena, node, base.as_deref());
    }
    let mut html = String::new();
    let _ = format_html(root, &opts, &mut html);
    html
}

enum Piece {
    Text(String),
    Link(String, String),
}

fn split_refs(s: &str, base: Option<&str>) -> Vec<Piece> {
    let mut out = vec![];
    let mut buf = String::new();
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let prev_ok = i == 0
            || !(chars[i - 1].is_alphanumeric() || chars[i - 1] == '_' || chars[i - 1] == '/');
        if let Some(base) = base.filter(|_| prev_ok && (c == '#' || c == '!')) {
            let mut j = i + 1;
            while j < chars.len() && chars[j].is_ascii_digit() {
                j += 1;
            }
            let next_ok = j >= chars.len() || !chars[j].is_alphanumeric();
            if j > i + 1 && next_ok {
                let num: String = chars[i + 1..j].iter().collect();
                let kind = if c == '#' { "issues" } else { "merge_requests" };
                out.push(Piece::Text(std::mem::take(&mut buf)));
                out.push(Piece::Link(
                    format!("{base}/-/{kind}/{num}"),
                    format!("{c}{num}"),
                ));
                i = j;
                continue;
            }
        }
        // `~label`, `~"label name"`, `%milestone`, `%"milestone name"`: links to the filtered issue
        // list (shortcut: linked whether or not the label exists, unlike GitLab; needs a DB lookup).
        if let Some(base) = base.filter(|_| prev_ok && (c == '~' || c == '%')) {
            let (name, end) = if chars.get(i + 1) == Some(&'"') {
                match chars[i + 2..].iter().position(|&x| x == '"') {
                    Some(n) if n > 0 => (
                        chars[i + 2..i + 2 + n].iter().collect::<String>(),
                        i + 3 + n,
                    ),
                    _ => (String::new(), i),
                }
            } else if chars.get(i + 1).is_some_and(|x| x.is_alphabetic()) {
                let mut j = i + 1;
                while j < chars.len()
                    && (chars[j].is_alphanumeric()
                        || matches!(chars[j], '_' | '-' | '.' | '?' | '&')
                        || (c == '~' && chars[j] == ':' && chars.get(j + 1) == Some(&':')))
                {
                    j += if chars[j] == ':' { 2 } else { 1 };
                }
                while j > i + 1 && matches!(chars[j - 1], '.' | '?' | '&') {
                    j -= 1;
                }
                (chars[i + 1..j].iter().collect(), j)
            } else {
                (String::new(), i)
            };
            if !name.is_empty() {
                let key = if c == '~' { "labels" } else { "milestone" };
                let enc = percent_encoding::utf8_percent_encode(
                    &name,
                    percent_encoding::NON_ALPHANUMERIC,
                );
                out.push(Piece::Text(std::mem::take(&mut buf)));
                out.push(Piece::Link(
                    format!("{base}/-/issues?{key}={enc}"),
                    chars[i..end].iter().collect(),
                ));
                i = end;
                continue;
            }
        }
        if prev_ok && c == '@' {
            let mut j = i + 1;
            // `@group/subgroup` too: the SPA resolves the path to a user or a group (E6.1).
            while j < chars.len()
                && (chars[j].is_ascii_alphanumeric() || matches!(chars[j], '_' | '-' | '.' | '/'))
            {
                j += 1;
            }
            while j > i + 1 && matches!(chars[j - 1], '.' | '-' | '/') {
                j -= 1;
            }
            if j > i + 1 {
                let name: String = chars[i + 1..j].iter().collect();
                out.push(Piece::Text(std::mem::take(&mut buf)));
                out.push(Piece::Link(format!("/{name}"), format!("@{name}")));
                i = j;
                continue;
            }
        }
        buf.push(c);
        i += 1;
    }
    out.push(Piece::Text(buf));
    out
}

fn linkify<'a>(arena: &'a Arena<'a>, node: &'a AstNode<'a>, base: Option<&str>) {
    let text = match &node.data.borrow().value {
        NodeValue::Text(t) => t.to_string(),
        _ => return,
    };
    let pieces = split_refs(&text, base);
    if pieces.len() <= 1 {
        return;
    }
    for p in pieces {
        let new = match p {
            Piece::Text(t) if t.is_empty() => continue,
            Piece::Text(t) => &*arena.alloc(AstNode::from(NodeValue::Text(t.into()))),
            Piece::Link(url, label) => {
                let link: &'a AstNode<'a> = arena.alloc(AstNode::from(NodeValue::Link(Box::new(
                    NodeLink::new(url, String::new()),
                ))));
                link.append(arena.alloc(AstNode::from(NodeValue::Text(label.into()))));
                link
            }
        };
        node.insert_before(new);
    }
    node.detach();
}

/// Task list items in document order: (checked, byte offset of the box's symbol, item text).
pub fn tasks(text: &str) -> Vec<(bool, usize, String)> {
    let arena = Arena::new();
    let root = parse_document(&arena, text, &options());
    let starts: Vec<usize> = std::iter::once(0)
        .chain(text.match_indices('\n').map(|(i, _)| i + 1))
        .collect();
    let mut out = vec![];
    for node in root.descendants() {
        if let NodeValue::TaskItem(t) = &node.data.borrow().value {
            let pos = t.symbol_sourcepos.start;
            let Some(off) = starts
                .get(pos.line.saturating_sub(1))
                .map(|s| s + pos.column.saturating_sub(1))
            else {
                continue;
            };
            let line_end = text[off..].find('\n').map_or(text.len(), |e| off + e);
            let label = text[off..line_end]
                .split_once(']')
                .map_or("", |(_, r)| r)
                .trim()
                .to_string();
            out.push((t.symbol.is_some(), off, label));
        }
    }
    out
}

/// Sets the `index`-th task box of `text` to `checked`. None if there is no such box; the text
/// unchanged if the box already has that state (so concurrent clicks do not undo each other).
pub fn set_task(text: &str, index: usize, checked: bool) -> Option<(String, String)> {
    let (_, off, label) = tasks(text).into_iter().nth(index)?;
    let cur = text[off..].chars().next()?;
    let mut s = text.to_string();
    if (cur != ' ') != checked {
        s.replace_range(off..off + cur.len_utf8(), if checked { "x" } else { " " });
    }
    Some((s, label))
}

/// `@username` mentions in a text (for todos), excluding code spans/blocks.
pub fn mentions(text: &str) -> Vec<String> {
    let arena = Arena::new();
    let root = parse_document(&arena, text, &options());
    let mut out = vec![];
    for node in root.descendants() {
        if let NodeValue::Text(t) = &node.data.borrow().value {
            for p in split_refs(t, None) {
                if let Piece::Link(_, label) = p {
                    let name = label.trim_start_matches('@').to_string();
                    if !out.contains(&name) {
                        out.push(name);
                    }
                }
            }
        }
    }
    out
}

/// `Closes #N` / `Fixes #N` / `Resolves #N` (GitLab's default closing pattern, simplified to same-project refs).
pub fn closing_issue_refs(text: &str) -> Vec<i64> {
    let re = regex::Regex::new(
        r"(?i)\b(?:clos(?:e[sd]?|ing)|fix(?:e[sd]|ing)?|resolv(?:e[sd]?|ing)|implement(?:s|ed|ing)?)(?::?)\s+((?:#\d+(?:\s*(?:,|and|&)\s*)?)+)",
    )
    .expect("regex");
    let num = regex::Regex::new(r"#(\d+)").expect("regex");
    let mut out = vec![];
    for c in re.captures_iter(text) {
        for n in num.captures_iter(&c[1]) {
            if let Ok(v) = n[1].parse()
                && !out.contains(&v)
            {
                out.push(v);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project() -> Project {
        Project {
            id: 1,
            namespace_id: 1,
            path: "proj".into(),
            name: "Proj".into(),
            description: String::new(),
            visibility: "private".into(),
            default_branch: None,
            merge_method: "merge".into(),
            squash_option: "default_off".into(),
            only_allow_merge_if_pipeline_succeeds: false,
            only_allow_merge_if_all_discussions_are_resolved: false,
            approvals_before_merge: 0,
            remove_source_branch_after_merge: true,
            ci_config_path: ".gitlab-ci.yml".into(),
            created_by_id: None,
            created_at: String::new(),
            updated_at: String::new(),
            last_activity_at: String::new(),
            avatar: None,
            merge_requests_author_approval: false,
            reset_approvals_on_push: true,
            forked_from_id: None,
            import_status: "none".into(),
            import_error: None,
            lfs_enabled: true,
            shared_runners_enabled: true,
            owner_username: "alice".into(),
            owner_name: "Alice".into(),
            owner_id: Some(1),
            namespace_kind: "user".into(),
            namespace_traversal: "/1/".into(),
            namespace_full_name: "Alice".into(),
        }
    }

    #[test]
    fn renders_refs_and_escapes_html() {
        let p = project();
        let h = render(
            "See #12 and !3, ping @bob. <script>x</script> `#9`",
            Some(&p),
        );
        assert!(
            h.contains(r#"<a href="/alice/proj/-/issues/12">#12</a>"#),
            "{h}"
        );
        assert!(h.contains(r#"<a href="/alice/proj/-/merge_requests/3">!3</a>"#));
        assert!(h.contains(r#"<a href="/bob">@bob</a>."#));
        let h2 = render(
            r#"added ~"needs review" ~bug ~prio::high. to %"v1.0" and %v2 50% ~/x"#,
            Some(&p),
        );
        assert!(h2.contains(r#"<a href="/alice/proj/-/issues?labels=needs%20review">~&quot;needs review&quot;</a>"#), "{h2}");
        assert!(h2.contains(r#"<a href="/alice/proj/-/issues?labels=bug">~bug</a>"#));
        assert!(
            h2.contains(r#"<a href="/alice/proj/-/issues?labels=prio%3A%3Ahigh">~prio::high</a>."#)
        );
        assert!(
            h2.contains(r#"<a href="/alice/proj/-/issues?milestone=v1%2E0">%&quot;v1.0&quot;</a>"#),
            "{h2}"
        );
        assert!(
            h2.contains(r#"<a href="/alice/proj/-/issues?milestone=v2">%v2</a> 50% ~/x"#),
            "{h2}"
        );
        assert!(!h.contains("<script>"));
        assert!(h.contains("<code>#9</code>"));
        let h = render("![x](/uploads/abc/f.png)", Some(&p));
        assert!(h.contains("/alice/proj/uploads/abc/f.png"));
        assert_eq!(
            mentions("hi @bob and @carol. `@nobody`"),
            vec!["bob", "carol"]
        );
        let t = "- [ ] one\n- [x] two\n\n```\n- [ ] not a task\n```\n1. [ ] three";
        assert_eq!(
            tasks(t)
                .iter()
                .map(|x| (x.0, x.2.as_str()))
                .collect::<Vec<_>>(),
            [(false, "one"), (true, "two"), (false, "three")]
        );
        assert_eq!(
            set_task(t, 2, true).unwrap().0,
            t.replace("1. [ ]", "1. [x]")
        );
        assert_eq!(set_task(t, 1, true).unwrap().0, t);
        assert_eq!(
            set_task(t, 1, false).unwrap(),
            (t.replace("[x]", "[ ]"), "two".to_string())
        );
        assert!(set_task(t, 3, true).is_none());
        assert!(render(":thumbsup: ok", None).contains("👍"));
        assert_eq!(
            closing_issue_refs("Closes #1, #2 and fixes #3"),
            vec![1, 2, 3]
        );
    }
}
