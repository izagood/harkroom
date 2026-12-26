import { useId, useRef, useState, type InputHTMLAttributes, type RefObject } from 'react';
import { PASSWORD_MAX_LENGTH, PASSWORD_MIN_LENGTH } from '@harkroom/shared';
import { ApiClient, ApiError } from '../lib/api';
import { signInErrorText } from '../lib/errorText';
import { serverAddressReason } from '../lib/serverAddress';
import { useT } from '../i18n/useT';
import type { MessageKey } from '../i18n';

type FieldId = 'baseUrl' | 'invite' | 'loginId' | 'handle' | 'displayName' | 'password';
type Values = Record<FieldId, string>;
/** 칸 하나의 까닭 — 사전 키와 끼울 값. */
type Reason = { key: MessageKey; params?: Record<string, string> };

/** 화면 순서 — 틀린 칸이 여럿이면 맨 위 칸으로 포커스를 옮긴다. */
const ORDER: FieldId[] = ['baseUrl', 'invite', 'loginId', 'handle', 'displayName', 'password'];
const NAME_MIN = 2;
const NAME_MAX = 32;
const DISPLAY_NAME_MAX = 64;

function lengthReason(value: string, min: number, max: number): Reason | null {
  if (value.length < min) return { key: 'connect.join.tooShort', params: { min: String(min), count: String(value.length) } };
  if (value.length > max) return { key: 'connect.join.tooLong', params: { max: String(max), count: String(value.length) } };
  return null;
}

/** 서버 `auth_signup.rs` 의 `parse_credentials` 와 같은 조건. 서버는 어느 칸이 틀렸는지 말하지 않으므로 보내기 전에 여기서 가른다. */
export function joinFieldReason(id: FieldId, value: string): Reason | null {
  switch (id) {
    case 'baseUrl':
      switch (serverAddressReason(value)) {
        case 'empty': return { key: 'connect.join.baseUrl.empty' };
        case 'scheme': return { key: 'connect.address.scheme' };
        default: return null;
      }
    case 'invite':
      return value.trim() ? null : { key: 'connect.join.invite.empty' };
    case 'loginId':
      if (!value) return { key: 'connect.join.loginId.empty' };
      if (!/^[A-Za-z0-9_-]+$/.test(value)) return { key: 'connect.join.loginId.chars' };
      return lengthReason(value, NAME_MIN, NAME_MAX);
    case 'handle':
      if (!value) return { key: 'connect.join.handle.empty' };
      if (!/^[a-z0-9_-]+$/.test(value)) return { key: 'connect.join.handle.chars' };
      if (value.startsWith('deleted-')) return { key: 'connect.join.handle.reserved' };
      return lengthReason(value, NAME_MIN, NAME_MAX);
    case 'displayName':
      return lengthReason(value, 0, DISPLAY_NAME_MAX);
    case 'password':
      if (!value) return { key: 'connect.join.password.empty' };
      return lengthReason(value, PASSWORD_MIN_LENGTH, PASSWORD_MAX_LENGTH);
  }
}

/** 서버가 어느 칸 때문인지 code 로 말해 주는 거절. */
const REJECTED: Record<string, [FieldId, MessageKey]> = {
  invalid_invite: ['invite', 'connect.join.invite.rejected'],
  login_id_taken: ['loginId', 'connect.join.loginId.taken'],
  handle_taken: ['handle', 'connect.join.handle.taken'],
};

/** 까닭은 색에 기대지 않는다 — ✗ 와 글, 굵어진 테두리가 함께 선다. */
function Problem({ children }: { children: React.ReactNode }) {
  return (
    <span className="flex items-start gap-1.5 break-keep font-semibold text-accent-text">
      <span aria-hidden="true" className="mt-px flex h-4 w-4 shrink-0 items-center justify-center rounded bg-accent text-meta font-bold leading-none text-fg-on-strong">✗</span>
      <span className="min-w-0">{children}</span>
    </span>
  );
}

