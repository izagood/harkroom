import 'package:flutter_test/flutter_test.dart';
import 'package:harkroom/api/models.dart';
import 'package:harkroom/i18n/i18n.dart';
import 'package:harkroom/i18n/system_text.dart';
import 'package:harkroom/screens/system_line.dart';

/// P5(s49) — 서버 P2(`cred_route.rs`)의 자격 길 줄(↪ 선호 빗나감 · ↩ 선호로 돌아옴 · ⤵ 단계 넘어감 · ⤴ 첫 단계로 돌아옴).
/// 데스크톱 `credRouteLine.test.tsx` 와 같은 판정이다. 서버는 인자로 agentId 만 싣고 재료는 meta.credRoute 에 싣는다.
const _id = '0f3c1b2a-1111-4222-8333-944455556666';
const _keys = {'pref_miss': 'prefMiss', 'pref_back': 'prefBack', 'tier_down': 'tierDown', 'tier_up': 'tierUp', 'turn_miss': 'turnMiss', 'kind_miss': 'kindMiss'};

MessageRow _line(String route, Map<String, Object?> detail, {String? key, String kind = 'system'}) => MessageRow.fromJson({
      'id': 'm1',
      'seq': 1,
      'channelId': 'c1',
      'authorId': _id,
      'body': 'server body',
      'kind': kind,
      'meta': {
        'accountId': _id,
        'credRoute': {'kind': 'cred.route', 'route': route, 'agentId': _id, ...detail},
        'i18n': {
          'key': key ?? 'system.credRoute.${_keys[route]}',
          'args': {'agentId': _id},
        },
      },
    });

MessageRow _miss() => _line('pref_miss', {
      'miss': 'not_here',
      'pref': {'name': null, 'harness': 'codex'},
      'to': {'name': 'pool 812c7b', 'kind': 'pool', 'harness': 'claude-code'},
    });
MessageRow _back() => _line('pref_back', {
      'to': {'name': 'Mac codex', 'kind': 'pool', 'harness': 'codex'},
    });
MessageRow _down() => _line('tier_down', {
      'fromTier': 1,
      'toTier': 2,
      'reason': 'quota',
      'to': {'name': 'Local login', 'kind': 'local'},
    });
MessageRow _up() => _line('tier_up', {
      'toTier': 1,
      'to': {'name': 'pool 812c7b', 'kind': 'pool'},
    });

