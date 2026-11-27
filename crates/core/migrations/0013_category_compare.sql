-- "Compare with AI" replaces the category plan: a plan still waiting for a decision is set aside.
UPDATE ai_suggestions SET status = 'rejected', decided_at = CAST(strftime('%s', 'now') AS INTEGER)
WHERE kind = 'category_plan' AND status = 'suggested';
