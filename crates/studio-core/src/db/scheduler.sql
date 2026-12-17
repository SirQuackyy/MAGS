-- These projections are disposable. The original task rows, retained worker
-- events, checkpoints and owner receipts are never reconstructed from them.
BEGIN IMMEDIATE;
CREATE TABLE IF NOT EXISTS scheduler_versions(
 idea TEXT PRIMARY KEY, shape TEXT NOT NULL, cursor INTEGER NOT NULL) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS scheduler_delta(
 idea TEXT NOT NULL, cursor INTEGER NOT NULL, task TEXT NOT NULL,
 status TEXT NOT NULL, attempts INTEGER NOT NULL, PRIMARY KEY(idea,cursor)) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS scheduler_epoch(
 singleton INTEGER PRIMARY KEY CHECK(singleton=1), policy INTEGER NOT NULL, samples INTEGER NOT NULL);
INSERT OR IGNORE INTO scheduler_epoch VALUES(1,0,0);
CREATE TABLE IF NOT EXISTS dispatch_heartbeat(idea TEXT PRIMARY KEY,at_ms INTEGER NOT NULL) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS scheduler_asset ON review_items(idea_id,id) WHERE asset_id IS NOT NULL;
CREATE INDEX IF NOT EXISTS scheduler_priority ON backlog(idea_id,priority);
-- An old copy may retain the migration marker but lack one or more
-- projection rows. Remove unbound history BEFORE resetting those cursors,
-- otherwise the next committed status can collide with an old delta.
-- Probe once per distinct idea via the existing covering primary keys.
-- A partially restored version can also lag its own retained history.
-- Rotate only that idea's shape so an earlier permit can never match again.
DELETE FROM scheduler_versions WHERE shape='' OR typeof(cursor)<>'integer'
 OR cursor<0 OR cursor=9223372036854775807
 OR EXISTS(SELECT 1 FROM scheduler_delta d
           WHERE d.idea=scheduler_versions.idea AND d.cursor>scheduler_versions.cursor);
DELETE FROM scheduler_delta WHERE idea IN (
 SELECT d.idea FROM (SELECT DISTINCT idea FROM scheduler_delta) d
 WHERE NOT EXISTS(SELECT 1 FROM scheduler_versions v WHERE v.idea=d.idea));
INSERT INTO scheduler_versions(idea,shape,cursor)
 SELECT t.idea_id,hex(randomblob(16)),0 FROM (SELECT DISTINCT idea_id FROM tasks) t
 WHERE NOT EXISTS(SELECT 1 FROM scheduler_versions v WHERE v.idea=t.idea_id);
INSERT OR IGNORE INTO meta VALUES('scheduler-v1','1');

CREATE TRIGGER IF NOT EXISTS scheduler_gate AFTER UPDATE OF gate ON ideas
 WHEN NEW.gate<>OLD.gate BEGIN
 UPDATE scheduler_epoch SET policy=policy+1 WHERE singleton=1;
END;
CREATE TRIGGER IF NOT EXISTS scheduler_add AFTER INSERT ON tasks BEGIN
 INSERT INTO scheduler_versions VALUES(NEW.idea_id,hex(randomblob(16)),0)
 ON CONFLICT(idea) DO UPDATE SET shape=excluded.shape,cursor=0;
 DELETE FROM scheduler_delta WHERE idea=NEW.idea_id;
END;
CREATE TRIGGER IF NOT EXISTS scheduler_remove AFTER DELETE ON tasks BEGIN
 UPDATE scheduler_versions SET shape=hex(randomblob(16)),cursor=0 WHERE idea=OLD.idea_id;
 DELETE FROM scheduler_delta WHERE idea=OLD.idea_id;
END;
CREATE TRIGGER IF NOT EXISTS scheduler_edit AFTER UPDATE ON tasks
 WHEN OLD.idea_id<>NEW.idea_id OR OLD.task_id<>NEW.task_id OR OLD.rowid<>NEW.rowid
   OR OLD.deps<>NEW.deps OR OLD.consumes<>NEW.consumes OR OLD.title<>NEW.title
   OR OLD.detail<>NEW.detail OR OLD.role<>NEW.role BEGIN
 UPDATE scheduler_versions SET shape=hex(randomblob(16)),cursor=0 WHERE idea=OLD.idea_id;
 INSERT INTO scheduler_versions VALUES(NEW.idea_id,hex(randomblob(16)),0)
 ON CONFLICT(idea) DO UPDATE SET shape=excluded.shape,cursor=0;
 DELETE FROM scheduler_delta WHERE idea IN (OLD.idea_id,NEW.idea_id);
END;
CREATE TRIGGER IF NOT EXISTS scheduler_transition AFTER UPDATE OF status,attempts ON tasks
 WHEN OLD.status<>NEW.status OR OLD.attempts<>NEW.attempts BEGIN
 UPDATE scheduler_versions SET cursor=cursor+1 WHERE idea=NEW.idea_id;
 INSERT INTO scheduler_delta
 SELECT NEW.idea_id,cursor,NEW.task_id,NEW.status,NEW.attempts FROM scheduler_versions WHERE idea=NEW.idea_id;
 DELETE FROM scheduler_delta WHERE idea=NEW.idea_id AND cursor <=
   (SELECT cursor-2048 FROM scheduler_versions WHERE idea=NEW.idea_id);
