-- A delivered phone request reserves a local identity before any planner
-- starts. No existing workflow or old phone ticket is upgraded by migration.
BEGIN IMMEDIATE;
CREATE TABLE IF NOT EXISTS phone_workflow_intake_v1 (
 ticket TEXT PRIMARY KEY NOT NULL,
 birth TEXT NOT NULL UNIQUE,
 idea TEXT NOT NULL UNIQUE,
 seq INTEGER NOT NULL UNIQUE CHECK(seq>0 AND seq<=9007199254740991),
 created_ms INTEGER NOT NULL CHECK(created_ms>0 AND created_ms<=9007199254740991),
 binding TEXT NOT NULL,
 repository TEXT NOT NULL,
 delivery TEXT NOT NULL,
 checksum TEXT NOT NULL
);
CREATE TRIGGER IF NOT EXISTS phone_workflow_intake_keep_v1
 BEFORE DELETE ON phone_workflow_intake_v1
 BEGIN SELECT RAISE(ABORT,'Retain the phone workflow identity'); END;
CREATE TRIGGER IF NOT EXISTS phone_workflow_intake_immutable_v1
 BEFORE UPDATE ON phone_workflow_intake_v1
 BEGIN SELECT RAISE(ABORT,'The phone workflow identity is immutable'); END;
CREATE TABLE IF NOT EXISTS phone_workflow_planning_v1 (
 ticket TEXT PRIMARY KEY NOT NULL REFERENCES phone_workflow_intake_v1(ticket),
 claim TEXT NOT NULL UNIQUE,
 expires INTEGER NOT NULL CHECK(expires>=0),
 recorded_ms INTEGER NOT NULL CHECK(recorded_ms>0),
 checksum TEXT NOT NULL
);
CREATE TRIGGER IF NOT EXISTS phone_workflow_planning_keep_v1
 BEFORE DELETE ON phone_workflow_planning_v1
 BEGIN SELECT RAISE(ABORT,'Retain the phone planning consumption receipt'); END;
CREATE TRIGGER IF NOT EXISTS phone_workflow_planning_immutable_v1
 BEFORE UPDATE ON phone_workflow_planning_v1
 BEGIN SELECT RAISE(ABORT,'The phone planning consumption receipt is immutable'); END;
COMMIT;
