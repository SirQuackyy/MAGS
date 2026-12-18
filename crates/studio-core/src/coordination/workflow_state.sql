-- Existing projects install this projection in place. No historical rows change.
DROP VIEW IF EXISTS workflow_state_v2;
CREATE VIEW workflow_state_v2 AS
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
 WHEN t.total=t.finished AND i.source='producer-repair' AND EXISTS(
    SELECT 1 FROM meta m JOIN meta r ON r.key=m.value
      JOIN meta l ON l.key='repair-draft-link:'||i.id
      JOIN meta a ON a.key='repair-return-approval-v1:'||i.id
    WHERE m.key='repair-adopted-v1:'||i.id
      AND instr(r.key,'repair-return-v1:'||i.id||':')=1
      AND CASE WHEN json_valid(r.value) AND json_valid(l.value) THEN
         json_extract(r.value,'$.workflow')=i.id
         AND json_extract(r.value,'$.parent')=json_extract(l.value,'$.parent')
         AND json_extract(r.value,'$.requestDigest')=json_extract(l.value,'$.evidence')
         AND a.value IN ('manual:'||json_extract(l.value,'$.blueprint'),
                         'automatic:'||json_extract(l.value,'$.blueprint')) ELSE 0 END
 ) THEN 'adopted'
 WHEN t.total=t.finished AND i.source='producer-repair'
    AND EXISTS(SELECT 1 FROM meta WHERE key='merge-done:'||i.id) THEN 'return-pending'
 WHEN t.total=t.finished THEN 'verifying'
 WHEN t.active>0 THEN 'running'
 WHEN t.reviews>0 THEN 'review'
 WHEN t.failed>0 THEN 'failed'
 WHEN t.paused>0 THEN 'paused'
 ELSE 'queued' END phase
 FROM ideas i LEFT JOIN tallies t ON t.idea_id=i.id LEFT JOIN affected a ON a.producer=i.id LEFT JOIN downstream d ON d.producer=i.id;
