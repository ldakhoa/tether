use std::collections::HashMap;
use std::path::PathBuf;

use http::StatusCode;
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde_json::{Value, json};

use crate::accounts::Role;
use crate::archive::Metadata;
use crate::history::History;

pub struct Actor {
    pub id: String,
    pub token_id: Option<String>,
    pub name: String,
    pub role: Role,
}

// Only a current roster entry proves authorship. Do not copy names to
// new history rows or match old rows by a possibly reused display name.
pub type Contributors<'a> = HashMap<&'a str, &'a str>;

/// Where each person's picture is, by their ID. Empty for a caller who may not see pictures.
pub type Pictures = HashMap<String, String>;

/// Adds its author's picture to a comment, when the caller sees one.
pub(crate) fn with_picture(comment: &mut Value, author: Option<&str>, pictures: &Pictures) {
    if let Some(path) = author.and_then(|id| pictures.get(id)) {
        comment["authorPicture"] = json!(path);
    }
}

fn contributor<'a>(
    row: &Row,
    column: &str,
    names: &Contributors<'a>,
) -> rusqlite::Result<Option<&'a str>> {
    let id = row.get::<_, Option<String>>(column)?;
    Ok(id.as_deref().and_then(|id| names.get(id).copied()))
}

/// The name of whoever a build or recording belongs to. Rows from before ids were kept name
/// nobody; an id that is no longer on the roster is a removed member.
fn shown<'a>(row: &Row, column: &str, names: &Contributors<'a>) -> rusqlite::Result<&'a str> {
    let kept = row.get::<_, Option<String>>(column)?;
    Ok(match contributor(row, column, names)? {
        Some(name) => name,
        None if kept.is_some() => "Removed member",
        None => "",
    })
}

#[derive(Debug)]
pub struct Error(pub StatusCode, pub String);

pub type Result<T> = std::result::Result<T, Error>;

pub fn invalid(message: impl Into<String>) -> Error {
    Error(StatusCode::BAD_REQUEST, message.into())
}

pub fn missing() -> Error {
    Error(
        StatusCode::NOT_FOUND,
        "This item is no longer available.".into(),
    )
}

pub fn denied() -> Error {
    Error(
        StatusCode::FORBIDDEN,
        "You don’t have access to this action.".into(),
    )
}

fn conflict() -> Error {
    Error(
        StatusCode::CONFLICT,
        "That app already has a bundle identifier for this platform.".into(),
    )
}

impl From<rusqlite::Error> for Error {
    fn from(error: rusqlite::Error) -> Self {
        match error {
            rusqlite::Error::QueryReturnedNoRows => missing(),
            rusqlite::Error::SqliteFailure(code, _)
                if code.extended_code == rusqlite::ffi::SQLITE_CONSTRAINT_UNIQUE =>
            {
                conflict()
            }
            _ => {
                crate::log_error(&format!("Could not update the build library: {error}"));
                Self(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "The library is unavailable. Try again.".into(),
                )
            }
        }
    }
}

impl From<std::io::Error> for Error {
    fn from(error: std::io::Error) -> Self {
        crate::log_error(&format!("Could not access a library file: {error}"));
        Self(
            StatusCode::INSUFFICIENT_STORAGE,
            "Check the hub’s available disk space and permissions.".into(),
        )
    }
}

pub fn folder(history: &History) -> PathBuf {
    history.path().with_file_name("library")
}

pub fn prune(history: &History, now: i64) -> rusqlite::Result<()> {
    let mut database = history.database();
    let transaction = database.transaction()?;
    transaction.execute("DELETE FROM recordings WHERE expires_at <= ?1", [now])?;
    transaction.execute("DELETE FROM builds WHERE delete_after <= ?1", [now])?;
    crate::runs::prune(&transaction, now)?;
    crate::webhooks::prune(&transaction, now)?;
    transaction.commit()?;
    discard(&database, &folder(history))
}