function JoinField({ label, optional = false, hint, problem, inputRef, ...input }: {
  label: string; optional?: boolean; hint?: string; problem: string | null; inputRef: RefObject<HTMLInputElement | null>;
} & InputHTMLAttributes<HTMLInputElement>) {
  const t = useT();
  const id = useId();
  return (
    <div>
      <div className="mb-1 flex items-center gap-1.5">
        <label htmlFor={id} className="text-meta font-medium">{label}</label>
        {/* 라벨 밖이다 — 안에 두면 칸의 이름이 「로그인 ID 필수」가 된다. 필수는 `aria-required` 가 말한다. */}
        <span aria-hidden="true" className={`rounded border border-border-strong px-1 text-meta ${optional ? 'border-dashed text-fg-muted' : 'text-fg'}`}>
          {t(optional ? 'connect.join.optional' : 'connect.join.required')}
        </span>
      </div>
      <input
        {...input}
        id={id}
        ref={inputRef}
        aria-required={!optional}
        aria-invalid={problem !== null}
        aria-describedby={`${id}-problem${hint ? ` ${id}-hint` : ''}`}
        className={`join-field w-full rounded-row border bg-field px-3 py-2 text-fg placeholder-fg-subtle read-only:bg-surface-sunken read-only:text-fg-muted ${problem ? 'border-accent ring-1 ring-inset ring-accent' : 'border-border'}`}
      />
      <div id={`${id}-problem`} role="alert" className={problem ? 'mt-1' : undefined}>{problem && <Problem>{problem}</Problem>}</div>
      {hint && <p id={`${id}-hint`} className="mt-1 break-keep text-meta text-fg-muted">{hint}</p>}
    </div>
  );
}

/**
 * 초대 코드로 커뮤니티에 들어가는 창. 칸마다 필수·선택과 조건을 보이고, 맞지 않으면 그 칸 아래에 까닭을 적는다.
 * 까닭은 [들어가기]를 누른 뒤부터 보인다 — 채우는 중인 칸을 틀렸다고 하지 않는다. 그 뒤로는 고치는 대로 바뀐다.
 */
