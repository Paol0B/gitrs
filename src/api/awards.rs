//! Emoji reactions on issues, merge requests and their notes (SPEC-EVOLUTIVA E1.2).

use std::collections::HashMap;

use axum::extract::{Path, State};
use axum::http::{StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use serde_json::{Value, json};

use super::{created, no_content};
use crate::auth::Auth;
use crate::db;
use crate::entities;
use crate::error::{ApiError, ApiResult};
use crate::models::User;
use crate::params::{Params, paginated};
use crate::perm::ProjectCtx;
use crate::state::{App, AppState};

pub fn router() -> Router<AppState> {
    let mut r = Router::new().route("/-/emojis", get(emoji_list));
    for kind in ["issues", "merge_requests"] {
        let base = format!("/api/v4/projects/{{id}}/{kind}/{{iid}}");
        r = r
            .route(&format!("{base}/award_emoji"), get(list).post(add))
            .route(
                &format!("{base}/award_emoji/{{award_id}}"),
                get(show).delete(remove),
            )
            .route(
                &format!("{base}/notes/{{note_id}}/award_emoji"),
                get(list).post(add),
            )
            .route(
                &format!("{base}/notes/{{note_id}}/award_emoji/{{award_id}}"),
                get(show).delete(remove),
            )
            .route(
                &format!("/-/projects/{{id}}/{kind}/{{iid}}/reactions"),
                get(all_reactions),
            );
    }
    r
}

/// Is `name` a known shortcode (the list comrak renders `:name:` from)?
pub fn valid_name(name: &str) -> bool {
    emojis::get_by_shortcode(name).is_some()
}

#[derive(sqlx::FromRow)]
struct AwardRow {
    id: i64,
    awardable_type: String,
    awardable_id: i64,
    user_id: i64,
    name: String,
    created_at: String,
    updated_at: String,
}

fn award_json(app: &App, a: &AwardRow, users: &HashMap<i64, User>) -> Value {
    json!({
        "id": a.id, "name": a.name, "user": entities::user_opt(app, users.get(&a.user_id)),
        "created_at": a.created_at, "updated_at": a.updated_at, "awardable_id": a.awardable_id,
        "awardable_type": a.awardable_type, "url": null,
    })
}

/// What a route points at: the issue/MR (kind, id) and the awardable (type, id).
struct Target {
    ctx: ProjectCtx,
    kind: &'static str,
    nid: i64,
    awardable_type: &'static str,
    awardable_id: i64,
}

async fn target(
    app: &App,
    auth: &Auth,
    uri: &Uri,
    path: &HashMap<String, String>,
) -> ApiResult<Target> {
    let kind = if uri.path().contains("/merge_requests/") {
        "MergeRequest"
    } else {
        "Issue"
    };
    let num = |k: &str| -> ApiResult<i64> {
        path.get(k)
            .and_then(|v| v.parse().ok())
            .ok_or_else(|| ApiError::not_found("404"))
    };
    let (ctx, nid) = super::notes::target(app, auth, &path["id"], num("iid")?, kind).await?;
    let (awardable_type, awardable_id) = match path.get("note_id") {
        None => (kind, nid),
        Some(_) => {
            let note = num("note_id")?;
            let ok: Option<i64> = sqlx::query_scalar(
                "SELECT id FROM notes WHERE id = ? AND noteable_type = ? AND noteable_id = ?",
            )
            .bind(note)
            .bind(kind)
            .bind(nid)
            .fetch_optional(&app.db)
            .await?;
            ok.ok_or_else(|| ApiError::not_found("Note"))?;
            ("Note", note)
        }
    };
    Ok(Target {
        ctx,
        kind,
        nid,
        awardable_type,
        awardable_id,
    })
}

async fn list(
    State(app): State<AppState>,
    auth: Auth,
    uri: Uri,
    Path(path): Path<HashMap<String, String>>,
    p: Params,
) -> ApiResult<Response> {
    let t = target(&app, &auth, &uri, &path).await?;
    let page = p.page()?;
    let rows: Vec<AwardRow> = sqlx::query_as(
        "SELECT id, awardable_type, awardable_id, user_id, name, created_at, updated_at FROM award_emoji \
         WHERE awardable_type = ? AND awardable_id = ? ORDER BY id LIMIT ? OFFSET ?",
    )
    .bind(t.awardable_type)
    .bind(t.awardable_id)
    .bind(page.limit())
    .bind(page.offset())
    .fetch_all(&app.db)
    .await?;
    let total: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM award_emoji WHERE awardable_type = ? AND awardable_id = ?",
    )
    .bind(t.awardable_type)
    .bind(t.awardable_id)
    .fetch_one(&app.db)
    .await?;
    let users =
        entities::users_by_ids(&app, &rows.iter().map(|a| a.user_id).collect::<Vec<_>>()).await?;
    let items = rows.iter().map(|a| award_json(&app, a, &users)).collect();
    Ok(paginated(
        &app.cfg.external_url,
        &p,
        page,
        items,
        Some(total),
    ))
}