pub fn discard(database: &Connection, folder: &std::path::Path) -> rusqlite::Result<()> {
    let files = database
        .prepare("SELECT file FROM discarded_files")?
        .query_map([], |row| row.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for file in files {
        if !crate::secrets::well_formed(&file) {
            continue;
        }
        if let Err(error) = std::fs::remove_file(folder.join(&file))
            && error.kind() != std::io::ErrorKind::NotFound
        {
            crate::log_error(&format!(
                "Could not remove an expired library file: {error}"
            ));
            continue;
        }
        database.execute("DELETE FROM discarded_files WHERE file=?1", [file])?;
    }
    Ok(())
}

pub fn setting(key: &str, fallback: u64) -> u64 {
    positive(std::env::var(key).ok().as_deref(), fallback)
}

/// `value` as a whole number above zero; anything else (no value, zero, a negative number, a
/// fraction, a word, nothing at all) is `fallback`.
fn positive(value: Option<&str>, fallback: u64) -> u64 {
    value
        .and_then(|value| value.parse().ok())
        .filter(|value| *value > 0)
        .unwrap_or(fallback)
}

pub fn id(value: &Value) -> Result<i64> {
    value
        .as_i64()
        .or_else(|| value.as_str()?.parse().ok())
        .filter(|number| *number > 0)
        .ok_or_else(|| invalid("Choose an existing item."))
}

fn text<'a>(fields: &'a Value, key: &str) -> Result<Option<&'a str>> {
    if fields[key].is_null() {
        return Ok(None);
    }
    let value = fields[key]
        .as_str()
        .ok_or_else(|| invalid("Expected text."))?
        .trim();
    if value.chars().count() > 100 || value.chars().any(char::is_control) {
        return Err(invalid("Use up to 100 characters on one line."));
    }
    Ok((!value.is_empty()).then_some(value))
}

fn required<'a>(fields: &'a Value, key: &str) -> Result<&'a str> {
    text(fields, key)?.ok_or_else(|| invalid(format!("Enter a value for {key}.")))
}

fn status<'a>(fields: &'a Value, key: &str) -> Result<Option<&'a str>> {
    match text(fields, key)? {
        value @ (None | Some("Backlog" | "In Progress" | "Done" | "Rejected")) => Ok(value),
        _ => Err(invalid("Choose a review status from the list.")),
    }
}

fn changed(rows: usize) -> Result<Value> {
    if rows == 0 {
        Err(missing())
    } else {
        Ok(json!({"ok":true}))
    }
}

fn list(
    database: &Connection,
    sql: &str,
    args: impl rusqlite::Params,
    row: impl FnMut(&Row) -> rusqlite::Result<Value>,
) -> Result<Value> {
    let items = database
        .prepare(sql)?
        .query_map(args, row)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(Value::Array(items))
}

pub fn apps(database: &Connection) -> Result<Value> {
    list(database, "SELECT a.*, b.id AS latest, b.status, b.uploaded_at,
        COALESCE(b.version_name,b.file_version) AS version, COALESCE(b.build_number,b.file_number) AS number,
        EXISTS(SELECT 1 FROM builds WHERE app_id=a.id AND platform='ios') AS has_ios,
        EXISTS(SELECT 1 FROM builds WHERE app_id=a.id AND platform='android') AS has_android
        FROM apps a LEFT JOIN builds b ON b.id=(SELECT MAX(id) FROM builds WHERE app_id=a.id)
        ORDER BY a.id DESC", [], |row| {
        let ios = row.get::<_,Option<String>>("ios")?;
        let android = row.get::<_,Option<String>>("android")?;
        let mut platforms = Vec::new();
        if row.get::<_,bool>("has_ios")? { platforms.push("ios"); }
        if row.get::<_,bool>("has_android")? { platforms.push("android"); }
        Ok(json!({"id":row.get::<_,i64>("id")?, "name":row.get::<_,String>("name")?,
            "created_at":row.get::<_,i64>("created_at")?, "unassigned":row.get::<_,bool>("unassigned")?,
            "bundle_ids":{"ios":ios,"android":android}, "build_platforms":platforms,
            "latest_build_id":row.get::<_,Option<i64>>("latest")?, "latest_uploaded_at":row.get::<_,Option<i64>>("uploaded_at")?,
            "version_name":row.get::<_,Option<String>>("version")?, "build_number":row.get::<_,Option<String>>("number")?,
            "status_label":row.get::<_,Option<String>>("status")?}))
    })
}

