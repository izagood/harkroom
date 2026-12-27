-- 사람과 에이전트의 관계를 한 곳에서 답하는 함수 둘. 지금 판정은 그대로다 — 이 함수를 읽는 판정은 아직 없고,
-- 호출 게이트 옆에서 답을 견줘 세기만 한다(`core/relation_shadow.rs`).
--
-- ## agent_use_relation(에이전트, 시킨 계정, 부른 채널) → 늘 한 줄
--   relation  `owner` 소유자 · `delegate` 소유자의 대리 호출자(073·083) · `allowed` 허용받음 · `none` 없음
--   stage     1~3. `none` 이면 0, 소유자·대리면 3
--   items     켠 항목. 열쇠 넷이 늘 있는 객체 — `{"secrets":[…],"apis":[…],"memory":bool,"mcp":[…]}`(배열은 정렬).
--             소유자·대리는 null 이다: 허용 줄로 항목을 가르지 않는다는 뜻이고, 관계는 `relation` 으로만 읽는다
--   grant_id  답을 정한 허용 줄(268 `agent_use_grant`). 만료로 `none` 이 됐을 때도 그 줄을 준다
--   reason    `owner` · `delegate` · `person` · `group` · `channel_members` · `anyone` · `legacy_scope`(옛 범위) ·
--             `expired` · `no_row` · `agent_off` · `caller_off`. 화면과 견주기에 쓰는 까닭이고 판정은 relation·stage 다
--
-- 순서:
-- 1. 에이전트와 시킨 계정이 둘 다 살아 있어야 한다(지움·끔이 아님). 아니면 `none`.
-- 2. 소유자(사람)면 `owner`. 소유자가 비면 아무도 소유자가 아니다.
-- 3. 대리 호출자면 `delegate` — 조건은 지금 게이트(`invoke_gate.rs` 의 `is_eligible_delegate`)와 같다.
-- 4. 허용 줄은 사람에게만 맞는다.
--    - 후보: 거두지 않았고, 대상이 그 사람에게 맞고, 채널 한정이 없거나 부른 채널인 줄. **만료된 줄도 후보다.**
--      묶음은 지금 든 사람, 채널 멤버는 부른 채널(DM 제외)의 멤버.
--    - 대상마다 대표 줄 하나: 부른 채널에 한정된 줄이 전체 줄보다 먼저다.
--    - 사람 줄의 대표가 있으면 그것이 답이다. 없으면 나머지 대표 가운데 단계가 가장 높은 줄. 같으면 채널 한정, 최신, id 순.
--    - 만료된 줄의 값은 「없음」이다. 만료는 대표를 고른 뒤에 본다.
-- 5. 후보가 하나도 없을 때만 옛 범위(`invoke_scope`·`agent_invoker`)를 1단계·항목 없음으로 읽는다. 옛 게이트처럼 계정 종류를 가리지 않는다.
--
-- ## agent_use_items(에이전트, 항목) → 항목
-- 적힌 항목(허용 줄, 임대의 `use_items`)을 쓸 때마다 이것을 지난다. 열쇠 넷과 꼴이 어긋나거나 null 이면 항목 없음이고, 맞으면
-- 에이전트가 **지금** 가진 것과의 교집합이다. 채널·기기 한정과 호출 한도는 비밀·API 를 쓰는 자리가 따로 본다.
--
-- 둘 다 부른 역할의 권한으로 읽는다(SECURITY INVOKER) — 역할이 못 읽는 것을 대신 읽어 주지 않는다.
-- GRANT(쓰기 역할): `select` 가 `account`·`agent_config`·`agent_use_grant`·`agent_invoker`·`agent_owner_delegate`·`handle_group_member`·
--   `channel`·`channel_member`·`secret_grant`·`account_grant`·`agent_mcp_server` 에 있어야 한다. 모자라면 견주기만 꺼진다
--   (기동 로그 `relation shadow off`).
-- 되돌리기: drop function agent_use_relation(uuid, uuid, uuid); drop function agent_use_items(uuid, jsonb);
create function agent_use_items(p_agent uuid, p_items jsonb)
returns jsonb
language plpgsql
stable
set search_path = pg_catalog, public
as $$
declare
  v_none constant jsonb := '{"secrets":[],"apis":[],"memory":false,"mcp":[]}';
begin
  if p_items is null or jsonb_typeof(p_items) <> 'object' then
    return v_none;
  end if;
  if (select count(*) from jsonb_object_keys(p_items)) <> 4
     or not p_items ?& array['secrets', 'apis', 'memory', 'mcp']
     or jsonb_typeof(p_items->'secrets') <> 'array'
     or jsonb_typeof(p_items->'apis') <> 'array'
     or jsonb_typeof(p_items->'mcp') <> 'array'
     or jsonb_typeof(p_items->'memory') <> 'boolean' then
    return v_none;
  end if;
  if exists (select 1
               from jsonb_array_elements((p_items->'secrets') || (p_items->'apis') || (p_items->'mcp')) e
              where jsonb_typeof(e) <> 'string') then
    return v_none;
  end if;
  return jsonb_build_object(
    'secrets', (select coalesce(jsonb_agg(x.id order by x.id), '[]'::jsonb)
                  from (select distinct g.secret_id::text as id from public.secret_grant g
                         where g.agent_id = p_agent and g.suspended_at is null
                           and p_items->'secrets' ? g.secret_id::text) x),
    'apis', (select coalesce(jsonb_agg(x.id order by x.id), '[]'::jsonb)
               from (select distinct substr(g.scope, length('connector:') + 1) as id from public.account_grant g
                      where g.account_id = p_agent and g.capability = 'api.call' and g.suspended_at is null
                        and (g.expires_at is null or g.expires_at > now())
                        and left(g.scope, length('connector:')) = 'connector:'
                        and p_items->'apis' ? substr(g.scope, length('connector:') + 1)) x),
    'memory', p_items->'memory',
    'mcp', (select coalesce(jsonb_agg(m.name order by m.name), '[]'::jsonb)
              from public.agent_mcp_server m
             where m.agent_id = p_agent and p_items->'mcp' ? m.name)
  );