END;
CREATE TRIGGER IF NOT EXISTS scheduler_worker_samples_insert AFTER INSERT ON worker_samples
 BEGIN UPDATE scheduler_epoch SET samples=samples+1 WHERE singleton=1; END;
CREATE TRIGGER IF NOT EXISTS scheduler_worker_samples_update AFTER UPDATE ON worker_samples
 BEGIN UPDATE scheduler_epoch SET samples=samples+1 WHERE singleton=1; END;
CREATE TRIGGER IF NOT EXISTS scheduler_worker_samples_delete AFTER DELETE ON worker_samples
 BEGIN UPDATE scheduler_epoch SET samples=samples+1 WHERE singleton=1; END;
CREATE TRIGGER IF NOT EXISTS scheduler_review_items_insert AFTER INSERT ON review_items
 BEGIN UPDATE scheduler_epoch SET policy=policy+1 WHERE singleton=1; END;
CREATE TRIGGER IF NOT EXISTS scheduler_review_items_update AFTER UPDATE ON review_items
 BEGIN UPDATE scheduler_epoch SET policy=policy+1 WHERE singleton=1; END;
CREATE TRIGGER IF NOT EXISTS scheduler_review_items_delete AFTER DELETE ON review_items
 BEGIN UPDATE scheduler_epoch SET policy=policy+1 WHERE singleton=1; END;
CREATE TRIGGER IF NOT EXISTS scheduler_decision_v2_insert AFTER INSERT ON decision_v2
 BEGIN UPDATE scheduler_epoch SET policy=policy+1 WHERE singleton=1; END;
CREATE TRIGGER IF NOT EXISTS scheduler_decision_v2_update AFTER UPDATE ON decision_v2
 BEGIN UPDATE scheduler_epoch SET policy=policy+1 WHERE singleton=1; END;
CREATE TRIGGER IF NOT EXISTS scheduler_decision_v2_delete AFTER DELETE ON decision_v2
 BEGIN UPDATE scheduler_epoch SET policy=policy+1 WHERE singleton=1; END;
CREATE TRIGGER IF NOT EXISTS scheduler_owner_documents_v2_insert AFTER INSERT ON owner_documents_v2
 BEGIN UPDATE scheduler_epoch SET policy=policy+1 WHERE singleton=1; END;
CREATE TRIGGER IF NOT EXISTS scheduler_owner_documents_v2_update AFTER UPDATE ON owner_documents_v2
 BEGIN UPDATE scheduler_epoch SET policy=policy+1 WHERE singleton=1; END;
CREATE TRIGGER IF NOT EXISTS scheduler_owner_documents_v2_delete AFTER DELETE ON owner_documents_v2
 BEGIN UPDATE scheduler_epoch SET policy=policy+1 WHERE singleton=1; END;
CREATE TRIGGER IF NOT EXISTS scheduler_meta_insert AFTER INSERT ON meta
 WHEN NEW.key GLOB 'task-links-v1:*' OR NEW.key GLOB 'cross-input-v1:*' OR NEW.key GLOB 'plan-v1:*' OR NEW.key GLOB 'output-v1:*' OR NEW.key GLOB 'mags-pause:*' OR NEW.key GLOB 'mags-cancelled:*' OR NEW.key GLOB 'mags-deleted:*' OR NEW.key GLOB 'mags-drain:*'
 BEGIN UPDATE scheduler_epoch SET policy=policy+1 WHERE singleton=1; END;
CREATE TRIGGER IF NOT EXISTS scheduler_meta_update AFTER UPDATE ON meta
 WHEN NEW.key GLOB 'task-links-v1:*' OR NEW.key GLOB 'cross-input-v1:*' OR NEW.key GLOB 'plan-v1:*' OR NEW.key GLOB 'output-v1:*' OR NEW.key GLOB 'mags-pause:*' OR NEW.key GLOB 'mags-cancelled:*' OR NEW.key GLOB 'mags-deleted:*' OR NEW.key GLOB 'mags-drain:*' OR OLD.key GLOB 'task-links-v1:*' OR OLD.key GLOB 'cross-input-v1:*' OR OLD.key GLOB 'plan-v1:*' OR OLD.key GLOB 'output-v1:*' OR OLD.key GLOB 'mags-pause:*' OR OLD.key GLOB 'mags-cancelled:*' OR OLD.key GLOB 'mags-deleted:*' OR OLD.key GLOB 'mags-drain:*'
 BEGIN UPDATE scheduler_epoch SET policy=policy+1 WHERE singleton=1; END;
CREATE TRIGGER IF NOT EXISTS scheduler_meta_delete AFTER DELETE ON meta
 WHEN OLD.key GLOB 'task-links-v1:*' OR OLD.key GLOB 'cross-input-v1:*' OR OLD.key GLOB 'plan-v1:*' OR OLD.key GLOB 'output-v1:*' OR OLD.key GLOB 'mags-pause:*' OR OLD.key GLOB 'mags-cancelled:*' OR OLD.key GLOB 'mags-deleted:*' OR OLD.key GLOB 'mags-drain:*'
 BEGIN UPDATE scheduler_epoch SET policy=policy+1 WHERE singleton=1; END;
COMMIT;
