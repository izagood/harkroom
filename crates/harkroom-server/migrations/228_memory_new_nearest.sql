-- 「적어 놓고 같은 걸 또 적음」 지표의 검수 표 — 새 기억(새 slug)이 조각으로 처음 임베딩될 때 같은 계정의 기존 기억 중 가장
-- 가까운 것과 그 코사인 유사도를 한 줄 남긴다. `loops::memory_embed` 가 임베딩 직후 채운다(쓰기 경로 `memory.set` 은 모른다).
--
-- - 같은 값은 `harkroom_new_memory_nearest_similarity` 히스토그램에도 간다. 히스토그램은 분포, 이 표는 사람이 예시를 열어
--   「정말 같은 걸 또 적었나」를 검수하는 자리다. 기준값(X)은 두지 않는다 — 분포를 보고 나중에 고른다.
-- - 본문·벡터 사본을 두지 않는다. slug 와 유사도뿐이다. 새 기억이 지워지면 줄도 지운다(cascade). 가장 가까운 기억은 나중에
--   지워질 수 있어 이름만 남는다(외래 키 없음).
-- - 유사도가 없으면(견줄 기존 기억이 없음) `nearest_slug`·`similarity` 가 비어 있다.
-- - 보존: 루프가 180일 지난 줄을 지운다.
--
-- 쓰기 역할 GRANT(없으면 루프는 히스토그램만 남기고 이 표는 건너뛴다 — 임베딩은 그대로 돈다):
--   grant insert, delete on memory_new_nearest to <쓰기 역할>;
--   grant usage on sequence memory_new_nearest_id_seq to <쓰기 역할>;
create table if not exists memory_new_nearest (
  id bigserial primary key,
  account_id uuid not null,
  slug text not null,
  nearest_slug text,
  similarity real,
  model text not null,
  created_at timestamptz not null default now(),
  foreign key (account_id, slug) references agent_memory (account_id, slug)
    on update cascade on delete cascade,
  check ((nearest_slug is null) = (similarity is null))
);
create index if not exists memory_new_nearest_account_idx on memory_new_nearest (account_id, created_at desc);
create index if not exists memory_new_nearest_created_idx on memory_new_nearest (created_at);
