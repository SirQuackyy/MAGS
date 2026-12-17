BEGIN IMMEDIATE;
CREATE TABLE IF NOT EXISTS workflow_events(
 seq INTEGER PRIMARY KEY AUTOINCREMENT,idea TEXT NOT NULL,task TEXT,kind TEXT NOT NULL,
 prior TEXT,state TEXT NOT NULL,at_ms INTEGER NOT NULL);
CREATE INDEX IF NOT EXISTS event_recent ON workflow_events(idea,seq DESC);
-- Full histories stay local. Random per-page revisions survive backup/restore and
-- never expose the unredacted events to another process through the workspace.
CREATE TABLE IF NOT EXISTS event_page_revision(page INTEGER PRIMARY KEY, nonce TEXT NOT NULL);
INSERT OR IGNORE INTO event_page_revision SELECT (seq-1)/512,hex(randomblob(16)) FROM workflow_events
 WHERE NOT EXISTS(SELECT 1 FROM meta WHERE key='event-pages-v2') GROUP BY (seq-1)/512;
INSERT OR IGNORE INTO meta VALUES('event-pages-v2','1');
CREATE TRIGGER IF NOT EXISTS event_page_insert AFTER INSERT ON workflow_events BEGIN
 INSERT INTO event_page_revision VALUES((NEW.seq-1)/512,hex(randomblob(16))) ON CONFLICT(page) DO UPDATE SET nonce=excluded.nonce;
END;
CREATE TRIGGER IF NOT EXISTS event_page_update AFTER UPDATE ON workflow_events BEGIN
 INSERT INTO event_page_revision VALUES((OLD.seq-1)/512,hex(randomblob(16))) ON CONFLICT(page) DO UPDATE SET nonce=excluded.nonce;
 INSERT INTO event_page_revision VALUES((NEW.seq-1)/512,hex(randomblob(16))) ON CONFLICT(page) DO UPDATE SET nonce=excluded.nonce;
END;
CREATE TRIGGER IF NOT EXISTS event_page_delete AFTER DELETE ON workflow_events BEGIN
 INSERT INTO event_page_revision VALUES((OLD.seq-1)/512,hex(randomblob(16))) ON CONFLICT(page) DO UPDATE SET nonce=excluded.nonce;
END;
CREATE INDEX IF NOT EXISTS event_subject ON workflow_events(idea,task,kind,seq);
CREATE TABLE IF NOT EXISTS holds_v2(consumer TEXT NOT NULL,producer TEXT NOT NULL,PRIMARY KEY(consumer,producer)) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS holds_by_source ON holds_v2(producer,consumer);
CREATE TABLE IF NOT EXISTS owner_documents_v2(idea TEXT NOT NULL,task TEXT NOT NULL,revision TEXT NOT NULL,reference TEXT NOT NULL,document TEXT NOT NULL,owner TEXT NOT NULL,consumed INTEGER,PRIMARY KEY(idea,task,revision,reference)) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS decision_v2(idea TEXT NOT NULL,task TEXT NOT NULL,revision TEXT NOT NULL,reference TEXT NOT NULL,evidence TEXT NOT NULL,at_ms INTEGER NOT NULL,PRIMARY KEY(idea,task,revision,reference)) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS unity_identity_v2(base TEXT NOT NULL,path TEXT NOT NULL COLLATE NOCASE,guid TEXT NOT NULL COLLATE NOCASE,idea TEXT NOT NULL,task TEXT NOT NULL,
 PRIMARY KEY(base,path),UNIQUE(base,guid)) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS transport_receipts_v2(
 id INTEGER PRIMARY KEY AUTOINCREMENT,at_ms INTEGER NOT NULL,session TEXT NOT NULL,kind TEXT NOT NULL,
 subject TEXT NOT NULL,digest TEXT NOT NULL,UNIQUE(session,kind,subject,digest));
CREATE INDEX IF NOT EXISTS trace_subject_v2 ON transport_receipts_v2(subject,id);
CREATE TABLE IF NOT EXISTS control_history_v2(seq INTEGER PRIMARY KEY,idea TEXT NOT NULL,kind TEXT NOT NULL,state TEXT NOT NULL,at_ms INTEGER NOT NULL);
CREATE TRIGGER IF NOT EXISTS history_control_v2 AFTER INSERT ON workflow_events BEGIN
 INSERT OR REPLACE INTO control_history_v2 VALUES(NEW.seq,NEW.idea,NEW.kind,NEW.state,NEW.at_ms);
 DELETE FROM control_history_v2 WHERE seq<=NEW.seq-8192;
END;
CREATE TRIGGER IF NOT EXISTS history_redaction_v2 AFTER DELETE ON workflow_events BEGIN
 DELETE FROM control_history_v2 WHERE seq=OLD.seq;