export function JoinWithInviteForm({ initialBaseUrl, initialLoginId, onSignedIn, onBack, onCancel }: {
  initialBaseUrl: string;
  initialLoginId: string;
  /** 계정을 만들고 로그인까지 된 뒤. 토큰을 싣고 어디로 올려 보낼지는 부른 쪽이 정한다. */
  onSignedIn(api: ApiClient, token: string, loginId: string): Promise<void>;
  onBack(): void;
  onCancel?: () => void;
}) {
  const t = useT();
  const [values, setValues] = useState<Values>({
    baseUrl: initialBaseUrl, invite: '', loginId: initialLoginId, handle: '', displayName: '', password: '',
  });
  const [checked, setChecked] = useState(false);
  /** 서버가 거절한 칸. 그 칸을 고치면 지운다. 주소를 고치면 모두 지운다 — 다른 서버의 판정이라 새 주소에는 맞지 않는다. */
  const [rejected, setRejected] = useState<Partial<Record<FieldId, MessageKey>>>({});
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  /** 계정은 만들어졌는데 이어지는 로그인이 끊겼을 때, 다시 누르면 가입을 건너뛴다 — 안 그러면 방금 쓴 초대가 거절된다. */
  const joined = useRef<string | null>(null);
  const refs: Record<FieldId, RefObject<HTMLInputElement | null>> = {
    baseUrl: useRef(null), invite: useRef(null), loginId: useRef(null),
    handle: useRef(null), displayName: useRef(null), password: useRef(null),
  };

  const problemOf = (id: FieldId): string | null => {
    const server = rejected[id];
    if (server) return t(server);
    const reason = checked ? joinFieldReason(id, values[id]) : null;
    return reason && t(reason.key, reason.params);
  };
  const problemCount = ORDER.filter((id) => problemOf(id) !== null).length;

  const bind = (id: FieldId) => ({
    value: values[id],
    problem: problemOf(id),
    inputRef: refs[id],
    // 보낸 값과 화면의 값이 갈라지지 않게 답이 올 때까지 잠근다. `disabled` 는 포커스를 잃어 쓰지 않는다.
    readOnly: busy,
    onChange: (e: React.ChangeEvent<HTMLInputElement>) => {
      setValues((v) => ({ ...v, [id]: e.target.value }));
      setRejected((r) => (id === 'baseUrl' ? {} : { ...r, [id]: undefined }));
      setError(null);
    },
  });

  const submit = async () => {
    if (busy) return;
    setChecked(true);
    setError(null);
    const first = ORDER.find((id) => rejected[id] || joinFieldReason(id, values[id]));
    if (first) { refs[first].current?.focus(); return; }
    setBusy(true);
    let created = false;
    try {
      const { loginId, handle, password } = values;
      const api = new ApiClient(values.baseUrl.trim());
      const account = `${api.baseUrl} ${loginId}`;
      if (joined.current !== account) {
        await api.register(loginId, handle, values.displayName.trim() || handle, password, values.invite.trim());
        joined.current = account;
      }
      created = true;
      const { token } = await api.login(loginId, password);
      await onSignedIn(api, token, loginId);
    } catch (err) {
      const field = err instanceof ApiError && Object.hasOwn(REJECTED, err.code) ? REJECTED[err.code] : undefined;
      if (field) {
        setRejected({ [field[0]]: field[1] });
        refs[field[0]].current?.focus();
      } else {
        const text = signInErrorText(err, t);
        setError(created ? t('connect.join.createdNoSignIn', { reason: /[.!?…]$/.test(text) ? text : `${text}.` }) : text);
      }
    } finally {
      setBusy(false);
    }
  };

  return (
    <form
      noValidate
      data-testid="join-form"
      className="m-auto w-[27.5rem] max-w-full space-y-3 rounded-card bg-surface-raised p-6 shadow-float"
      onSubmit={(e) => { e.preventDefault(); void submit(); }}
    >
      <h1 className="text-title font-semibold text-fg">{t('connect.join.title')}</h1>
      <p className="break-keep text-fg-muted">{t('connect.join.intro')}</p>
      <JoinField label={t('connect.join.baseUrl')} placeholder="https://community.example.com" {...bind('baseUrl')} />
      <JoinField label={t('connect.join.invite')} placeholder="hrki_…" hint={t('connect.join.invite.hint')}
        autoComplete="off" spellCheck={false} {...bind('invite')} />
      <JoinField label={t('connect.field.loginId')} hint={t('connect.join.loginId.hint')}
        autoComplete="username" autoCapitalize="none" spellCheck={false} {...bind('loginId')} />
      <JoinField label={t('connect.field.handle')} hint={t('connect.join.handle.hint')}
        autoComplete="off" autoCapitalize="none" spellCheck={false} {...bind('handle')} />
      <JoinField label={t('connect.field.displayName')} optional hint={t('connect.join.displayName.hint', { max: String(DISPLAY_NAME_MAX) })}
        {...bind('displayName')} />
      <JoinField label={t('connect.field.password')} type="password" autoComplete="new-password"
        hint={t('connect.join.password.hint', { min: String(PASSWORD_MIN_LENGTH), max: String(PASSWORD_MAX_LENGTH) })} {...bind('password')} />
      <button type="button" className="text-meta text-link underline" onClick={onBack}>{t('connect.alt.back')}</button>
      <div role="status">
        {error ? <Problem>{error}</Problem>
          : problemCount > 0 && <Problem>{t(problemCount === 1 ? 'connect.join.fixOne' : 'connect.join.fixMany', { count: String(problemCount) })}</Problem>}
      </div>
      <div className="flex justify-end gap-2">
        {onCancel && (
          <button type="button" className="rounded-row border border-border px-3 py-1.5 font-medium hover:bg-surface" onClick={onCancel}>
            {t('connect.cancel')}
          </button>
        )}
        <button type="submit" disabled={busy} className="rounded-row bg-accent px-4 py-1.5 font-medium text-fg-on-strong disabled:opacity-50">
          {t(busy ? 'connect.join.busy' : 'connect.submit.join')}
        </button>
      </div>
    </form>
  );
}