pub fn add_app(database: &Connection, fields: &Value, now: i64) -> Result<Value> {
    let name = required(fields, "name")?;
    let bundle = required(fields, "bundle_id_key")?;
    if bundle == "__unknown__" || bundle.chars().any(char::is_whitespace) {
        return Err(invalid("Enter an app identifier without spaces."));
    }
    let (ios, android) = match required(fields, "platform")? {
        "ios" => (Some(bundle), None),
        "android" => (None, Some(bundle)),
        "both" => (Some(bundle), Some(bundle)),
        _ => return Err(invalid("Choose iOS, Android or both.")),
    };
    database.execute(
        "INSERT INTO apps(name,ios,android,created_at) VALUES(?1,?2,?3,?4)",
        params![name, ios, android, now],
    )?;
    Ok(json!({"id":database.last_insert_rowid(),"ok":true}))
}

pub fn rename(database: &Connection, app: i64, fields: &Value) -> Result<Value> {
    changed(database.execute(
        "UPDATE apps SET name=?2 WHERE id=?1",
        params![app, required(fields, "name")?],
    )?)
}

pub fn remove(database: &Connection, app: i64) -> Result<Value> {
    changed(database.execute("DELETE FROM apps WHERE id=?1", [app])?)
}

pub fn rearrange(
    database: &Connection,
    source: i64,
    destination: Option<i64>,
    fields: &Value,
    now: i64,
) -> Result<Value> {
    let (platform, other) = match required(fields, "platform")? {
        "ios" => ("ios", "android"),
        "android" => ("android", "ios"),
        _ => return Err(invalid("Choose iOS or Android.")),
    };
    let (bundle, opposite) = database.query_row(
        &format!("SELECT {platform},{other} FROM apps WHERE id=?1 AND unassigned=0"),
        [source],
        |row| {
            Ok((
                row.get::<_, Option<String>>(0)?,
                row.get::<_, Option<String>>(1)?,
            ))
        },
    )?;
    let contains = |system: &str| {
        database.query_row(
            "SELECT EXISTS(SELECT 1 FROM builds WHERE app_id=?1 AND platform=?2)",
            params![source, system],
            |row| row.get::<_, bool>(0),
        )
    };
    if destination == Some(source)
        || (bundle.is_some() && bundle == opposite)
        || (bundle.is_none() && !contains(platform)?)
    {
        return Err(invalid("This platform can’t be moved separately."));
    }
    let emptied = opposite.is_none() && !contains(other)?;
    let target = if let Some(target) = destination {
        let existing = database.query_row(
            &format!("SELECT {platform} FROM apps WHERE id=?1 AND unassigned=0"),
            [target],
            |row| row.get::<_, Option<String>>(0),
        )?;
        if existing.is_some() && bundle.is_some() {
            return Err(conflict());
        }
        target
    } else {
        if emptied {
            return Err(invalid("Keep one platform in the original app."));
        }
        database.execute(
            "INSERT INTO apps(name,created_at) VALUES(?1,?2)",
            params![required(fields, "name")?, now],
        )?;
        database.last_insert_rowid()
    };
    if let Some(bundle) = bundle {
        database.execute(
            &format!("UPDATE apps SET {platform}=NULL WHERE id=?1"),
            [source],
        )?;
        database.execute(
            &format!("UPDATE apps SET {platform}=?2 WHERE id=?1"),
            params![target, bundle],
        )?;
    }
    database.execute(
        "UPDATE builds SET app_id=?2 WHERE app_id=?1 AND platform=?3",
        params![source, target, platform],
    )?;
    if emptied {
        remove(database, source)?;
    }
    Ok(json!({"ok":true,"appId":target,"removedAppId":emptied.then_some(source)}))
}

