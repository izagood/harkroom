-- 외부 실행 에이전트의 설정·토큰·채널 허용. 아직 쓰는 코드가 없다.

-- 봇마다 한 줄. 웹훅 주소와 키는 봉인해서 넣는다.
create table external_agent (
  account_id uuid primary key references account(id) on delete cascade,
  state text not null default 'off' check (state in ('off', 'on', 'paused')),
  paused_reason text check (paused_reason in ('key_rejected', 'repeated_failure')),
  webhook_url_sealed text,
  webhook_key_sealed text,
  webhook_host text,                       -- 화면 표시용. 주소 전체는 다시 보여 주지 않는다
  webhook_version integer not null default 0,
  consecutive_failures integer not null default 0,
  created_by uuid references account(id) on delete set null,
  created_at timestamptz not null default now(),
  updated_at timestamptz not null default now(),
  constraint external_agent_webhook_shape check (
    (webhook_url_sealed is null) = (webhook_key_sealed is null)
    and (webhook_url_sealed is null) = (webhook_host is null)),
  constraint external_agent_on_needs_webhook check (state = 'off' or webhook_url_sealed is not null),
  constraint external_agent_paused_shape check ((state = 'paused') = (paused_reason is not null))
);

-- 봇 토큰(해시만). pat 와 섞지 않고, 만료를 비울 수 없다.
create table external_agent_token (
  id uuid primary key default gen_random_uuid(),
  agent_id uuid not null references external_agent(account_id) on delete cascade,
  token_hash text not null unique,
  created_by uuid references account(id) on delete set null,
  created_at timestamptz not null default now(),
  expires_at timestamptz not null,
  revoked_at timestamptz,
  last_used_at timestamptz,
  constraint external_agent_token_ttl check (expires_at > created_at and expires_at <= created_at + interval '90 days')
);
create index external_agent_token_agent_idx on external_agent_token (agent_id) where revoked_at is null;

-- 채널 허용 = 초대. 줄 하나가 「이 봇에게 이 채널을, 이 글 뒤부터」를 뜻한다.
create table external_agent_channel (
  id uuid primary key default gen_random_uuid(),
  agent_id uuid not null references external_agent(account_id) on delete cascade,
  channel_id uuid not null references channel(id) on delete cascade,
  from_seq bigint not null,                -- 이 값보다 큰 seq 의 글만 준다
  allowed_by uuid references account(id) on delete set null,
  allowed_at timestamptz not null default now(),
  ended_at timestamptz
);
-- 첫 판은 봇 하나에 채널 하나다. 넓힐 때 이 인덱스를 (agent_id, channel_id) 로 바꾼다.
create unique index external_agent_channel_one on external_agent_channel (agent_id) where ended_at is null;
create index external_agent_channel_channel_idx on external_agent_channel (channel_id) where ended_at is null;

-- 일반 「멤버 추가」로는 못 넣는다. 허용 줄이 먼저 있어야 한다.
-- 정의자 권한으로 둔다 — 보통 멤버를 넣는 역할에 허용 표의 읽기 권한이 없어도 그 쓰기가 실패하지 않아야 한다.
create function external_member_needs_allow() returns trigger
language plpgsql security definer set search_path = pg_catalog, public, pg_temp as $$
begin
  if public.is_external_agent(new.account_id) and not exists (
       select 1 from public.external_agent_channel x
        where x.agent_id = new.account_id and x.channel_id = new.channel_id and x.ended_at is null) then
    raise exception 'external_agent_channel_not_allowed' using errcode = '23514';
  end if;
  return new;
end;
$$;
create trigger external_member_needs_allow before insert or update on channel_member
  for each row execute function external_member_needs_allow();
-- 어떤 길로 빠지든 허용이 끝난다. 다시 들어오면 새 줄, 새 from_seq 다.
create function external_member_left() returns trigger
language plpgsql security definer set search_path = pg_catalog, public, pg_temp as $$
begin
  update public.external_agent_channel set ended_at = now()
   where agent_id = old.account_id and channel_id = old.channel_id and ended_at is null;
  return null;
end;
$$;
create trigger external_member_left after delete on channel_member
  for each row execute function external_member_left();
