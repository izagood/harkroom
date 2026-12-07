-- 기대: R1 — do 블록은 바로 돈다.
do $$
begin
  delete from inbox where account_id is null;
end
$$;