fn match_app(database: &Connection, meta: &Metadata, fields: &Value, now: i64) -> Result<i64> {
    let platform = match meta.platform {
        "ios" => "ios",
        "android" => "android",
        _ => return Err(invalid("Unknown platform.")),
    };
    let selected = text(fields, "app_id")?
        .map(|_| id(&fields["app_id"]))
        .transpose()?;
    let Some(bundle) = meta.bundle_id.as_deref().filter(|value| !value.is_empty()) else {
        if let Some(selected) = selected {
            if platform == "android" {
                return Err(invalid(
                    "Couldn’t read the Android package name. Upload without selecting an app.",
                ));
            }
            return Ok(database.query_row(
                "SELECT id FROM apps WHERE id=?1",
                [selected],
                |row| row.get(0),
            )?);
        }
        database.execute(
            "INSERT OR IGNORE INTO apps(name,unassigned,created_at) VALUES('Other builds',1,?1)",
            [now],
        )?;
        return Ok(
            database.query_row("SELECT id FROM apps WHERE unassigned=1", [], |row| {
                row.get(0)
            })?,
        );
    };
    if let Some(known) = database
        .query_row(
            &format!("SELECT id FROM apps WHERE {platform}=?1"),
            [bundle],
            |row| row.get(0),
        )
        .optional()?
    {
        return Ok(known);
    }
    if let Some(selected) = selected
        && database.execute(
            &format!(
                "UPDATE apps SET {platform}=?2 WHERE id=?1 AND {platform} IS NULL AND unassigned=0"
            ),
            params![selected, bundle],
        )? != 0
    {
        return Ok(selected);
    }
    database.execute(
        &format!("INSERT INTO apps(name,{platform},created_at) VALUES(?1,?2,?3)"),
        params![meta.name.as_deref().unwrap_or(bundle), bundle, now],
    )?;
    Ok(database.last_insert_rowid())
}

pub struct Asset {
    pub file: String,
    pub bytes: i64,
    pub mime: &'static str,
    pub build: Option<Metadata>,
}

pub fn add_build(
    database: &Connection,
    actor: &Actor,
    fields: &Value,
    asset: &Asset,
    now: i64,
    names: &Contributors<'_>,
) -> Result<Value> {
    let meta = asset
        .build
        .as_ref()
        .ok_or_else(|| invalid("Choose a build file."))?;
    let app = match_app(database, meta, fields, now)?;
    let review = status(fields, "status")?;
    database.execute(
        "INSERT INTO builds(app_id,platform,bundle_id,file_version,file_number,version_name,build_number,label,status,uploader,uploader_id,uploaded_at,completed_at,file,bytes,process_name,abis,target,minimum_os)
         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,'',?10,?11,?12,?13,?14,?15,?16,?17,?18)",
        params![app, meta.platform, meta.bundle_id, meta.version, meta.number,
            text(fields, "version_name")?, text(fields, "build_number")?, text(fields, "label")?,
            review, actor.id, now, (review == Some("Done")).then_some(now), asset.file, asset.bytes, meta.process_name, meta.abis, meta.target, meta.minimum_os],
    )?;
    let build_id = database.last_insert_rowid();
    if let Some(body) = fields.get("comment") {
        add_comment(
            database,
            actor,
            build_id,
            body.as_str()
                .ok_or_else(|| invalid("Expected comment text."))?,
            None,
            now,
            names,
        )?;
    }
    build(database, build_id, names)
}

const BUILD: &str = "SELECT b.*, a.name, COALESCE(b.version_name,b.file_version) AS version, COALESCE(b.build_number,b.file_number) AS number FROM builds b JOIN apps a ON a.id=b.app_id";

fn build_row(row: &Row, names: &Contributors<'_>) -> rusqlite::Result<Value> {
    let string = |key: &str| row.get::<_, Option<String>>(key);
    let number = |key: &str| row.get::<_, Option<i64>>(key);
    Ok(
        json!({"id":number("id")?, "app_id":number("app_id")?, "name":string("name")?, "platform":string("platform")?, "bundle_id":string("bundle_id")?,
        "process_name":string("process_name")?, "version_name":string("version")?, "build_number":string("number")?, "version_label":string("label")?, "status_label":string("status")?,
        "abis":string("abis")?.map(|list| list.split(',').filter(|abi| !abi.is_empty()).map(str::to_owned).collect::<Vec<_>>()),
        "target":string("target")?, "minimum_os":string("minimum_os")?,
        "binary":{"version_name":string("file_version")?,"build_number":string("file_number")?}, "uploader":shown(row, "uploader_id", names)?,
        "uploaded_at":number("uploaded_at")?, "completed_at":number("completed_at")?, "delete_after":number("delete_after")?, "bytes":number("bytes")?}),
    )
}

pub fn require_build(database: &Connection, build_id: i64) -> Result<()> {
    database.query_row("SELECT 1 FROM builds WHERE id=?1", [build_id], |_| Ok(()))?;
    Ok(())
}