END;
CREATE TRIGGER IF NOT EXISTS history_rewrite_v2 AFTER UPDATE ON workflow_events BEGIN
 DELETE FROM control_history_v2 WHERE seq=OLD.seq;
END;
CREATE VIEW IF NOT EXISTS workflow_state_v2 AS
 WITH RECURSIVE reach(producer,consumer) AS (
 SELECT producer,consumer FROM holds_v2 WHERE producer<>consumer
 UNION SELECT r.producer,h.consumer FROM reach r JOIN holds_v2 h ON h.producer=r.consumer WHERE r.producer<>h.consumer
 ), downstream AS (SELECT producer,count(*) n FROM reach GROUP BY producer),
 tallies AS (SELECT idea_id, count(*) total, sum(status='running') active, sum(status='done') finished,
 sum(status='failed') failed,sum(status='awaiting-review') reviews,sum(status='paused') paused FROM tasks GROUP BY idea_id),
 affected AS (SELECT producer,count(*) fanout,sum(NOT EXISTS(SELECT 1 FROM holds_v2 o WHERE o.consumer=h.consumer AND o.producer<>h.producer)) releases FROM holds_v2 h GROUP BY producer)
 SELECT i.id idea,coalesce(t.active,0) active,coalesce(a.fanout,0) affected,coalesce(a.releases,0) releases,
 coalesce(d.n,0) downstream,coalesce(t.finished,0) completed,coalesce(t.total,0) total,
 coalesce((SELECT max(seq) FROM workflow_events WHERE idea=i.id),0) revision,
 max(i.updated_ms,coalesce((SELECT at_ms FROM workflow_events WHERE idea=i.id ORDER BY seq DESC LIMIT 1),0)) observed_ms,
 CASE WHEN EXISTS(SELECT 1 FROM meta WHERE key='mags-cancelled:'||i.id) THEN 'cancelled'
 WHEN EXISTS(SELECT 1 FROM meta WHERE key='mags-pause:'||i.id) THEN 'paused'
 WHEN EXISTS(SELECT 1 FROM meta WHERE key='mags-plan-error:'||i.id) THEN 'planning-failed'
 WHEN i.gate='awaiting-approval' AND EXISTS(SELECT 1 FROM holds_v2 WHERE consumer=i.id) THEN 'dependency'
 WHEN i.gate<>'approved' THEN i.gate
 WHEN t.total=t.finished AND EXISTS(SELECT 1 FROM meta WHERE key='main-merge:'||i.id) THEN 'merged'
 WHEN t.total=t.finished AND EXISTS(SELECT 1 FROM meta WHERE key='merge-blocked:'||i.id AND value LIKE '%architecture [%') THEN 'architecture'
 WHEN t.total=t.finished AND EXISTS(SELECT 1 FROM meta WHERE key='merge-blocked:'||i.id) THEN 'merge-blocked'
 WHEN t.total=t.finished THEN 'verifying'
 WHEN t.active>0 THEN 'running'
 WHEN t.reviews>0 THEN 'review'
 WHEN t.failed>0 THEN 'failed'
 WHEN t.paused>0 THEN 'paused'
 ELSE 'queued' END phase
 FROM ideas i LEFT JOIN tallies t ON t.idea_id=i.id LEFT JOIN affected a ON a.producer=i.id LEFT JOIN downstream d ON d.producer=i.id;
