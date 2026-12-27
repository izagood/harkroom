-- 기대: R1(큰 표 update) — 문자열 안의 낱말은 세지 않는다.
update message set meta = meta || '{"x": 1}'::jsonb where meta->>'kind' = 'failure';
select 'update message set x' as not_a_statement;