pub fn build(database: &Connection, build_id: i64, names: &Contributors<'_>) -> Result<Value> {
    Ok(build_and_file(database, build_id, names)?.0)
}

/// Keep the storage name separate from the public review.
pub fn build_and_file(
    database: &Connection,
    build_id: i64,
    names: &Contributors<'_>,
) -> Result<(Value, String)> {
    Ok(
        database.query_row(&format!("{BUILD} WHERE b.id=?1"), [build_id], |row| {
            Ok((build_row(row, names)?, row.get("file")?))
        })?,
    )
}

pub fn preview(
    database: &Connection,
    build_id: i64,
    now: i64,
    names: &Contributors<'_>,
    pictures: &Pictures,
) -> Result<Value> {
    let build = build(database, build_id, names)?;
    let (total, recordings): (i64, i64) = database.query_row(
        "SELECT (SELECT COUNT(*) FROM comments WHERE build_id=?1),
                (SELECT COUNT(*) FROM recordings WHERE build_id=?1 AND expires_at>?2)",
        params![build_id, now],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    let comments = list(
        database,
        "SELECT id,author_id,created_at,substr(body,1,280),length(body)>280,mime IS NOT NULL
         FROM comments WHERE build_id=?1 ORDER BY id DESC LIMIT 3",
        [build_id],
        |row| {
            let mut comment = json!({
                "id": row.get::<_, i64>(0)?, "author": contributor(row, "author_id", names)?.unwrap_or("Removed member"),
                "createdAt": row.get::<_, i64>(2)?, "body": row.get::<_, String>(3)?,
                "truncated": row.get::<_, bool>(4)?, "image": row.get::<_, bool>(5)?,
            });
            let author = row.get::<_, Option<String>>(1)?;
            with_picture(&mut comment, author.as_deref(), pictures);
            Ok(comment)
        },
    )?;
    Ok(json!({"build": build, "total": total, "recordings": recordings, "comments": comments}))
}

/// Count the material tied to this build in the caller's read transaction. Include
/// expired recordings awaiting cleanup. No row here proves a transfer has stopped.
pub fn deletion_preview(
    database: &Connection,
    build_id: i64,
    names: &Contributors<'_>,
) -> Result<Value> {
    let build = build(database, build_id, names)?;
    Ok(database.query_row(
        "WITH runs AS (SELECT id,status FROM flow_runs WHERE build_id=?1)
         SELECT (SELECT COUNT(*) FROM builds
                 WHERE app_id=(SELECT app_id FROM builds WHERE id=?1) AND id<>?1) AS siblings,
                (SELECT COUNT(*) FROM comments WHERE build_id=?1) AS comments,
                (SELECT COUNT(file) FROM comments WHERE build_id=?1) AS images,
                (SELECT COUNT(*) FROM recordings WHERE build_id=?1) AS recordings,
                (SELECT COUNT(*) FROM runs) AS runs,
                (SELECT COUNT(*) FROM runs WHERE status='running') AS running,
                (SELECT COUNT(screenshot) FROM flow_cases WHERE run_id IN (SELECT id FROM runs)) AS screenshots,
                (SELECT COUNT(file) FROM flow_videos WHERE run_id IN (SELECT id FROM runs)) AS videos,
                (SELECT COUNT(*) FROM review_deliveries WHERE build_id=?1) AS deliveries",
        [build_id],
        |row| {
            let count = |name: &str| row.get::<_, i64>(name);
            Ok(json!({
                "build": build, "siblings": count("siblings")?,
                "comments": count("comments")?, "images": count("images")?,
                "recordings": count("recordings")?, "runs": count("runs")?,
                "running": count("running")?, "screenshots": count("screenshots")?,
                "videos": count("videos")?, "deliveries": count("deliveries")?,
                "liveUse": "unknown"
            }))
        },
    )?)
}

pub fn installed_build(database: &Connection, receipt: &str, platform: &str) -> Option<Value> {
    let platform = match platform.to_ascii_lowercase().as_str() {
        "android" => "android",
        "ios" | "ipados" => "ios",
        _ => return None,
    };
    let (number, digest) = receipt.split_once(':')?;
    let id = number.parse::<i64>().ok()?;
    if id <= 0
        || number != id.to_string()
        || digest.len() != 64
        || !digest.bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        return None;
    }
    let mut query = database.prepare_cached(
        "SELECT b.id,a.name,b.bundle_id,COALESCE(b.version_name,b.file_version),COALESCE(b.build_number,b.file_number),b.label
         FROM builds b JOIN apps a ON a.id=b.app_id WHERE b.id=?1 AND b.package_sha256=?2 AND b.platform=?3",
    ).ok()?;
    query
        .query_row(params![id, digest, platform], |row| {
            let text = |index: usize| row.get::<_, Option<String>>(index);
            Ok(
                json!({"id":id,"name":text(1)?,"bundle_id":text(2)?,"version_name":text(3)?,
                  "build_number":text(4)?,"version_label":text(5)?}),
            )
        })
        .ok()
}

