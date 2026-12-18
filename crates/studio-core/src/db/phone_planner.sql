BEGIN IMMEDIATE;
CREATE TABLE IF NOT EXISTS phone_workflow_fenced_v2 (
 ticket TEXT PRIMARY KEY NOT NULL REFERENCES phone_workflow_intake_v1(ticket),
 desktop TEXT NOT NULL,
 policy TEXT NOT NULL,
 claim TEXT NOT NULL UNIQUE,
 checksum TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS phone_workflow_fenced_desktop_v2
 ON phone_workflow_fenced_v2(desktop,policy);
CREATE TRIGGER IF NOT EXISTS phone_workflow_fenced_keep_v2
 BEFORE DELETE ON phone_workflow_fenced_v2
 BEGIN SELECT RAISE(ABORT,'Retain the phone planner reservation'); END;
CREATE TRIGGER IF NOT EXISTS phone_workflow_fenced_immutable_v2
 BEFORE UPDATE ON phone_workflow_fenced_v2
 BEGIN SELECT RAISE(ABORT,'The phone planner reservation is immutable'); END;
COMMIT;