end;
$$;

create function agent_use_relation(p_agent uuid, p_caller uuid, p_channel uuid)
returns table (relation text, stage smallint, items jsonb, grant_id uuid, reason text)
language plpgsql
stable
set search_path = pg_catalog, public
as $$
declare
  v_none constant jsonb := '{"secrets":[],"apis":[],"memory":false,"mcp":[]}';
  v_kind text;
  v_owner uuid;
  v_scope text;
  v_trust boolean;
  v_member boolean;
  v_row record;
begin
  perform 1 from public.account a
    where a.id = p_agent and a.kind = 'agent' and a.deleted_at is null and a.disabled_at is null;
  if not found then
    return query select 'none'::text, 0::smallint, v_none, null::uuid, 'agent_off'::text;
    return;
  end if;
  select a.kind into v_kind from public.account a
    where a.id = p_caller and a.deleted_at is null and a.disabled_at is null;
  if not found then
    return query select 'none'::text, 0::smallint, v_none, null::uuid, 'caller_off'::text;
    return;
  end if;
  -- 설정 행이 없는 에이전트의 범위는 지금 게이트처럼 `community` 다.
  select c.owner_account_id, c.invoke_scope, c.trust_siblings into v_owner, v_scope, v_trust
    from public.agent_config c where c.account_id = p_agent;
  v_scope := coalesce(v_scope, 'community');

  if v_kind = 'human' and v_owner = p_caller then
    return query select 'owner'::text, 3::smallint, null::jsonb, null::uuid, 'owner'::text;
    return;
  end if;
  if v_kind = 'agent' and v_scope = 'owner' and v_owner is not null and p_caller <> p_agent
     and exists (select 1 from public.agent_config d
                  where d.account_id = p_caller and d.invoke_scope = 'owner' and d.owner_account_id = v_owner)
     and (coalesce(v_trust, false)
          or exists (select 1 from public.agent_owner_delegate l
                      where l.agent_id = p_agent and l.delegate_id = p_caller)) then
    return query select 'delegate'::text, 3::smallint, null::jsonb, null::uuid, 'delegate'::text;
    return;
  end if;

  v_member := p_channel is not null
    and exists (select 1 from public.channel_member m join public.channel ch on ch.id = m.channel_id
                 where m.channel_id = p_channel and m.account_id = p_caller and ch.kind <> 'dm');

  if v_kind = 'human' then
    select r.* into v_row from (
      select distinct on (g.subject_kind, g.subject_id)
             g.id, g.subject_kind, g.channel_id, g.updated_at,
             g.secret_ids, g.api_connector_ids, g.memory, g.mcp_servers,
             (g.expires_at is not null and g.expires_at <= now()) as expired,
             case when g.expires_at is not null and g.expires_at <= now() then 0::smallint else g.stage end as value
        from public.agent_use_grant g
       where g.agent_id = p_agent and g.revoked_at is null
         and (g.channel_id is null or g.channel_id = p_channel)
         and case g.subject_kind
               when 'person' then g.subject_id = p_caller
               when 'group' then exists (select 1 from public.handle_group_member hm
                                          where hm.group_id = g.subject_id and hm.account_id = p_caller)
               when 'channel_members' then v_member
               when 'anyone' then true
               else false end
       order by g.subject_kind, g.subject_id, (g.channel_id is not null) desc
    ) r
    order by (r.subject_kind = 'person') desc, r.value desc, (r.channel_id is not null) desc, r.updated_at desc, r.id
    limit 1;
    if found then
      if v_row.expired then
        return query select 'none'::text, 0::smallint, v_none, v_row.id, 'expired'::text;
      else
        return query select 'allowed'::text, v_row.value,
          public.agent_use_items(p_agent, jsonb_build_object(
            'secrets', to_jsonb(v_row.secret_ids), 'apis', to_jsonb(v_row.api_connector_ids),
            'memory', v_row.memory, 'mcp', to_jsonb(v_row.mcp_servers))),
          v_row.id, v_row.subject_kind;
      end if;
      return;
    end if;
  end if;

  if v_scope = 'community'
     or (v_scope = 'channel' and v_member)
     or (v_scope = 'list' and exists (select 1 from public.agent_invoker i
                                       where i.agent_id = p_agent and i.account_id = p_caller)) then
    return query select 'allowed'::text, 1::smallint, v_none, null::uuid, 'legacy_scope'::text;
    return;
  end if;
  return query select 'none'::text, 0::smallint, v_none, null::uuid, 'no_row'::text;
end;
$$;