async fn load(app: &App, t: &Target, award_id: &str) -> ApiResult<AwardRow> {
    sqlx::query_as(
        "SELECT id, awardable_type, awardable_id, user_id, name, created_at, updated_at FROM award_emoji \
         WHERE id = ? AND awardable_type = ? AND awardable_id = ?",
    )
    .bind(award_id.parse::<i64>().unwrap_or(0))
    .bind(t.awardable_type)
    .bind(t.awardable_id)
    .fetch_optional(&app.db)
    .await?
    .ok_or_else(|| ApiError::not_found("Award Emoji"))
}

async fn show(
    State(app): State<AppState>,
    auth: Auth,
    uri: Uri,
    Path(path): Path<HashMap<String, String>>,
) -> ApiResult<Json<Value>> {
    let t = target(&app, &auth, &uri, &path).await?;
    let a = load(&app, &t, &path["award_id"]).await?;
    let users = entities::users_by_ids(&app, &[a.user_id]).await?;
    Ok(Json(award_json(&app, &a, &users)))
}

/// Adds a reaction as `user` (also used by the `/react` quick action). Reacting resolves the
/// user's own todos on the issue or MR (E1.13).
pub async fn award(
    app: &App,
    ctx: &ProjectCtx,
    user: &User,
    kind: &str,
    nid: i64,
    awardable: (&str, i64),
    name: &str,
) -> ApiResult<Value> {
    if !valid_name(name) {
        return Err(ApiError::not_found(&format!("Award Emoji {name}")));
    }
    let now = db::now();
    let id: Option<i64> = sqlx::query_scalar(
        "INSERT INTO award_emoji (project_id, awardable_type, awardable_id, user_id, name, created_at, updated_at) \
         VALUES (?,?,?,?,?,?,?) ON CONFLICT DO NOTHING RETURNING id",
    )
    .bind(ctx.id())
    .bind(awardable.0)
    .bind(awardable.1)
    .bind(user.id)
    .bind(name)
    .bind(&now)
    .bind(&now)
    .fetch_optional(&app.db)
    .await?;
    let id = id.ok_or_else(|| ApiError::not_found("Award Emoji Name has already been taken"))?;
    super::resolve_todos(app, user.id, kind, nid).await?;
    let a: AwardRow = sqlx::query_as(
        "SELECT id, awardable_type, awardable_id, user_id, name, created_at, updated_at FROM award_emoji WHERE id = ?",
    )
    .bind(id)
    .fetch_one(&app.db)
    .await?;
    let users = entities::users_by_ids(app, &[user.id]).await?;
    Ok(award_json(app, &a, &users))
}

