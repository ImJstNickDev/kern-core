use crate::{Context, Result, dev, engine, error_code, registry};
use anyhow::{Context as _, bail, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use std::time::{SystemTime, UNIX_EPOCH};
use uuid::Uuid;

pub fn init(db: &Connection) -> Result<()> {
    db.execute_batch("CREATE TABLE IF NOT EXISTS clock(id INTEGER PRIMARY KEY CHECK(id=1),generation INTEGER NOT NULL);
    INSERT OR IGNORE INTO clock VALUES (1,0);
    CREATE TABLE IF NOT EXISTS plans(id TEXT PRIMARY KEY, action TEXT NOT NULL, params TEXT NOT NULL, approvals TEXT NOT NULL, generation INTEGER NOT NULL, expires INTEGER NOT NULL);
    CREATE TABLE IF NOT EXISTS operations(id TEXT PRIMARY KEY, plan TEXT NOT NULL UNIQUE REFERENCES plans(id),status TEXT NOT NULL,result TEXT,error TEXT,owner TEXT,started_at INTEGER,completed_at INTEGER);
    CREATE TABLE IF NOT EXISTS operation_items(op TEXT NOT NULL REFERENCES operations(id),
        ordinal INTEGER NOT NULL, package TEXT NOT NULL, outcome TEXT NOT NULL,
        PRIMARY KEY(op,package), UNIQUE(op,ordinal));")?;
    Ok(())
}
pub(crate) fn migrate_v1(db: &Connection) -> Result<()> {
    db.execute_batch(
        "ALTER TABLE operations ADD COLUMN started_at INTEGER;
         ALTER TABLE operations ADD COLUMN completed_at INTEGER;
         UPDATE operations SET status=CASE WHEN EXISTS(
             SELECT 1 FROM json_each(operations.result,'$.items')
             WHERE json_extract(value,'$.status') IN ('succeeded','ready')) THEN 'partial' ELSE 'failed' END
         WHERE status='succeeded' AND plan IN (SELECT id FROM plans WHERE action IN ('packages.update','repositories.refresh'))
             AND json_extract(result,'$.partial_failure')=1;",
    )?;
    init(db)
}

fn attached(db: &Connection, table: &str) -> Result<bool> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_temp_master WHERE name=?)",
        [table],
        |r| r.get(0),
    )?)
}

fn running(phase: &str) -> bool {
    matches!(phase, "queued" | "fetching" | "verifying" | "applying")
}

pub(crate) fn batch_summary(items: Vec<Value>) -> Value {
    let failed = items.iter().filter(|v| v["status"] == "failed").count();
    let pending = items.iter().filter(|v| v["status"] == "pending").count();
    json!({"partial_failure":failed>0 || pending>0,"failed":failed,"pending":pending,"items":items})
}

fn terminal_batch(summary: &Value) -> &'static str {
    if summary["partial_failure"] == true {
        if summary["items"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|i| matches!(i["status"].as_str(), Some("succeeded" | "ready")))
        {
            "partial"
        } else {
            "failed"
        }
    } else {
        "succeeded"
    }
}

fn saved_batch(db: &Connection, op: &str) -> Result<Option<Value>> {
    let mut stmt = db.prepare("SELECT outcome FROM operation_items WHERE op=? ORDER BY ordinal")?;
    let items = stmt
        .query_map([op], |r| r.get::<_, String>(0))?
        .map(|r| Ok(serde_json::from_str(&r?)?))
        .collect::<Result<Vec<_>>>()?;
    Ok((!items.is_empty()).then(|| batch_summary(items)))
}

fn warn_after_commit(receipt: &mut Value, message: &str) {
    let warning = format!("The change was committed. Finalization reported: {message}");
    if let Some(warnings) = receipt["warnings"].as_array_mut() {
        warnings.push(json!(warning));
    } else {
        receipt["warnings"] = json!([warning]);
    }
}

