//! Local, account backed social network APIs.

use crate::{db, State};
use axum::{
    body::Bytes,
    extract::{Path, Query, State as AxumState},
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use rusqlite::params;
use serde_json::{json, Value};

fn fail(status: StatusCode, error: &str) -> Response {
    (status, Json(json!({"success": false, "error": error}))).into_response()
}

fn account_id(state: &State, headers: &HeaderMap) -> Result<i64, Response> {
    let token = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .filter(|v| !v.is_empty())
        .ok_or_else(|| fail(StatusCode::UNAUTHORIZED, "not_signed_in"))?;
    let db = state
        .db
        .try_lock()
        .map_err(|_| fail(StatusCode::SERVICE_UNAVAILABLE, "social_unavailable"))?;
    db::find_account_by_access_token(&db, token)
        .map_err(|_| fail(StatusCode::INTERNAL_SERVER_ERROR, "social_unavailable"))?
        .map(|account| account.id)
        .ok_or_else(|| fail(StatusCode::UNAUTHORIZED, "not_signed_in"))
}

fn target(body: &Value) -> Option<i64> {
    [
        "targetUserID",
        "targetUserId",
        "friendID",
        "friendId",
        "requestUserID",
        "requestUserId",
        "id",
    ]
    .iter()
    .find_map(|key| body.get(*key).and_then(Value::as_i64).filter(|id| *id > 0))
}

pub(crate) async fn get(
    AxumState(state): AxumState<State>,
    Path(path): Path<String>,
    Query(query): Query<std::collections::HashMap<String, String>>,
    headers: HeaderMap,
) -> Response {
    let path = path.to_ascii_lowercase();
    if let Some(key) = path.strip_prefix("screenshot/") {
        let db = state.db.lock().await;
        let image: Option<Vec<u8>> = db
            .query_row(
                "SELECT image FROM social_screenshots s WHERE share_key=?1 AND COALESCE((SELECT screenshots FROM social_privacy p WHERE p.account_id=s.owner_id),'friends') <> 'nobody'",
                [key],
                |r| r.get(0),
            )
            .ok();
        return match image {
            Some(bytes) => ([(header::CONTENT_TYPE, "image/jpeg")], bytes).into_response(),
            None => fail(StatusCode::NOT_FOUND, "screenshot_unavailable"),
        };
    }
    let me = match account_id(&state, &headers) {
        Ok(id) => id,
        Err(response) => return response,
    };
    if path.eq_ignore_ascii_case("realtimeToken.php") {
        let mut raw = [0u8; 32];
        if getrandom::fill(&mut raw).is_err() {
            return fail(
                StatusCode::INTERNAL_SERVER_ERROR,
                "social_realtime_unavailable",
            );
        }
        let ticket = hex::encode(raw);
        let now = std::time::Instant::now();
        {
            let mut tickets = state.social_realtime_tickets.lock().await;
            tickets.retain(|_, (_, expiry)| *expiry > now);
            tickets.insert(
                ticket.clone(),
                (me, now + std::time::Duration::from_secs(60)),
            );
        }
        let secure = headers
            .get("x-forwarded-proto")
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.split(',').next())
            .is_some_and(|s| s.trim().eq_ignore_ascii_case("https"));
        let socket = format!(
            "{}://{}/ws",
            if secure { "wss" } else { "ws" },
            headers
                .get(header::HOST)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("localhost")
        );
        return Json(json!({"success":true,"token":ticket,"channel":format!("openefb.social.{me}"),"cloudflare":{"url":socket,"ticket":ticket,"expiresAt":std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs()+60}})).into_response();
    }
    let db = state.db.lock().await;
    let result: Result<Value, rusqlite::Error> = (|| {
        let rows = |sql: &str, id: i64| -> Result<Vec<Value>, rusqlite::Error> {
            let mut stmt = db.prepare(sql)?;
            let items = stmt
                .query_map([id], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(items
                .into_iter()
                .map(|(id, username)| json!({"userID":id,"username":username}))
                .collect())
        };
        Ok(match path.as_str() {
            "friends.php" => {
                json!({"success":true,"friends": rows("SELECT a.id,a.username FROM social_friends f JOIN accounts a ON a.id=f.friend_id WHERE f.account_id=?1 ORDER BY a.username",me)?})
            }
            "requests.php" => {
                json!({"success":true,"requests": rows("SELECT a.id,a.username FROM social_requests r JOIN accounts a ON a.id=r.sender_id WHERE r.recipient_id=?1 ORDER BY r.created_at",me)?})
            }
            "blocked.php" => {
                json!({"success":true,"blocked": rows("SELECT a.id,a.username FROM social_blocks b JOIN accounts a ON a.id=b.blocked_id WHERE b.account_id=?1 ORDER BY a.username",me)?})
            }
            "privacy.php" => {
                db.execute(
                    "INSERT OR IGNORE INTO social_privacy(account_id) VALUES (?1)",
                    [me],
                )?;
                let (presence, screenshots): (String, String) = db.query_row(
                    "SELECT presence,screenshots FROM social_privacy WHERE account_id=?1",
                    [me],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )?;
                json!({"success":true,"presence":presence,"screenshots":screenshots})
            }
            "summary.php" => {
                json!({"success":true,"friends":count(&db,"social_friends","account_id",me)?,"requests":count(&db,"social_requests","recipient_id",me)?,"blocked":count(&db,"social_blocks","account_id",me)?})
            }
            "search.php" => {
                let q = query.get("q").map(String::as_str).unwrap_or("").trim();
                if q.chars().count() < 2 || q.chars().count() > 64 {
                    return Ok(json!({"success":false,"error":"invalid_search"}));
                }
                let mut stmt=db.prepare("SELECT id,username FROM accounts WHERE id<>?1 AND username LIKE ?2 COLLATE NOCASE AND id NOT IN (SELECT blocked_id FROM social_blocks WHERE account_id=?1) ORDER BY username LIMIT 50")?;
                let users = stmt
                    .query_map(params![me, format!("%{q}%")], |r| {
                        Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
                    })?
                    .collect::<Result<Vec<_>, _>>()?
                    .into_iter()
                    .map(|(id, username)| json!({"userID":id,"username":username}))
                    .collect::<Vec<_>>();
                json!({"success":true,"users":users,"results":users})
            }
            "sharedscreenshots.php" => {
                let own = query.get("ownOnly").map(String::as_str) == Some("1");
                let include = query.get("includeOwn").map(String::as_str) == Some("1");
                let mut stmt=db.prepare("SELECT s.id,s.owner_id,a.username,s.client_id,s.flight_id,s.aircraft,s.latitude,s.longitude,s.location_mode,s.taken_at FROM social_screenshots s JOIN accounts a ON a.id=s.owner_id WHERE (s.owner_id=?1 AND ?3=1) OR (?2=1 AND COALESCE((SELECT screenshots FROM social_privacy p WHERE p.account_id=s.owner_id),'friends') <> 'nobody' AND (COALESCE((SELECT screenshots FROM social_privacy p WHERE p.account_id=s.owner_id),'friends')='everyone' OR s.owner_id IN (SELECT friend_id FROM social_friends WHERE account_id=?1))) ORDER BY s.created_at DESC")?;
                let shares=stmt.query_map(params![me,if own {0}else{1},if own||include {1}else{0}],|r|Ok(json!({"id":r.get::<_,i64>(0)?,"userID":r.get::<_,i64>(1)?,"username":r.get::<_,String>(2)?,"clientScreenshotId":r.get::<_,String>(3)?,"flightId":r.get::<_,String>(4)?,"aircraft":r.get::<_,String>(5)?,"latitude":r.get::<_,Option<f64>>(6)?,"longitude":r.get::<_,Option<f64>>(7)?,"locationMode":r.get::<_,String>(8)?,"takenAt":r.get::<_,String>(9)?})))?.collect::<Result<Vec<_>,_>>()?;
                json!({"success":true,"screenshots":shares,"shares":shares})
            }
            "sharedscreenshoturl.php" => {
                let id = query
                    .get("id")
                    .and_then(|s| s.parse::<i64>().ok())
                    .unwrap_or_default();
                let key: Option<String> = db.query_row("SELECT share_key FROM social_screenshots s WHERE s.id=?1 AND (s.owner_id=?2 OR (COALESCE((SELECT screenshots FROM social_privacy p WHERE p.account_id=s.owner_id),'friends') <> 'nobody' AND (COALESCE((SELECT screenshots FROM social_privacy p WHERE p.account_id=s.owner_id),'friends')='everyone' OR EXISTS(SELECT 1 FROM social_friends f WHERE f.account_id=?2 AND f.friend_id=s.owner_id))))",params![id,me],|r|r.get(0)).ok();
                if let Some(key) = key {
                    json!({"success":true,"id":id,"url":format!("{}/social/screenshot/{key}",request_base(&headers))})
                } else {
                    json!({"success":false,"error":"screenshot_unavailable"})
                }
            }
            "presence.php" => json!({"success":true,"presence":[]}),
            "presencetrack.php" => json!({"success":true,"track":[]}),
            _ => return Err(rusqlite::Error::QueryReturnedNoRows),
        })
    })();
    match result {
        Ok(value) if value.get("error").is_none() => Json(value).into_response(),
        Ok(value) => (StatusCode::BAD_REQUEST, Json(value)).into_response(),
        Err(rusqlite::Error::QueryReturnedNoRows) => {
            fail(StatusCode::NOT_FOUND, "unknown_social_endpoint")
        }
        Err(_) => fail(StatusCode::INTERNAL_SERVER_ERROR, "social_unavailable"),
    }
}

fn count(
    db: &rusqlite::Connection,
    table: &str,
    column: &str,
    id: i64,
) -> Result<i64, rusqlite::Error> {
    db.query_row(
        &format!("SELECT count(*) FROM {table} WHERE {column}=?1"),
        [id],
        |r| r.get(0),
    )
}

pub(crate) async fn post(
    AxumState(state): AxumState<State>,
    Path(path): Path<String>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    let me = match account_id(&state, &headers) {
        Ok(id) => id,
        Err(response) => return response,
    };
    let path = path.to_ascii_lowercase();
    let db = state.db.lock().await;
    let op: Result<Value, Response> = (|| match path.as_str() {
        "sendrequest.php" => {
            let to = target(&body).ok_or_else(|| fail(StatusCode::BAD_REQUEST, "invalid_user"))?;
            if to == me {
                return Err(fail(StatusCode::BAD_REQUEST, "invalid_user"));
            }
            let exists: bool = db
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM accounts WHERE id=?1)",
                    [to],
                    |r| r.get(0),
                )
                .map_err(|_| fail(StatusCode::INTERNAL_SERVER_ERROR, "social_unavailable"))?;
            if !exists {
                return Err(fail(StatusCode::NOT_FOUND, "user_not_found"));
            }
            let blocked:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM social_blocks WHERE (account_id=?1 AND blocked_id=?2) OR (account_id=?2 AND blocked_id=?1))",params![me,to],|r|r.get(0)).map_err(|_|fail(StatusCode::INTERNAL_SERVER_ERROR,"social_unavailable"))?;
            if blocked {
                return Err(fail(StatusCode::FORBIDDEN, "user_blocked"));
            }
            db.execute(
                "INSERT OR IGNORE INTO social_requests(sender_id,recipient_id) VALUES (?1,?2)",
                params![me, to],
            )
            .map_err(|_| fail(StatusCode::INTERNAL_SERVER_ERROR, "social_unavailable"))?;
            Ok(json!({"success":true}))
        }
        "respondrequest.php" => {
            let from =
                target(&body).ok_or_else(|| fail(StatusCode::BAD_REQUEST, "invalid_user"))?;
            let accept = body
                .get("accept")
                .or_else(|| body.get("accepted"))
                .and_then(Value::as_bool)
                .unwrap_or(true);
            let n = db
                .execute(
                    "DELETE FROM social_requests WHERE sender_id=?1 AND recipient_id=?2",
                    params![from, me],
                )
                .map_err(|_| fail(StatusCode::INTERNAL_SERVER_ERROR, "social_unavailable"))?;
            if n == 0 {
                return Err(fail(StatusCode::NOT_FOUND, "request_not_found"));
            }
            if accept {
                db.execute("INSERT OR IGNORE INTO social_friends(account_id,friend_id) VALUES (?1,?2), (?2,?1)",params![me,from]).map_err(|_|fail(StatusCode::INTERNAL_SERVER_ERROR,"social_unavailable"))?;
            }
            Ok(json!({"success":true}))
        }
        "removefriend.php" => {
            let to = target(&body).ok_or_else(|| fail(StatusCode::BAD_REQUEST, "invalid_user"))?;
            db.execute("DELETE FROM social_friends WHERE (account_id=?1 AND friend_id=?2) OR (account_id=?2 AND friend_id=?1)",params![me,to]).map_err(|_|fail(StatusCode::INTERNAL_SERVER_ERROR,"social_unavailable"))?;
            Ok(json!({"success":true}))
        }
        "blockuser.php" => {
            let to = target(&body).ok_or_else(|| fail(StatusCode::BAD_REQUEST, "invalid_user"))?;
            db.execute(
                "INSERT OR IGNORE INTO social_blocks(account_id,blocked_id) VALUES (?1,?2)",
                params![me, to],
            )
            .map_err(|_| fail(StatusCode::INTERNAL_SERVER_ERROR, "social_unavailable"))?;
            db.execute("DELETE FROM social_friends WHERE (account_id=?1 AND friend_id=?2) OR (account_id=?2 AND friend_id=?1)",params![me,to]).map_err(|_|fail(StatusCode::INTERNAL_SERVER_ERROR,"social_unavailable"))?;
            db.execute("DELETE FROM social_requests WHERE (sender_id=?1 AND recipient_id=?2) OR (sender_id=?2 AND recipient_id=?1)",params![me,to]).map_err(|_|fail(StatusCode::INTERNAL_SERVER_ERROR,"social_unavailable"))?;
            Ok(json!({"success":true}))
        }
        "unblockuser.php" => {
            let to = target(&body).ok_or_else(|| fail(StatusCode::BAD_REQUEST, "invalid_user"))?;
            db.execute(
                "DELETE FROM social_blocks WHERE account_id=?1 AND blocked_id=?2",
                params![me, to],
            )
            .map_err(|_| fail(StatusCode::INTERNAL_SERVER_ERROR, "social_unavailable"))?;
            Ok(json!({"success":true}))
        }
        "privacy.php" => {
            let presence = body
                .get("presence")
                .and_then(Value::as_str)
                .unwrap_or("friends");
            let shots = body
                .get("screenshots")
                .and_then(Value::as_str)
                .unwrap_or("friends");
            if !["everyone", "friends", "nobody"].contains(&presence)
                || !["everyone", "friends", "nobody"].contains(&shots)
            {
                return Err(fail(StatusCode::BAD_REQUEST, "invalid_privacy"));
            }
            db.execute("INSERT INTO social_privacy(account_id,presence,screenshots) VALUES (?1,?2,?3) ON CONFLICT(account_id) DO UPDATE SET presence=excluded.presence,screenshots=excluded.screenshots",params![me,presence,shots]).map_err(|_|fail(StatusCode::INTERNAL_SERVER_ERROR,"social_unavailable"))?;
            Ok(json!({"success":true,"presence":presence,"screenshots":shots}))
        }
        "revokescreenshotshare.php" => {
            let id = target(&body)
                .ok_or_else(|| fail(StatusCode::BAD_REQUEST, "invalid_shared_screenshot"))?;
            db.execute(
                "DELETE FROM social_screenshots WHERE id=?1 AND owner_id=?2",
                params![id, me],
            )
            .map_err(|_| fail(StatusCode::INTERNAL_SERVER_ERROR, "social_unavailable"))?;
            Ok(json!({"success":true}))
        }
        "preparescreenshotshare.php" => {
            let client = body
                .get("clientScreenshotId")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| fail(StatusCode::BAD_REQUEST, "invalid_screenshot"))?;
            let already:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM social_screenshots WHERE owner_id=?1 AND client_id=?2)",params![me,client],|r|r.get(0)).map_err(|_|fail(StatusCode::INTERNAL_SERVER_ERROR,"social_unavailable"))?;
            if already {
                return Ok(json!({"success":true,"alreadyShared":true}));
            }
            let image =
                hex::encode(rand_token().ok_or_else(|| {
                    fail(StatusCode::INTERNAL_SERVER_ERROR, "social_unavailable")
                })?);
            let thumb =
                hex::encode(rand_token().ok_or_else(|| {
                    fail(StatusCode::INTERNAL_SERVER_ERROR, "social_unavailable")
                })?);
            for (token, kind) in [(&image, "image"), (&thumb, "thumbnail")] {
                db.execute("INSERT INTO social_screenshot_uploads(token,owner_id,client_id,kind) VALUES (?1,?2,?3,?4)",params![token,me,client,kind]).map_err(|_|fail(StatusCode::INTERNAL_SERVER_ERROR,"social_unavailable"))?;
            }
            let base = request_base(&headers);
            Ok(
                json!({"success":true,"shareToken":format!("{me}:{client}"),"imageUploadUrl":format!("{base}/social/upload/{image}"),"thumbnailUploadUrl":format!("{base}/social/upload/{thumb}")}),
            )
        }
        "completescreenshotshare.php" => {
            let client = body
                .get("shareToken")
                .and_then(Value::as_str)
                .and_then(|s| s.split_once(':').map(|x| x.1))
                .ok_or_else(|| fail(StatusCode::BAD_REQUEST, "invalid_share"))?;
            let up: Vec<(String, Option<Vec<u8>>)> = {
                let mut st=db.prepare("SELECT kind,content FROM social_screenshot_uploads WHERE owner_id=?1 AND client_id=?2").map_err(|_|fail(StatusCode::INTERNAL_SERVER_ERROR,"social_unavailable"))?;
                let rows = st
                    .query_map(params![me, client], |r| Ok((r.get(0)?, r.get(1)?)))
                    .map_err(|_| fail(StatusCode::INTERNAL_SERVER_ERROR, "social_unavailable"))?
                    .collect::<Result<_, _>>()
                    .map_err(|_| fail(StatusCode::INTERNAL_SERVER_ERROR, "social_unavailable"))?;
                rows
            };
            let image = up
                .iter()
                .find(|x| x.0 == "image")
                .and_then(|x| x.1.clone())
                .ok_or_else(|| fail(StatusCode::BAD_REQUEST, "screenshot_upload_missing"))?;
            let thumb = up
                .iter()
                .find(|x| x.0 == "thumbnail")
                .and_then(|x| x.1.clone())
                .ok_or_else(|| fail(StatusCode::BAD_REQUEST, "screenshot_upload_missing"))?;
            let num = |key: &str| body.get(key).and_then(Value::as_f64);
            let share_key =
                hex::encode(rand_token().ok_or_else(|| {
                    fail(StatusCode::INTERNAL_SERVER_ERROR, "social_unavailable")
                })?);
            db.execute("INSERT OR REPLACE INTO social_screenshots(owner_id,client_id,flight_id,aircraft,latitude,longitude,location_mode,taken_at,image,thumbnail,share_key) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)",params![me,client,body.get("flightId").and_then(Value::as_str).unwrap_or(""),body.get("aircraft").and_then(Value::as_str).unwrap_or("Unknown"),num("latitude"),num("longitude"),body.get("locationMode").and_then(Value::as_str).unwrap_or("none"),body.get("takenAt").and_then(Value::as_str).unwrap_or(""),image,thumb,share_key]).map_err(|_|fail(StatusCode::INTERNAL_SERVER_ERROR,"social_unavailable"))?;
            db.execute(
                "DELETE FROM social_screenshot_uploads WHERE owner_id=?1 AND client_id=?2",
                params![me, client],
            )
            .map_err(|_| fail(StatusCode::INTERNAL_SERVER_ERROR, "social_unavailable"))?;
            Ok(json!({"success":true}))
        }
        _ => Err(fail(StatusCode::NOT_FOUND, "unknown_social_endpoint")),
    })();
    match op {
        Ok(value) => Json(value).into_response(),
        Err(response) => response,
    }
}

fn rand_token() -> Option<[u8; 32]> {
    let mut b = [0u8; 32];
    getrandom::fill(&mut b).ok()?;
    Some(b)
}
fn request_base(headers: &HeaderMap) -> String {
    let host = headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("localhost");
    let scheme = headers
        .get("x-forwarded-proto")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.split(',').next())
        .unwrap_or("http");
    format!("{scheme}://{host}")
}

pub(crate) async fn upload(
    AxumState(state): AxumState<State>,
    Path(path): Path<String>,
    _headers: HeaderMap,
    bytes: Bytes,
) -> Response {
    let Some(token) = path.strip_prefix("upload/") else {
        return fail(StatusCode::NOT_FOUND, "upload_not_found");
    };
    let db = state.db.lock().await;
    match db.execute(
        "UPDATE social_screenshot_uploads SET content=?1 WHERE token=?2",
        params![bytes.as_ref(), token],
    ) {
        Ok(1) => (StatusCode::OK, Json(json!({"success":true}))).into_response(),
        Ok(_) => fail(StatusCode::NOT_FOUND, "upload_not_found"),
        Err(_) => fail(StatusCode::INTERNAL_SERVER_ERROR, "social_unavailable"),
    }
}