INSERT OR IGNORE INTO meta VALUES('reliability-v2','1');
CREATE TABLE IF NOT EXISTS worker_samples(seq INTEGER PRIMARY KEY,role TEXT NOT NULL,elapsed INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS role_notes(id INTEGER PRIMARY KEY,role TEXT NOT NULL,section TEXT NOT NULL,body TEXT NOT NULL,at_ms INTEGER NOT NULL,UNIQUE(role,section,body));
CREATE TABLE IF NOT EXISTS dispatch_status(idea TEXT NOT NULL,task TEXT NOT NULL,reason TEXT NOT NULL,at_ms INTEGER NOT NULL,PRIMARY KEY(idea,task));
CREATE TABLE IF NOT EXISTS team_messages(id INTEGER PRIMARY KEY,sender TEXT NOT NULL,task TEXT NOT NULL,kind TEXT NOT NULL,target TEXT NOT NULL,body TEXT NOT NULL,at_ms INTEGER NOT NULL,UNIQUE(sender,task,target,body));
CREATE INDEX IF NOT EXISTS message_target ON team_messages(target,id);
CREATE TABLE IF NOT EXISTS task_links(idea TEXT NOT NULL,producer TEXT NOT NULL,consumer TEXT NOT NULL,PRIMARY KEY(idea,producer,consumer)) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS by_consumer ON task_links(idea,consumer);
CREATE TABLE IF NOT EXISTS artifacts(idea TEXT NOT NULL,task TEXT NOT NULL,step INTEGER NOT NULL,revision TEXT NOT NULL,stamp INTEGER NOT NULL,PRIMARY KEY(idea,task,step,revision));
CREATE TABLE IF NOT EXISTS failure_history(idea TEXT NOT NULL,task TEXT NOT NULL,attempt INTEGER NOT NULL,fingerprint TEXT NOT NULL,report TEXT NOT NULL,at_ms INTEGER NOT NULL,verified INTEGER NOT NULL DEFAULT 0,PRIMARY KEY(idea,task,attempt,fingerprint));
CREATE INDEX IF NOT EXISTS by_failure ON failure_history(fingerprint,verified,at_ms);
CREATE TRIGGER IF NOT EXISTS dispatch_insert AFTER INSERT ON tasks BEGIN
 INSERT OR IGNORE INTO task_links SELECT NEW.idea_id,value,NEW.task_id FROM json_each(NEW.deps);
 INSERT INTO workflow_events(idea,task,kind,state,at_ms) VALUES(NEW.idea_id,NEW.task_id,'task',NEW.status,NEW.updated_ms);
END;
CREATE TRIGGER IF NOT EXISTS dispatch_edges AFTER UPDATE OF deps ON tasks WHEN NEW.deps<>OLD.deps BEGIN
 DELETE FROM task_links WHERE idea=NEW.idea_id AND consumer=NEW.task_id;
 INSERT OR IGNORE INTO task_links SELECT NEW.idea_id,value,NEW.task_id FROM json_each(NEW.deps);
END;
CREATE TRIGGER IF NOT EXISTS dispatch_delete AFTER DELETE ON tasks BEGIN
 DELETE FROM task_links WHERE idea=OLD.idea_id AND consumer=OLD.task_id;
 DELETE FROM dispatch_status WHERE idea=OLD.idea_id AND task=OLD.task_id;
END;
CREATE TRIGGER IF NOT EXISTS dispatch_transition AFTER UPDATE OF status ON tasks WHEN OLD.status<>NEW.status BEGIN
 DELETE FROM dispatch_status WHERE idea=NEW.idea_id AND task=NEW.task_id;
 INSERT INTO worker_samples(seq,role,elapsed)
 SELECT seq,NEW.role,NEW.updated_ms-at_ms FROM workflow_events
 WHERE NEW.status='done' AND OLD.status='running' AND idea=NEW.idea_id AND task=NEW.task_id AND kind='task' AND state='running'
 ORDER BY seq DESC LIMIT 1;
 INSERT INTO workflow_events(idea,task,kind,prior,state,at_ms) VALUES(NEW.idea_id,NEW.task_id,'task',OLD.status,NEW.status,NEW.updated_ms);
 UPDATE failure_history SET verified=1 WHERE NEW.status='done' AND idea=NEW.idea_id AND task=NEW.task_id AND attempt=(SELECT MAX(attempt) FROM failure_history WHERE idea=NEW.idea_id AND task=NEW.task_id);
END;
CREATE TRIGGER IF NOT EXISTS dispatch_gate AFTER UPDATE OF gate ON ideas WHEN NEW.gate<>OLD.gate BEGIN
 INSERT INTO workflow_events(idea,kind,prior,state,at_ms) VALUES(NEW.id,'gate',OLD.gate,NEW.gate,NEW.updated_ms);
END;
CREATE TRIGGER IF NOT EXISTS dispatch_backlog AFTER UPDATE OF status ON backlog WHEN NEW.idea_id IS NOT NULL AND NEW.status<>OLD.status BEGIN
 INSERT INTO workflow_events(idea,kind,prior,state,at_ms) VALUES(NEW.idea_id,'backlog',OLD.status,NEW.status,CAST(unixepoch('subsec')*1000 AS INTEGER));
END;
CREATE TRIGGER IF NOT EXISTS dispatch_checkpoint AFTER INSERT ON checkpoints BEGIN
 INSERT OR IGNORE INTO artifacts VALUES(NEW.idea_id,NEW.task_id,NEW.step,NEW.commit_oid,NEW.created_ms);
 INSERT INTO workflow_events(idea,task,kind,state,at_ms) VALUES(NEW.idea_id,NEW.task_id,'checkpoint','saved',NEW.created_ms);
END;
INSERT OR IGNORE INTO task_links SELECT t.idea_id,d.value,t.task_id FROM tasks t,json_each(t.deps) d WHERE NOT EXISTS(SELECT 1 FROM meta WHERE key='orchestration-v1');
INSERT OR IGNORE INTO artifacts SELECT idea_id,task_id,step,commit_oid,created_ms FROM checkpoints WHERE NOT EXISTS(SELECT 1 FROM meta WHERE key='orchestration-v1');
INSERT OR IGNORE INTO meta VALUES('orchestration-v1','1');
COMMIT;