async fn add(
    State(app): State<AppState>,
    auth: Auth,
    uri: Uri,
    Path(path): Path<HashMap<String, String>>,
    p: Params,
) -> ApiResult<Response> {
    let t = target(&app, &auth, &uri, &path).await?;
    t.ctx.require_participate()?;
    if super::notes::locked(&app, t.kind, t.nid).await? && !t.ctx.is_reporter() {
        return Err(ApiError::forbidden_msg("This discussion is locked"));
    }
    let user = t.ctx.user()?.clone();
    let name = p.req("name")?;
    let v = award(
        &app,
        &t.ctx,
        &user,
        t.kind,
        t.nid,
        (t.awardable_type, t.awardable_id),
        &name,
    )
    .await?;
    Ok(created(v))
}

async fn remove(
    State(app): State<AppState>,
    auth: Auth,
    uri: Uri,
    Path(path): Path<HashMap<String, String>>,
) -> ApiResult<Response> {
    let t = target(&app, &auth, &uri, &path).await?;
    let user = t.ctx.user()?.clone();
    let a = load(&app, &t, &path["award_id"]).await?;
    if a.user_id != user.id && !user.is_admin {
        return Err(ApiError::forbidden());
    }
    sqlx::query("DELETE FROM award_emoji WHERE id = ?")
        .bind(a.id)
        .execute(&app.db)
        .await?;
    Ok(no_content())
}

/// `GET /-/projects/:id/{issues,merge_requests}/:iid/reactions`: the awards of the issue/MR and of
/// all its notes in one call (the notes API has no award fields).
async fn all_reactions(
    State(app): State<AppState>,
    auth: Auth,
    uri: Uri,
    Path(path): Path<HashMap<String, String>>,
) -> ApiResult<Json<Value>> {
    let t = target(&app, &auth, &uri, &path).await?;
    let rows: Vec<AwardRow> = sqlx::query_as(
        "SELECT id, awardable_type, awardable_id, user_id, name, created_at, updated_at FROM award_emoji \
         WHERE (awardable_type = ?1 AND awardable_id = ?2) OR (awardable_type = 'Note' AND awardable_id IN \
         (SELECT id FROM notes WHERE noteable_type = ?1 AND noteable_id = ?2)) ORDER BY id",
    )
    .bind(t.kind)
    .bind(t.nid)
    .fetch_all(&app.db)
    .await?;
    let users =
        entities::users_by_ids(&app, &rows.iter().map(|a| a.user_id).collect::<Vec<_>>()).await?;
    let mut own = vec![];
    let mut notes = serde_json::Map::new();
    for a in &rows {
        let v = award_json(&app, a, &users);
        if a.awardable_type == "Note" {
            notes
                .entry(a.awardable_id.to_string())
                .or_insert_with(|| json!([]))
                .as_array_mut()
                .unwrap()
                .push(v);
        } else {
            own.push(v);
        }
    }
    Ok(Json(json!({"awards": own, "notes": notes})))
}

/// `GET /-/emojis`: every shortcode with its character, for the picker and `:` completion.
async fn emoji_list() -> Response {
    let list: Vec<Value> = emojis::iter()
        .filter_map(|e| {
            let names: Vec<&str> = e.shortcodes().collect();
            (!names.is_empty())
                .then(|| json!({"name": names[0], "aliases": &names[1..], "emoji": e.as_str()}))
        })
        .collect();
    (
        StatusCode::OK,
        [(header::CACHE_CONTROL, "public, max-age=86400")],
        Json(list),
    )
        .into_response()
}

/// `upvotes` / `downvotes` of an issue or MR: its `thumbsup` / `thumbsdown` reactions.
pub async fn votes(app: &App, kind: &str, id: i64) -> ApiResult<(i64, i64)> {
    Ok(sqlx::query_as(
        "SELECT COALESCE(SUM(name IN ('thumbsup', '+1')), 0), COALESCE(SUM(name IN ('thumbsdown', '-1')), 0) \
         FROM award_emoji WHERE awardable_type = ? AND awardable_id = ?",
    )
    .bind(kind)
    .bind(id)
    .fetch_one(&app.db)
    .await?)
}
