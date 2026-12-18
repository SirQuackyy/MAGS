-- Existing or restored rows acquire no intake by migration. These tables,
-- including retired backlog identities, survive unlink and user deletion.
BEGIN IMMEDIATE;
CREATE TABLE IF NOT EXISTS workflow_policy_v2 (
 singleton INTEGER PRIMARY KEY CHECK(singleton=1), binding TEXT NOT NULL,
 policy TEXT NOT NULL, checksum TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS workflow_intake_v2 (
 birth TEXT PRIMARY KEY NOT NULL, binding TEXT NOT NULL, policy TEXT NOT NULL,
 repository TEXT NOT NULL, scope TEXT NOT NULL, source TEXT NOT NULL, request TEXT NOT NULL,
 backlog INTEGER UNIQUE, idea TEXT UNIQUE, seq INTEGER, created_ms INTEGER,
 delegation TEXT NOT NULL, checksum TEXT NOT NULL,
 CHECK((idea IS NULL AND seq IS NULL AND created_ms IS NULL AND backlog IS NOT NULL)
    OR (idea IS NOT NULL AND seq IS NOT NULL AND created_ms IS NOT NULL))
);
CREATE TABLE IF NOT EXISTS workflow_registration_v2 (
 birth TEXT PRIMARY KEY NOT NULL, idea TEXT NOT NULL UNIQUE, manifest TEXT NOT NULL,
 payload TEXT NOT NULL, receipt TEXT, checksum TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS workflow_removed_backlog_v2 (
 backlog INTEGER PRIMARY KEY, birth TEXT NOT NULL UNIQUE
);
CREATE TABLE IF NOT EXISTS workflow_permit_v2 (
 singleton INTEGER PRIMARY KEY CHECK(singleton=1), nonce TEXT NOT NULL UNIQUE
);
CREATE TRIGGER IF NOT EXISTS workflow_retire_backlog_v2 AFTER DELETE ON backlog BEGIN
 INSERT INTO workflow_removed_backlog_v2(backlog,birth)
 SELECT OLD.id,birth FROM workflow_intake_v2 WHERE backlog=OLD.id;
END;
CREATE TRIGGER IF NOT EXISTS workflow_intake_keep_v2 BEFORE DELETE ON workflow_intake_v2
 BEGIN SELECT RAISE(ABORT,'Retain the workflow intake'); END;
CREATE TRIGGER IF NOT EXISTS workflow_intake_link_v2 BEFORE UPDATE ON workflow_intake_v2
 WHEN OLD.idea IS NOT NULL OR NEW.idea IS NULL OR NEW.birth<>OLD.birth OR NEW.binding<>OLD.binding
 OR NEW.policy<>OLD.policy OR NEW.repository<>OLD.repository OR NEW.scope<>OLD.scope
 OR NEW.source<>OLD.source OR NEW.request<>OLD.request OR NEW.backlog IS NOT OLD.backlog
 OR NEW.delegation<>OLD.delegation
 BEGIN SELECT RAISE(ABORT,'Workflow intake changed'); END;
CREATE TRIGGER IF NOT EXISTS workflow_registration_keep_v2 BEFORE DELETE ON workflow_registration_v2
 BEGIN SELECT RAISE(ABORT,'Retain the workflow receipt'); END;
CREATE TRIGGER IF NOT EXISTS workflow_registration_ack_v2 BEFORE UPDATE ON workflow_registration_v2
 WHEN OLD.receipt IS NOT NULL OR NEW.receipt IS NULL OR NEW.birth<>OLD.birth
 OR NEW.idea<>OLD.idea OR NEW.manifest<>OLD.manifest OR NEW.payload<>OLD.payload
 BEGIN SELECT RAISE(ABORT,'Workflow approval changed'); END;

-- A pre-registration desktop knows the ordinary dispatch permit. It must
-- also present the registration permit, even after an explicit detach or a
-- restore that lost the registration tables. The legacy slug has <=32 bytes.
CREATE TRIGGER IF NOT EXISTS workflow_member_insert_v2 BEFORE INSERT ON tasks
 WHEN NEW.idea_id GLOB 'idea-[0-9]*-n????????????????????????????????'
 AND (NEW.status NOT IN ('pending','ready') OR NEW.attempts<>0
      OR EXISTS(SELECT 1 FROM workflow_registration_v2 WHERE idea=NEW.idea_id)
      OR NOT EXISTS(SELECT 1 FROM workflow_intake_v2 WHERE idea=NEW.idea_id))
 BEGIN SELECT RAISE(ABORT,'Registered workflow membership required'); END;
CREATE TRIGGER IF NOT EXISTS workflow_member_delete_v2 BEFORE DELETE ON tasks
 WHEN OLD.idea_id GLOB 'idea-[0-9]*-n????????????????????????????????'
 BEGIN SELECT RAISE(ABORT,'Preserve registered workflow membership'); END;
CREATE TRIGGER IF NOT EXISTS workflow_member_change_v2
 BEFORE UPDATE OF idea_id,task_id,role,title,detail,deps,consumes ON tasks
 WHEN (OLD.idea_id GLOB 'idea-[0-9]*-n????????????????????????????????'
    OR NEW.idea_id GLOB 'idea-[0-9]*-n????????????????????????????????')
 AND (OLD.idea_id<>NEW.idea_id OR OLD.task_id<>NEW.task_id OR OLD.role<>NEW.role
    OR OLD.title<>NEW.title OR OLD.detail<>NEW.detail OR OLD.deps<>NEW.deps OR OLD.consumes<>NEW.consumes)
 BEGIN SELECT RAISE(ABORT,'Registered workflow membership changed'); END;
CREATE TRIGGER IF NOT EXISTS workflow_member_claim_v2 BEFORE UPDATE OF status ON tasks
 WHEN NEW.status='running' AND OLD.status!='running'
 AND NEW.idea_id GLOB 'idea-[0-9]*-n????????????????????????????????'
 BEGIN
 SELECT CASE WHEN NOT EXISTS (
   SELECT 1 FROM workflow_permit_v2 p JOIN dispatch_journal_v2 j ON j.nonce=p.nonce
   JOIN workflow_intake_v2 i ON i.idea=j.idea AND i.binding=j.binding
   JOIN workflow_registration_v2 r ON r.birth=i.birth AND r.idea=i.idea
   JOIN dispatch_binding_v2 b ON b.binding=j.binding AND b.mode='strict'
   WHERE j.idea=NEW.idea_id AND j.task=NEW.task_id AND j.phase='claimed' AND r.receipt IS NOT NULL
     AND (SELECT COUNT(*) FROM meta WHERE key IN ('mags-authorized-dispatch-v1','mags-durable-dispatch-v2') AND value=b.binding)=2
 ) THEN RAISE(ABORT,'Registered workflow start required') END;
 DELETE FROM workflow_permit_v2;
END;
COMMIT;