/// A digest belongs to the stored file. Never bless a replacement just
/// because a later download or agent request observed it.
pub(crate) fn remember_package(
    database: &Connection,
    file: &str,
    digest: &str,
    browser: bool,
) -> rusqlite::Result<bool> {
    Ok(database.execute(
        "UPDATE builds SET archive_sha256=COALESCE(archive_sha256,?1),
         package_sha256=CASE WHEN ?3 THEN ?1 ELSE package_sha256 END
         WHERE file=?2 AND (archive_sha256 IS NULL OR archive_sha256=?1)
         AND (package_sha256 IS NULL OR package_sha256=?1)",
        params![digest, file, browser],
    )? == 1)
}

pub(crate) fn archive_digest(database: &Connection, id: i64) -> rusqlite::Result<Option<String>> {
    database.query_row(
        "SELECT archive_sha256 FROM builds WHERE id=?1",
        [id],
        |row| row.get(0),
    )
}

pub fn builds(database: &Connection, fields: &Value, names: &Contributors<'_>) -> Result<Value> {
    let limit = fields["limit"]
        .as_str()
        .and_then(|value| value.parse::<i64>().ok())
        .unwrap_or(crate::BUILD_PAGE_SIZE)
        .clamp(1, 100);
    let page = fields["page"]
        .as_str()
        .and_then(|value| value.parse::<i64>().ok())
        .unwrap_or(0)
        .max(0);
    let app = fields.get("app_id").map(id).transpose()?;
    let search = text(fields, "q")?.unwrap_or("");
    let platform = text(fields, "platform")?;
    let target = match text(fields, "target")? {
        value @ (None | Some("simulator" | "device")) => value,
        _ => return Err(invalid("Choose simulator or device.")),
    };
    let review = status(fields, "status")?;
    // An APK has no target of its own: it serves emulators and phones.
    let filter = "WHERE (?1 IS NULL OR b.app_id=?1) AND (?2 IS NULL OR b.platform=?2) AND (?3 IS NULL OR b.status=?3)
        AND (?4='' OR instr(lower(COALESCE(b.version_name,b.file_version)),lower(?4))>0 OR instr(lower(b.label),lower(?4))>0)
        AND (?5 IS NULL OR b.target=?5 OR b.platform='android')";
    let total: i64 = database.query_row(
        &format!("SELECT COUNT(*) FROM builds b {filter}"),
        params![app, platform, review, search, target],
        |row| row.get(0),
    )?;
    let sort = match fields["sort"].as_str() {
        Some("version_name") => "version",
        Some("status_label") => "b.status",
        _ => "b.uploaded_at",
    };
    let direction = if fields["dir"] == "asc" {
        "ASC"
    } else {
        "DESC"
    };
    let items = list(
        database,
        &format!(
            "{BUILD} {filter} ORDER BY {sort} {direction}, b.id {direction} LIMIT ?6 OFFSET ?7"
        ),
        params![
            app,
            platform,
            review,
            search,
            target,
            limit,
            limit.saturating_mul(page)
        ],
        |row| build_row(row, names),
    )?;
    Ok(json!({"items":items,"total":total}))
}

