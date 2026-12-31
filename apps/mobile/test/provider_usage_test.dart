import 'package:flutter_test/flutter_test.dart';
import 'package:harkroom/api/provider_usage.dart';

import 'provider_usage_fixture.dart';

/// 여러 기기의 사용량을 한 화면으로 합치는 규칙. 응답 꼴은 서버 `core/provider_usage.rs` 의 `mine` 을 따른다.
void main() {
  UsageBoard board(List<Object?> devices) =>
      buildUsageBoard(ProviderUsage.fromJson({'devices': devices}), usageNow);
  UsageRow only(List<Object?> devices) => board(devices).pools.single.rows.single;

  test('같은 계정이 여러 기기에 있으면 한 줄이고 가장 최근에 읽은 값을 쓴다', () {
    final r = only([
      device('d1', pools: [pool('main', [account('a', label: 'Team A', group: 1, weekly: 20, readAgo: 9)])]),
      device('d2', pools: [pool('main', [account('b', label: 'Team A', group: 1, weekly: 31, readAgo: 2)])]),
    ]);
    expect(r.limits.single.percent, 31);
    expect(r.sources.map((s) => s.device.id), ['d1', 'd2']);
    expect(r.onlyOn, isNull);
  });

  test('다른 연결에 있는 같은 구독은 최근 값을 나눠 쓰고, 수는 한 번만 센다', () {
    final b = board([
      device('d1', pools: [pool('work', [account('a', label: 'Team A', group: 1, weekly: 72, readAgo: 1)])]),
      device('d2', online: false, pools: [
        pool('home', [account('b', label: 'Team A', group: 1, weekly: 10, readAgo: 700)]),
      ]),
    ]);
    final home = b.pools.last.rows.single;
    expect(home.sameAs, 'work');
    expect(home.limits.single.percent, 72);
    expect(home.readers.map((s) => s.device.id), ['d1', 'd2']);
    expect(home.status, UsageStatus.available);
    expect((b.total, b.available), (1, 1));
    expect(b.offline.single.id, 'd2');
  });

  test('읽은 기기는 연결이 달라도 한 번만, 가장 최근 것으로 적는다', () {
    final b = board([
      device('d1', pools: [
        pool('work', [account('a', label: 'Team A', group: 1, weekly: 10, readAgo: 20)]),
        pool('home', [account('b', label: 'Team A', group: 1, weekly: 12, readAgo: 4)]),
      ]),
      device('d2', pools: [pool('work', [account('c', label: 'Team A', group: 1, weekly: 11, readAgo: 9)])]),
      device('d3', pools: [pool('work', [account('d', label: 'Team A', group: 1)])]),
    ]);
    for (final p in b.pools) {
      expect([for (final s in p.rows.single.readers) (s.device.id, usageNow.difference(s.account.readAt!).inMinutes)],
          [('d1', 4), ('d2', 9)]);
    }
  });

  test('비교할 값이 없으면 합치지 않는다', () {
    final b = board([
      device('d1', pools: [pool('main', [account('a', label: 'Team A', weekly: 1)])]),
      device('d2', pools: [pool('main', [account('a', label: 'Team A', weekly: 2)])]),
    ]);
    expect(b.pools.single.rows, hasLength(2));
    expect(b.pools.single.rows.map((r) => r.onlyOn), everyElement(isNull), reason: '같은지 모르면 「에만」이라 하지 않는다');
  });

  test('같은 팀의 다른 계정은 순번으로 가르고, 순번은 값이 바뀌어도 그대로다', () {
    List<(int?, double)> rows(double first, double second) => [
          for (final r in board([
            device('d1', pools: [
              pool('work', [
                account('b', label: 'Team A', group: 2, weekly: second),
                account('a', label: 'Team A', group: 1, weekly: first),
                account('c', label: 'Team B', group: 3, weekly: 99),
              ]),
            ]),
          ]).pools.single.rows)
            (r.ordinal, r.limits.single.percent),
        ];
    expect(rows(10, 50), [(1, 10.0), (2, 50.0), (null, 99.0)]);
    expect(rows(50, 10), [(2, 10.0), (1, 50.0), (null, 99.0)], reason: '줄 순서는 바뀌어도 번호는 계정을 따라간다');
  });

  test('초기화 시각이 비면 %를 그대로 믿고, 지났을 때만 초기화됨이다', () {
    final unknown = only([device('d1', pools: [pool('p', [account('a', weekly: 40, weeklyResetIn: null)])])]);
    expect(unknown.limits.single.isReset(usageNow), isFalse);
    expect(unknown.status, UsageStatus.available);
    final past = only([device('d1', pools: [pool('p', [account('a', weekly: 40, weeklyResetIn: -1)])])]);
    expect(past.limits.single.isReset(usageNow), isTrue);
    expect(past.status, UsageStatus.stale, reason: '초기화된 값은 여유로 세지 않는다');
  });

  test('상태는 로그인 풀림 → 다 씀 → 옛 값 → 곧 참 → 여유 순서로 하나만', () {
    UsageRow row(Map<String, Object?> a) => only([device('d1', pools: [pool('p', [a])])]);
    expect(row(account('a', weekly: 100, failure: 'signed_out')).status, UsageStatus.signedOut);
    expect(row(account('a', weekly: 100, readAgo: 600)).status, UsageStatus.full, reason: '초기화 전에는 줄지 않는다');
    expect(row(account('a', weekly: 100, weeklyResetIn: null, readAgo: 600)).status, UsageStatus.stale);
    expect(row(account('a', weekly: 95, readAgo: 31)).status, UsageStatus.stale);
    expect(row(account('a', weekly: 90)).status, UsageStatus.near);
    expect(row(account('a', weekly: 89.9)).status, UsageStatus.available);
    expect(row(account('a')).status, UsageStatus.unknown);
  });

  test('풀리는 때는 찬 한도가 모두 풀리는 때이고, 하나라도 모르면 비운다', () {
    final both = only([device('d1', pools: [pool('p', [account('a', session: 100, weekly: 100)])])]);
    expect(both.until!.isAtSameMomentAs(usageNow.add(const Duration(minutes: 4000))), isTrue);
    final one = only([
      device('d1', pools: [pool('p', [account('a', session: 100, weekly: 100, weeklyResetIn: null)])]),
    ]);
    expect(one.status, UsageStatus.full);
    expect(one.until, isNull);
  });

  test('한 기기에서만 로그인이 풀렸으면 다른 기기의 값을 쓴다', () {
    final r = only([
      device('d1', pools: [pool('p', [account('a', group: 1, weekly: 30, readAgo: 1, failure: 'signed_out')])]),
      device('d2', pools: [pool('p', [account('a', group: 1, weekly: 28, readAgo: 5)])]),
    ]);
    expect(r.status, UsageStatus.available);
    expect(r.signedOutOn, ['d1']);
  });

  test('끈 기기의 값은 응답에 남아 있어도 그리지 않고, 끈 기기만의 연결은 맨 아래로 간다', () {
    final b = board([
      device('d1', upload: false, pools: [pool('nas', [account('a', weekly: 5)], count: 1)]),
      device('d2', pools: [pool('work', [account('a', weekly: 5)])]),
    ]);
    expect(b.pools.map((p) => p.name), ['work', 'nas']);
    expect(b.pools.last.rows, isEmpty);
    expect(b.pools.last.allOff, isTrue);
    expect(b.total, 1);
  });

  test('모양이 틀린 응답은 그 조각만 버린다', () {
    for (final junk in <Object?>[null, 'x', 3, <Object?>[null, 1, <String, Object?>{}]]) {
      expect(ProviderUsage.fromJson({'devices': junk}).devices, isEmpty);
    }
    final u = ProviderUsage.fromJson({
      'devices': [
        device('d1', pools: [
          {'credentialId': 'c', 'pool': 'p', 'accounts': [null, {'account': 'a', 'label': 7, 'limits': 'x', 'readAt': 'soon'}]},
          {'pool': 'no id'},
        ]),
      ],
    });
    final row = buildUsageBoard(u, usageNow).pools.single.rows.single;
    expect((row.label, row.status), (null, UsageStatus.unknown));
    expect(u.needsNotice, isFalse, reason: '칸이 없는 서버에서는 안내를 띄우지 않는다');
  });
}
