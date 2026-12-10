-- 1.0.3 (SPEC-EVOLUTIVA §5, C02): assignments and review requests made before the fix to
-- add_todos (which skipped the actor) have no todo. Create one for every open issue/MR
-- assignment or review request that has no pending todo of that kind.
INSERT INTO todos (user_id, project_id, author_id, target_type, target_id, action_name, body, state, created_at, updated_at)
SELECT a.user_id, i.project_id, i.author_id, 'Issue', i.id, 'assigned', i.title, 'pending',
       strftime('%Y-%m-%dT%H:%M:%fZ', 'now'), strftime('%Y-%m-%dT%H:%M:%fZ', 'now')
FROM issue_assignees a JOIN issues i ON i.id = a.issue_id
WHERE i.state = 'opened' AND NOT EXISTS (
    SELECT 1 FROM todos t WHERE t.user_id = a.user_id AND t.target_type = 'Issue' AND t.target_id = i.id
      AND t.action_name = 'assigned' AND t.state = 'pending');

INSERT INTO todos (user_id, project_id, author_id, target_type, target_id, action_name, body, state, created_at, updated_at)
SELECT a.user_id, m.project_id, m.author_id, 'MergeRequest', m.id, 'assigned', m.title, 'pending',
       strftime('%Y-%m-%dT%H:%M:%fZ', 'now'), strftime('%Y-%m-%dT%H:%M:%fZ', 'now')
FROM mr_assignees a JOIN merge_requests m ON m.id = a.merge_request_id
WHERE m.state = 'opened' AND NOT EXISTS (
    SELECT 1 FROM todos t WHERE t.user_id = a.user_id AND t.target_type = 'MergeRequest' AND t.target_id = m.id
      AND t.action_name = 'assigned' AND t.state = 'pending');

INSERT INTO todos (user_id, project_id, author_id, target_type, target_id, action_name, body, state, created_at, updated_at)
SELECT r.user_id, m.project_id, m.author_id, 'MergeRequest', m.id, 'review_requested', m.title, 'pending',
       strftime('%Y-%m-%dT%H:%M:%fZ', 'now'), strftime('%Y-%m-%dT%H:%M:%fZ', 'now')
FROM mr_reviewers r JOIN merge_requests m ON m.id = r.merge_request_id
WHERE m.state = 'opened' AND NOT EXISTS (
    SELECT 1 FROM todos t WHERE t.user_id = r.user_id AND t.target_type = 'MergeRequest' AND t.target_id = m.id
      AND t.action_name = 'review_requested' AND t.state = 'pending');