pub fn edit(
    database: &Connection,
    build_id: i64,
    fields: &Value,
    now: i64,
    names: &Contributors<'_>,
) -> Result<Value> {
    let review = status(fields, "status_label")?;
    let has = |key: &str| fields.get(key).is_some();
    changed(database.execute("UPDATE builds SET version_name=CASE WHEN ?2 THEN ?3 ELSE version_name END,
        build_number=CASE WHEN ?4 THEN ?5 ELSE build_number END, label=CASE WHEN ?6 THEN ?7 ELSE label END,
        status=CASE WHEN ?8 THEN ?9 ELSE status END,
        completed_at=CASE WHEN NOT ?8 THEN completed_at WHEN ?9='Done' THEN COALESCE(completed_at,?10) ELSE NULL END WHERE id=?1",
        params![build_id,has("version_name"),text(fields,"version_name")?,has("build_number"),text(fields,"build_number")?,has("version_label"),text(fields,"version_label")?,has("status_label"),review,now])?)?;
    build(database, build_id, names)
}

pub fn remove_build(database: &Connection, build_id: i64) -> Result<Value> {
    if database
        .prepare("SELECT 1 FROM flow_runs WHERE build_id=?1 AND status='running'")?
        .exists([build_id])?
    {
        return Err(Error(
            StatusCode::CONFLICT,
            "A flow run is using this build. Wait for it to finish before deleting the build."
                .into(),
        ));
    }
    changed(database.execute("DELETE FROM builds WHERE id=?1", [build_id])?)
}

pub fn schedule(database: &Connection, build_id: i64, delete: bool, now: i64) -> Result<Value> {
    let days = setting("TETHER_BUILD_TTL_DAYS", 7).min(36500) as i64;
    let deadline = delete.then_some(now + days * 86400);
    changed(database.execute(
        "UPDATE builds SET delete_after=?2 WHERE id=?1",
        params![build_id, deadline],
    )?)?;
    Ok(json!({"ok":true,"delete_after":deadline}))
}

pub fn comments(
    database: &Connection,
    actor: &Actor,
    build_id: i64,
    names: &Contributors<'_>,
    pictures: &Pictures,
) -> Result<Value> {
    list(
        database,
        "SELECT id,body,created_at,author_id,mime,author_id=?2 OR ?3 FROM comments WHERE build_id=?1 ORDER BY id",
        params![build_id, actor.id, actor.role == Role::Admin],
        |row| {
            let comment: i64 = row.get(0)?;
            let attachments = row.get::<_,Option<String>>(4)?.map(|mime| json!({"id":comment,"file_path":format!("/api/v1/comments/{comment}/image"),"mime":mime})).into_iter().collect::<Vec<_>>();
            let mut shown = json!({"id":comment,"body":row.get::<_,String>(1)?,"created_at":row.get::<_,i64>(2)?,"author":contributor(row, "author_id", names)?.unwrap_or("Removed member"),"attachments":attachments,"can_delete":row.get::<_,bool>(5)?});
            let author = row.get::<_, Option<String>>(3)?;
            with_picture(&mut shown, author.as_deref(), pictures);
            Ok(shown)
        },
    )
}

pub fn add_comment(
    database: &Connection,
    actor: &Actor,
    build_id: i64,
    body: &str,
    image: Option<&Asset>,
    now: i64,
    names: &Contributors<'_>,
) -> Result<Value> {
    let body = body.trim();
    if (body.is_empty() && image.is_none()) || body.chars().count() > 10000 || body.contains('\0') {
        return Err(invalid(
            "Add an image or a comment of up to 10,000 characters.",
        ));
    }
    require_build(database, build_id)?;
    database.execute("INSERT INTO comments(build_id,author_id,author,body,created_at,file,mime) VALUES(?1,?2,'',?3,?4,?5,?6)",
        params![build_id,actor.id,body,now,image.map(|asset| &asset.file),image.map(|asset|asset.mime)])?;
    let author = names.get(actor.id.as_str()).copied();
    Ok(
        json!({"id":database.last_insert_rowid(),"body":body,"created_at":now,"author":author.unwrap_or("Removed member")}),
    )
}

pub fn remove_comment(database: &Connection, actor: &Actor, comment: i64) -> Result<Value> {
    let owner: String = database.query_row(
        "SELECT author_id FROM comments WHERE id=?1",
        [comment],
        |row| row.get(0),
    )?;
    if owner != actor.id && actor.role != Role::Admin {
        return Err(denied());
    }
    changed(database.execute("DELETE FROM comments WHERE id=?1", [comment])?)
}