/// The activate transaction writes a compact success receipt. A failure after that
/// commit must not downgrade an already visible activation.
pub(crate) fn run_batch_item(
    db: &Connection,
    id: &str,
    run: impl FnOnce() -> Result<Value>,
) -> Result<Value> {
    let tracked = attached(db, "current_operation")?;
    if tracked {
        db.execute_batch("CREATE TEMP TABLE IF NOT EXISTS current_item(package TEXT PRIMARY KEY); DELETE FROM temp.current_item;")?;
        db.execute("INSERT INTO temp.current_item VALUES(?)", [id])?;
    }
    let item = match run() {
        Ok(v) => json!({"id":id,"status":"succeeded","result":v}),
        Err(e) if crate::error_code(&e) == "CANCELLED" => return Err(e),
        Err(e) => json!({"id":id,"status":"failed","error":e.to_string()}),
    };
    if tracked {
        db.execute("UPDATE operation_items SET outcome=? WHERE op IN (SELECT id FROM temp.current_operation)
            AND package=? AND json_extract(outcome,'$.status')='pending'",params![item.to_string(),id])?;
        let result: String = db.query_row("SELECT outcome FROM operation_items WHERE op IN (SELECT id FROM temp.current_operation) AND package=?", [id],|r|r.get(0))?;
        let mut recorded: Value = serde_json::from_str(&result)?;
        if recorded["status"] == "succeeded"
            && let Some(message) = item["error"].as_str()
        {
            warn_after_commit(&mut recorded["result"], message);
            db.execute("UPDATE operation_items SET outcome=? WHERE op IN (SELECT id FROM temp.current_operation) AND package=?",
                params![recorded.to_string(), id])?;
        }
        return Ok(recorded);
    }
    Ok(item)
}
/// Persist the domain result in the same SQLite commit as its visible state.
pub(crate) fn receipt(db: &Connection, result: &Value) -> Result<()> {
    if attached(db, "current_item")? {
        db.execute("UPDATE operation_items SET outcome=json_object('id',package,'status','succeeded','result',json(?))
            WHERE op IN (SELECT id FROM temp.current_operation) AND package IN (SELECT package FROM temp.current_item)",
            [result.to_string()])?;
    } else if attached(db, "current_operation")? {
        db.execute("UPDATE operations SET result=? WHERE id IN (SELECT id FROM temp.current_operation) AND status='applying'",[result.to_string()])?;
    }
    Ok(())
}
/// Link the cancellable staging window to the durable operation polled by clients.
pub(crate) fn stage_phase(db: &Connection, phase: &str) -> Result<()> {
    if !attached(db, "current_operation")? {
        return Ok(());
    }
    let status: Option<String> = db
        .query_row(
            "SELECT status FROM operations JOIN temp.current_operation USING(id)",
            [],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(status) = status {
        ensure!(
            status != "cancelled",
            "CANCELLED: cancelled before publication"
        );
        // Once one package committed, the batch has crossed its cancellation point.
        let committed: bool = db.query_row("SELECT EXISTS(SELECT 1 FROM operation_items WHERE
            op IN (SELECT id FROM temp.current_operation) AND json_extract(outcome,'$.status')='succeeded')", [], |r|r.get(0))?;
        if committed {
            return Ok(());
        }
        ensure!(db.execute("UPDATE operations SET status=? WHERE id IN (SELECT id FROM temp.current_operation) AND status!='cancelled'",[phase])?==1,"CANCELLED: cancelled before publication");
    }
    Ok(())
}
fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}
fn owner(pid: u32) -> Option<String> {
    let s = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let start = s.rsplit_once(") ")?.1.split_whitespace().nth(19)?;
    Some(format!("{pid}/{start}"))
}
const MUTATIONS: &[&str] = &[
    "repositories.add",
    "repositories.refresh",
    "repositories.remove",
    "repositories.rename",
    "repositories.enable",
    "repositories.disable",
    "packages.install",
    "packages.track",
    "packages.update",
    "packages.uninstall",
    "packages.rollback",
    "packages.pin",
    "packages.unpin",
    "shims.expose",
    "shims.unexpose",
    "config.set",
    "system.gc",
    "dev.install",
];
impl Context {
    pub fn plan(&self, action: &str, p: &Value) -> Result<Value> {
        ensure!(
            MUTATIONS.contains(&action),
            "METHOD_NOT_FOUND: unknown mutation"
        );
        let params = p.as_object().context("INVALID_PARAMS: expected object")?;
        ensure!(
            params.keys().all(|k| !k.starts_with('_')),
            "INVALID_PARAMS: reserved parameter"
        );
        let _guard = self.writer()?;
        let mut reviewed = if action.starts_with("repositories.") {
            registry::plan(self, action, p)?
        } else if action.starts_with("packages.")
            || action.starts_with("shims.")
            || action == "system.gc"
        {
            engine::plan(self, action, p)?
        } else if action == "dev.install" {
            dev::plan_install(self, p)?
        } else {
            p.clone()
        };
        let mut approvals = Vec::new();
        if action == "repositories.add" {
            approvals.push("trust");
        }
        for (flag, approval) in [
            ("purge", "confirm_purge"),
            ("allow_rewind", "allow_rewind"),
            ("allow_yanked", "allow_yanked"),
        ] {
            if p[flag] == true {
                approvals.push(approval);
            }
        }
        // Apply only grants an approval stored for this particular plan.
        for a in &approvals {
            reviewed[*a] = Value::Bool(true);
        }
        let id = Uuid::new_v4().to_string();
        let expires = now() + 600;
        self.db.execute(
            "INSERT INTO plans SELECT ?1,?2,?3,?4,generation,?5 FROM clock",
            params![
                id,
                action,
                reviewed.to_string(),
                json!(approvals).to_string(),
                expires
            ],
        )?;
        Ok(
            json!({"plan_id":id,"action":action,"params":reviewed,"required_approvals":approvals,"expires":expires}),
        )
    }
    pub fn start_apply(&self, id: &str, approvals: &[String]) -> Result<Value> {
        let _guard = self.writer()?;
        let required:Option<String>=self.db.query_row("SELECT approvals FROM plans,clock WHERE plans.id=? AND expires>=? AND plans.generation=clock.generation AND NOT EXISTS(SELECT 1 FROM operations WHERE plan=plans.id)",params![id,now()],|r|r.get(0)).optional()?;
        let required: Vec<String> =
            serde_json::from_str(&required.context("PLAN_STALE: create a new plan")?)?;
        for a in required {
            ensure!(
                approvals.contains(&a),
                "{}: explicit {a} approval required",
                if a == "trust" {
                    "TRUST_REQUIRED"
                } else {
                    "CONFIRMATION_REQUIRED"
                }
            );
        }
        let op = Uuid::new_v4().to_string();
        let tx = self.db.unchecked_transaction()?;
        tx.execute(
            "INSERT INTO operations(id,plan,status,owner,started_at) VALUES(?,?,'queued',?,unixepoch())",
            params![op, id, owner(std::process::id())],
        )?;
        tx.execute(
            "INSERT INTO operation_items(op,ordinal,package,outcome)
            SELECT ?1,j.key,json_extract(j.value,'$.id'),
                CASE WHEN json_type(j.value,'$.plan') IS NULL THEN j.value
                     ELSE json_object('id',json_extract(j.value,'$.id'),'status','pending') END
            FROM plans,json_each(plans.params,'$._batch') j WHERE plans.id=?2",
            params![op, id],
        )?;
        tx.commit()?;
        Ok(json!({"operation_id":op,"status":"running","phase":"queued"}))
    }
    pub fn finish_apply(&self, op: &str) -> Result<Value> {
        let _guard = self.writer()?;
        let row=self.db.query_row("SELECT action,params,plans.generation=clock.generation AND expires>=? FROM operations JOIN plans ON plan=plans.id CROSS JOIN clock WHERE operations.id=? AND status='queued'",params![now(),op],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,bool>(2)?))).optional()?.context("CANCELLED: operation already claimed or cancelled")?;
        let result = (|| {
            ensure!(row.2, "PLAN_STALE: state changed after confirmation");
            let count = self.db.execute(
                "UPDATE operations SET status='applying' WHERE id=? AND status='queued'",
                [op],
            )?;
            ensure!(count == 1, "CANCELLED: operation cancelled");
            self.db
                .execute("UPDATE clock SET generation=generation+1", [])?;
            let p: Value = serde_json::from_str(&row.1)?;
            self.db.execute_batch("CREATE TEMP TABLE IF NOT EXISTS current_operation(id TEXT PRIMARY KEY); DELETE FROM temp.current_operation;")?;
            if p["all"] != true || p["_batch"].is_array() {
                self.db
                    .execute("INSERT INTO temp.current_operation VALUES(?)", [op])?;
            }
            match row.0.as_str() {
                "config.set" => self.set_config(&p),
                "dev.install" => dev::install(self, &p),
                m if m.starts_with("repositories.") => registry::call(self, m, &p),
                m => engine::call(self, m, &p),
            }
        })();
        self.db.execute_batch(
            "DROP TABLE IF EXISTS temp.current_item; DROP TABLE IF EXISTS temp.current_operation",
        )?;
        let value = match result {
            Ok(value) => value,
            Err(error) => {
                let receipt: Option<String> =
                    self.db
                        .query_row("SELECT result FROM operations WHERE id=?", [op], |row| {
                            row.get(0)
                        })?;
                if let Some(raw) = receipt {
                    let mut value: Value = serde_json::from_str(&raw)?;
                    warn_after_commit(&mut value, &error.to_string());
                    value
                } else {
                    self.db.execute(
                        "UPDATE operations SET status='failed',error=?,completed_at=unixepoch()
                        WHERE id=? AND status!='cancelled'",
                        params![
                            json!({"code":error_code(&error),"message":error.to_string()})
                                .to_string(),
                            op
                        ],
                    )?;
                    return Err(error);
                }
            }
        };
        self.db.execute(
            "UPDATE operations SET status=?,result=?,completed_at=unixepoch() WHERE id=? AND status!='cancelled'",
            params![terminal_batch(&value),value.to_string(),op],
        )?;
        self.operation("operations.status", &json!({"operation_id":op}))
    }
    pub fn apply(&self, id: &str, approvals: &[String]) -> Result<Value> {
        let accepted = self.start_apply(id, approvals)?;
        self.finish_apply(accepted["operation_id"].as_str().unwrap())
    }
    pub(crate) fn recover_operations(&self) -> Result<()> {
        let mut stmt = self
            .db
            .prepare("SELECT id,owner FROM operations WHERE status IN ('queued','fetching','verifying','applying')")?;
        let rows = stmt
            .query_map([], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for (id, who) in rows {
            if who
                .as_deref()
                .and_then(|w| w.split_once('/'))
                .and_then(|(pid, _)| pid.parse().ok())
                .and_then(owner)
                .as_ref()
                != who.as_ref()
                || who.is_none()
            {
                let interruption =
                    json!({"code":"IO_ERROR","message":"Manager interrupted before completion."});
                if let Some(summary) = saved_batch(&self.db, &id)? {
                    let state = terminal_batch(&summary);
                    let error = (summary["pending"].as_u64().unwrap_or(0) > 0)
                        .then(|| interruption.to_string());
                    self.db.execute("UPDATE operations SET status=?,result=?,error=?,completed_at=unixepoch() WHERE id=?",
                        params![state,summary.to_string(),error,id])?;
                } else {
                    self.db.execute("UPDATE operations SET status=CASE WHEN result IS NULL THEN 'failed' ELSE 'succeeded' END,
                        error=CASE WHEN result IS NULL THEN ? END,completed_at=unixepoch() WHERE id=?",params![interruption.to_string(),id])?;
                }
            }
        }
        Ok(())
    }
    pub(crate) fn operation(&self, m: &str, p: &Value) -> Result<Value> {
        if m == "operations.list" {
            let mut stmt = self
                .db
                .prepare("SELECT id FROM operations ORDER BY rowid DESC")?;
            let ids = stmt
                .query_map([], |r| r.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            let mut page = registry::page(ids.into_iter().map(Value::String).collect(), p)?;
            for item in page["items"].as_array_mut().expect("page of IDs") {
                *item = self.operation("operations.status", &json!({"operation_id":item}))?;
            }
            return Ok(page);
        }
        let id = p["operation_id"]
            .as_str()
            .context("INVALID_PARAMS: operation_id required")?;
        if m == "operations.cancel" {
            ensure!(
                self.db.execute(
                    "UPDATE operations SET status='cancelled',completed_at=unixepoch() WHERE id=? AND status IN ('queued','fetching','verifying')",
                    [id]
                )? == 1,
                "BUSY: operation passed its cancellation point"
            );
        }
        let row = self
            .db
            .query_row(
                "SELECT status,result,error,started_at,completed_at,action FROM operations JOIN plans ON plan=plans.id WHERE operations.id=?",
                [id],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, Option<String>>(1)?,
                        r.get::<_, Option<String>>(2)?,
                        r.get::<_, Option<i64>>(3)?,
                        r.get::<_, Option<i64>>(4)?,
                        r.get::<_, String>(5)?,
                    ))
                },
            )
            .optional()?;
        let Some((phase, v, e, started_at, completed_at, action)) = row else {
            bail!("INVALID_PARAMS: unknown operation")
        };
        let result = match v {
            Some(raw) => Some(serde_json::from_str::<Value>(&raw)?),
            None => saved_batch(&self.db, id)?,
        };
        Ok(
            json!({"operation_id":id,"action":action,"status":if running(&phase){"running"}else{&phase},"phase":phase,
            "result":result,"error":e.map(|s|serde_json::from_str::<Value>(&s)).transpose()?,
            "started_at":started_at,"completed_at":completed_at}),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn two_clients_invalidate_plans_and_can_cancel_before_publication() -> Result<()> {
        let root = tempfile::tempdir()?;
        let open = || -> Result<Context> {
            Ok(Context {
                db: Connection::open(root.path().join("db"))?,
                data: root.path().into(),
                config: root.path().into(),
                state: root.path().into(),
                bin: root.path().into(),
                cache: root.path().into(),
            })
        };
        let writer = open()?;
        let reader = open()?;
        init(&writer.db)?;
        registry::init(&writer.db)?;
        engine::init(&writer.db)?;
        let change = json!({"key":"network.timeout_seconds","value":10});
        let original = reader.plan("config.set", &change)?;
        let later = writer.plan("config.set", &change)?;
        writer.apply(later["plan_id"].as_str().unwrap(), &[])?;
        let stale = reader
            .apply(original["plan_id"].as_str().unwrap(), &[])
            .unwrap_err();
        assert_eq!(error_code(&stale), "PLAN_STALE");

        // Simulate the worker at the point where the payload is being read.
        let p = writer.plan("config.set", &change)?;
        let op = writer.start_apply(p["plan_id"].as_str().unwrap(), &[])?;
        let id = op["operation_id"].as_str().unwrap();
        writer
            .db
            .execute_batch("CREATE TEMP TABLE current_operation(id TEXT)")?;
        writer
            .db
            .execute("INSERT INTO current_operation VALUES(?)", [id])?;
        stage_phase(&writer.db, "verifying")?;
        assert_eq!(
            reader.operation("operations.cancel", &op)?["status"],
            "cancelled"
        );
        assert_eq!(
            error_code(&stage_phase(&writer.db, "applying").unwrap_err()),
            "CANCELLED"
        );
        Ok(())
    }
    #[test]
    fn recovery_reports_the_committed_outcome() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let ctx = Context {
            db: Connection::open_in_memory()?,
            data: tmp.path().into(),
            config: tmp.path().into(),
            state: tmp.path().into(),
            bin: tmp.path().into(),
            cache: tmp.path().into(),
        };
        init(&ctx.db)?;
        ctx.db.execute_batch(
            "INSERT INTO plans VALUES('p','packages.install','{}','[]',0,0);
        INSERT INTO operations(id,plan,status,owner) VALUES('o','p','applying','0/never');
        CREATE TEMP TABLE current_operation(id TEXT); INSERT INTO current_operation VALUES('o');",
        )?;
        {
            let tx = ctx.db.unchecked_transaction()?;
            receipt(&tx, &json!({"revision":"discarded"}))?;
            tx.rollback()?;
        }
        assert_eq!(
            ctx.operation("operations.status", &json!({"operation_id":"o"}))?["result"],
            Value::Null
        );
        let tx = ctx.db.unchecked_transaction()?;
        receipt(&tx, &json!({"revision":"committed"}))?;
        tx.commit()?;
        ctx.recover_operations()?;
        let outcome = ctx.operation("operations.status", &json!({"operation_id":"o"}))?;
        assert_eq!(outcome["status"], "succeeded");
        assert_eq!(outcome["result"]["revision"], "committed");
        Ok(())
    }
}