void main() {
  final accounts = {
    _id: const AccountView(id: _id, handle: 'qa-cc-sub', displayName: 'QA', isAgent: true, isDisabled: false, avatarAttachmentId: null),
  };
  final ko = stringsFor('ko');
  final en = stringsFor('en');

  test('네 갈래를 앱 언어로 적는다', () {
    expect(systemText(_miss(), accounts, ko), 'qa-cc-sub: 선호(고른 모델) 대신 「pool 812c7b」(으)로 돎 — 까닭: 이 기기에서 쓸 수 없음');
    expect(systemText(_back(), accounts, ko), 'qa-cc-sub: 선호한 「Mac codex」(으)로 돌아옴');
    expect(systemText(_down(), accounts, ko), 'qa-cc-sub: 1단계 대신 2단계 · 「Local login」(으)로 돎 — 까닭: 1단계에 지금 쓸 수 있는 연결이 없음(사용 한도 소진·로그인 끊김)');
    expect(systemText(_up(), accounts, ko), 'qa-cc-sub: 다시 1단계 · 「pool 812c7b」(으)로 돎');
    expect(systemText(_down(), accounts, en), 'qa-cc-sub: runs on Tier 2 · “Local login” instead of Tier 1 — no Tier 1 connection is available right now (out of quota or logged out)');
  });

  test('모델이 안 맞아 비켜 간 까닭에 모델 이름을 적는다', () {
    MessageRow down(Object? model) => _line('tier_down', {
          'fromTier': 1,
          'toTier': 2,
          'reason': 'model',
          'model': model,
          'to': {'name': 'team key', 'kind': 'key'},
        });
    expect(systemText(down('glm-4.6'), accounts, ko), 'qa-cc-sub: 1단계 대신 2단계 · 「team key」(으)로 돎 — 까닭: 1단계에 지금 glm-4.6 모델로 돌 수 있는 연결이 없음');
    expect(systemText(down('glm-4.6'), accounts, en), 'qa-cc-sub: runs on Tier 2 · “team key” instead of Tier 1 — no Tier 1 connection can run the model glm-4.6 right now');
    expect(systemText(down(7), accounts, ko), isNull);
    expect(systemText(down(null), accounts, ko), 'qa-cc-sub: 1단계 대신 2단계 · 「team key」(으)로 돎 — 까닭: 1단계에 지금 쓸 수 있는 연결이 없음(모델을 고르지 않은 연결이 있음)');
    expect(credRouteBody(_down(), '⤵ bot: x'), 'bot: x');
  });

  test('모델 서버에 닿지 못해 넘어간 까닭을 적는다', () {
    final m = _line('tier_down', {
      'fromTier': 1,
      'toTier': 2,
      'reason': 'unreachable',
      'to': {'name': 'Local login', 'kind': 'local'},
    });
    expect(systemText(m, accounts, ko), 'qa-cc-sub: 1단계 대신 2단계 · 「Local login」(으)로 돎 — 까닭: 1단계에 지금 쓸 수 있는 연결이 없음(모델 서버에 닿지 못함)');
    expect(systemText(m, accounts, en), 'qa-cc-sub: runs on Tier 2 · “Local login” instead of Tier 1 — no Tier 1 connection is available right now (couldn\'t reach the model server)');
  });

  test('연결은 그대로고 하네스만 바뀌면 같은 이름을 두 번 적지 않는다', () {
    final m = _line('pref_miss', {
      'miss': 'no_harness',
      'pref': {'name': 'team key', 'harness': 'codex'},
      'to': {'name': 'team key', 'kind': 'pool', 'harness': 'claude-code'},
    });
    expect(systemText(m, accounts, ko), 'qa-cc-sub: 선호(고른 모델) 대신 「team key」(으)로 돎 — 까닭: 선호한 AI 도구를 쓸 수 없음');
  });

  test('재료가 틀리면 번역하지 않는다(본문으로 물러남)', () {
    final bad = [
      _line('pref_miss', {'miss': 'weird', 'pref': {'harness': 'codex'}, 'to': {'name': 'p', 'kind': 'pool', 'harness': 'claude-code'}}),
      _line('pref_miss', {'miss': 'busy', 'pref': {'name': null, 'harness': null}, 'to': {'name': 'p', 'kind': 'pool', 'harness': 'claude-code'}}),
      _line('pref_back', {'to': {'kind': 'pool'}}),
      _line('tier_down', {'fromTier': '1', 'toTier': 2, 'reason': 'quota', 'to': {'name': 'p', 'kind': 'pool'}}),
      _line('tier_down', {'fromTier': 1, 'toTier': 2, 'reason': 'other', 'to': {'name': 'p', 'kind': 'pool'}}),
      _line('tier_up', {'toTier': 1, 'to': {'name': 'x' * 201, 'kind': 'pool'}}),
      _line('tier_up', {'toTier': 1}),
      _line('tier_up', {'toTier': 1, 'to': {'name': 'p', 'kind': 'pool'}}, key: 'system.credRoute.tierDown'),
    ];
    for (final m in bad) {
      expect(systemText(m, accounts, ko), isNull);
    }
  });

  test('기록 줄 · 갈래 아이콘 · ⤵만 경고색', () {
    final all = [_miss(), _back(), _down(), _up()];
    expect(all.map(systemLineShape).toSet(), {SystemLineShape.record});
    expect(all.map(systemRecordIcon).toList(), ['↪', '↩', '⤵', '⤴']);
    expect(all.map(systemRecordTone).toList(), [null, null, SystemRecordTone.tier, null]);
  });

  test('턴에 지정한 연결·선호 종류를 넘긴 줄을 앱 언어로 적는다', () {
    MessageRow turn(Map<String, Object?> d) => _line('turn_miss', {'miss': 'limited', 'from': {'name': 'team key'}, 'to': {'name': 'main', 'kind': 'pool'}, ...d});
    MessageRow kind(Map<String, Object?> d) => _line('kind_miss', {'miss': 'not_listed', 'prefKind': 'api_key', 'to': {'name': 'main', 'kind': 'pool'}, ...d});
    expect(systemText(turn({}), accounts, ko), 'qa-cc-sub: 이번 턴에 고른 「team key」 대신 「main」(으)로 돎 — 까닭: 한도·로그인·모델 서버 연결 중 하나가 막힘');
    expect(systemText(turn({'from': {'name': null}, 'miss': 'not_listed'}), accounts, ko), 'qa-cc-sub: 이번 턴에 고른 연결(지워짐) 대신 「main」(으)로 돎 — 까닭: 허용된 연결 목록에 없음');
    expect(systemText(turn({'miss': 'model', 'model': 'glm-4.6'}), accounts, en), "qa-cc-sub: runs on “main” instead of “team key” chosen for this turn — because it can't use the model glm-4.6");
    expect(systemText(kind({}), accounts, ko), 'qa-cc-sub: 선호하는 API 키 대신 「main」(으)로 돎 — 까닭: 허용된 API 키 없음');
    expect(systemRecordIcon(turn({})), '↪');
    expect(systemRecordIcon(kind({})), '↪');
    expect(systemRecordTone(kind({})), isNull);
    for (final m in [turn({'miss': 'other'}), turn({'from': null}), kind({'prefKind': 'key'})]) {
      expect(systemText(m, accounts, ko), isNull);
    }
  });

  test('구독과 API 키 사이를 넘었으면 까닭 뒤에 적는다', () {
    MessageRow turn(Map<String, Object?> d) => _line('turn_miss', {'miss': 'limited', 'from': {'name': 'team key'}, 'to': {'name': 'main', 'kind': 'pool'}, ...d});
    MessageRow kind(String prefKind, Map<String, Object?> d) => _line('kind_miss', {'miss': 'limited', 'prefKind': prefKind, 'to': {'name': 'main', 'kind': 'pool'}, ...d});
    const toKey = {'crossed': {'from': 'subscription', 'to': 'api_key'}};
    const toSub = {'crossed': {'from': 'api_key', 'to': 'subscription'}};
    const why = '까닭: 한도·로그인·모델 서버 연결 중 하나가 막힘';
    final plain = [turn({}), kind('subscription', {}), kind('api_key', {})];
    final crossed = [turn(toKey), kind('subscription', toKey), kind('api_key', toSub)];
    for (final t in [ko, en]) {
      final key = t == ko ? ' · 구독에서 API 키로 넘어감' : ' · moved from a subscription to an API key';
      final sub = t == ko ? ' · API 키에서 구독으로 넘어감' : ' · moved from an API key to a subscription';
      final tails = [key, key, sub];
      for (var i = 0; i < plain.length; i++) {
        final base = systemText(plain[i], accounts, t)!;
        expect(base, isNot(anyOf(contains(key), contains(sub))));
        expect(systemText(crossed[i], accounts, t), '$base${tails[i]}');
      }
      expect(systemText(turn(toSub), accounts, t), '${systemText(turn({}), accounts, t)}$sub');
    }
    // 칸이 없으면 까닭에서 끝난다.
    for (final m in plain) {
      expect(systemText(m, accounts, ko), endsWith(why));
    }
    // 재료가 틀리면 본문으로 물러난다(데스크톱과 같다).
    for (final bad in [null, {'from': 'pool', 'to': 'key'}, {'from': 'api_key', 'to': 'api_key'}]) {
      expect(systemText(turn({'crossed': bad}), accounts, ko), isNull);
      expect(systemText(kind('api_key', {'crossed': bad}), accounts, ko), isNull);
    }
  });

  test('「꼭 이 연결로」 때문에 시작하지 않은 턴은 한 줄로, 재료가 틀리면 실패 카드로', () {
    MessageRow stop(Object? pick) => MessageRow.fromJson({
          'id': 'm2', 'seq': 2, 'channelId': 'c1', 'authorId': _id, 'body': 'server body', 'kind': 'user',
          'meta': {'kind': 'failure', 'failure': {'retryable': true, 'turnPick': pick}},
        });
    expect(turnPickStopText(stop({'name': 'team key', 'miss': 'not_here'}), accounts, ko),
        'qa-cc-sub: 이번 턴을 시작하지 않음 — 꼭 「team key」(으)로만 돌기로 했는데 쓸 수 없음. 까닭: 지금 켜진 기기에서 쓸 수 없음. 다시 부르면 평소 순서대로 돎');
    expect(turnPickStopText(stop({'name': null, 'miss': null}), accounts, ko), contains('까닭: 그 연결을 제때 받지 못함'));
    // 표시가 없던 지정이면 「꼭」 정했다고 적지 않는다.
    final named = stop({'name': 'team key', 'miss': 'not_here', 'required': false});
    final gone = stop({'name': null, 'miss': null, 'required': false});
    expect(turnPickStopText(named, accounts, ko),
        'qa-cc-sub: 이번 턴을 시작하지 않음 — 이 턴에 고른 「team key」 연결을 쓸 수 없음. 까닭: 지금 켜진 기기에서 쓸 수 없음. 다시 부르면 평소 순서대로 돎');
    expect(turnPickStopText(gone, accounts, ko),
        'qa-cc-sub: 이번 턴을 시작하지 않음 — 이 턴에 고른 연결을 쓸 수 없음. 까닭: 그 연결을 제때 받지 못함. 다시 부르면 평소 순서대로 돎');
    for (final m in [named, gone]) {
      expect(turnPickStopText(m, accounts, en), allOf(contains('the connection chosen for it'), isNot(contains('had to run'))));
    }
    expect(turnPickStopText(stop({'name': 'team key', 'miss': null, 'required': true}), accounts, ko), contains('꼭 「team key」'));
    for (final bad in [
      null,
      {'name': 'team key', 'miss': 'later'},
      {'name': 3, 'miss': null},
      {'name': 'team key', 'miss': null, 'required': 'no'},
    ]) {
      expect(turnPickStopText(stop(bad), accounts, ko), isNull);
    }
  });
}