pub fn recordings(
    database: &Connection,
    build_id: Option<i64>,
    now: i64,
    names: &Contributors<'_>,
) -> Result<Value> {
    list(
        database,
        "SELECT id,build_id,author_id,created_at,expires_at,bytes,mime,session_id FROM recordings WHERE (build_id=?1 OR ?1 IS NULL) AND expires_at>?2 ORDER BY id DESC",
        params![build_id, now],
        |row| {
            let recording: i64 = row.get(0)?;
            let mut listed = json!({"id":recording,"buildId":row.get::<_,i64>(1)?,"author":shown(row, "author_id", names)?,"createdAt":row.get::<_,i64>(3)?,
                "expiresAt":row.get::<_,i64>(4)?,"fileSize":row.get::<_,i64>(5)?,"mime":row.get::<_,String>(6)?,"url":format!("/api/v1/recordings/{recording}")});
            if let Some(session) = row.get::<_, Option<String>>(7)? {
                listed["sessionId"] = json!(session);
            }
            Ok(listed)
        },
    )
}

pub fn add_recording(
    database: &Connection,
    actor: &Actor,
    build_id: i64,
    session: Option<&str>,
    video: &Asset,
    now: i64,
) -> Result<Value> {
    require_build(database, build_id)?;
    database.execute("INSERT INTO recordings(build_id,author,author_id,created_at,expires_at,file,mime,bytes,session_id) VALUES(?1,'',?2,?3,?4,?5,?6,?7,?8)",
        params![build_id,actor.id,now,now+72*3600,video.file,video.mime,video.bytes,session])?;
    let recording = database.last_insert_rowid();
    Ok(json!({"id":recording,"url":format!("/api/v1/recordings/{recording}")}))
}

pub struct Download {
    pub file: String,
    pub name: Option<String>,
    pub mime: String,
}

pub fn download(database: &Connection, kind: &str, item: i64, now: i64) -> Result<Download> {
    let download = match kind {
        "builds" => database
            .query_row(
                "SELECT file,platform,status FROM builds WHERE id=?1",
                [item],
                |row| {
                    let extension = if row.get::<_, String>(1)? == "ios" {
                        "ipa"
                    } else {
                        "apk"
                    };
                    Ok((
                        row.get::<_, String>(0)?,
                        extension,
                        row.get::<_, Option<String>>(2)?,
                    ))
                },
            )
            .map(|(file, extension, status)| {
                if status.as_deref() == Some("Done") {
                    return Err(Error(
                        StatusCode::CONFLICT,
                        "Reopen this review before installing the build.".into(),
                    ));
                }
                Ok(Download {
                    file,
                    name: Some(format!("build-{item}.{extension}")),
                    mime: "application/octet-stream".into(),
                })
            })??,
        "comments" => database.query_row(
            "SELECT file,mime FROM comments WHERE id=?1 AND file IS NOT NULL",
            [item],
            |row| {
                Ok(Download {
                    file: row.get(0)?,
                    name: None,
                    mime: row.get(1)?,
                })
            },
        )?,
        "recordings" => database.query_row(
            "SELECT file,mime FROM recordings WHERE id=?1 AND expires_at>?2",
            [item, now],
            |row| {
                let mime: String = row.get(1)?;
                let extension = if mime == "video/mp4" { "mp4" } else { "webm" };
                Ok(Download {
                    file: row.get(0)?,
                    name: Some(format!("recording-{item}.{extension}")),
                    mime,
                })
            },
        )?,
        _ => return Err(missing()),
    };
    if !crate::secrets::well_formed(&download.file) {
        return Err(missing());
    }
    Ok(download)
}

#[cfg(test)]
mod tests {
    use super::positive;

    #[test]
    fn a_setting_is_a_whole_number_above_zero_or_the_default() {
        assert_eq!(positive(None, 7), 7);
        for value in ["1", "2", "36500", "18446744073709551615"] {
            assert_eq!(
                positive(Some(value), 7),
                value.parse::<u64>().unwrap(),
                "{value}"
            );
        }
        for value in [
            "0",
            "-5",
            "many",
            "1.5",
            "",
            " ",
            " 3",
            "3 ",
            "+",
            "1e3",
            "0x10",
            "18446744073709551616",
        ] {
            assert_eq!(positive(Some(value), 7), 7, "{value:?}");
        }
    }
}
