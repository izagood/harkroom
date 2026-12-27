import 'package:flutter_test/flutter_test.dart';
import 'package:harkroom/api/ask.dart';

Map<String, Object?> _meta(Map<String, Object?> ask) => {'kind': 'ask', 'ask': ask};

const _twoOptions = [
  {'id': 'a', 'label': '이걸로'},
  {'id': 'b', 'label': '저걸로', 'hint': '되돌리기 쉽다'},
];

void main() {
  group('모르는 모양은 평문으로 흘린다', () {
    test('kind 가 ask 가 아니면 null', () {
      expect(AskMeta.read({'kind': 'report'}), isNull);
      expect(AskMeta.read(const {}), isNull);
    });

    test('선택지가 없거나 하나면 null — 그건 선택이 아니다', () {
      expect(AskMeta.read(_meta({'options': <Object?>[], 'to': {'kind': 'human'}})), isNull);
      expect(
        AskMeta.read(_meta({
          'options': [
            {'id': 'a', 'label': '하나뿐'}
          ],
          'to': {'kind': 'human'}
        })),
        isNull,
      );
    });

    test('형식 안 갖춘 선택지는 버리고 나머지로 센다', () {
      final m = AskMeta.read(_meta({
        'options': [
          {'id': 'a', 'label': '좋다'},
          {'id': '', 'label': '빈 id'},
          {'label': 'id 가 없다'},
          {'id': 'b', 'label': '이것도'},
        ],
        'to': {'kind': 'human'},
      }));
      expect(m!.options.map((o) => o.id), ['a', 'b']);
    });
  });

  group('누구에게 물었나', () {
    test('사람 아무나', () {
      final m = AskMeta.read(_meta({'options': _twoOptions, 'to': {'kind': 'human'}}));
      expect(m!.to, isA<AskAnyHuman>());
    });

    test('특정 계정', () {
      final m = AskMeta.read(
          _meta({'options': _twoOptions, 'to': {'kind': 'account', 'accountId': 'me-1'}}));
      expect((m!.to as AskAccount).accountId, 'me-1');
    });

    test('모르는 모양은 사람 아무나로 떨어진다 — 물음을 통째로 버리지 않는다', () {
      // 버리면 그 턴은 영영 멈춘다. 누구든 답할 수 있게 두는 편이 덜 나쁘다.
      final m = AskMeta.read(_meta({'options': _twoOptions, 'to': {'kind': '아직없는것'}}));
      expect(m!.to, isA<AskAnyHuman>());
    });
  });

  group('열려 있는가', () {
    test('답도 닫힘도 없으면 열려 있다', () {
      final m = AskMeta.read(_meta({'options': _twoOptions, 'to': {'kind': 'human'}}));
      expect(m!.isOpen, isTrue);
    });

    test('고른 것이 있으면 닫혔다', () {
      final m = AskMeta.read(_meta(
          {'options': _twoOptions, 'to': {'kind': 'human'}, 'answeredWith': 'a'}));
      expect(m!.isOpen, isFalse);
      expect(m.answeredWith, 'a');
    });

    test('답하지 않기로 한 것도 닫혔다 — 고른 것과는 다른 사실이다', () {
      final m = AskMeta.read(_meta({
        'options': _twoOptions,
        'to': {'kind': 'human'},
        'closedAt': '2026-09-28T00:00:00.000Z',
      }));
      expect(m!.isOpen, isFalse);
      expect(m.answeredWith, isNull);
    });
  });

  group('보류(지금은 안 고름)', () {
    Map<String, Object?> card(Map<String, Object?> ask, [Map<String, Object?> top = const {}]) =>
        {..._meta({'options': _twoOptions, 'to': {'kind': 'human'}, ...ask}), ...top};

    test('서버가 held 로 닫은 카드만 보류다 — 열려 있지 않고 늦은 답을 받는다', () {
      final a = AskMeta.read(card({'closedAt': 't', 'closedBy': 'h', 'closedReason': 'held'}))!;
      expect(a.isHeld, isTrue);
      expect(a.isOpen, isFalse);
      expect(a.isReplied, isFalse);
      expect(a.takesLateAnswer, isTrue);
    });

    test('까닭이 없거나 다르면 보류가 아니다 — 답이 선 카드도 아니다', () {
      expect(AskMeta.read(card({}))!.isHeld, isFalse);
      expect(AskMeta.read(card({'closedAt': 't'}))!.isHeld, isFalse);
      expect(AskMeta.read(card({'closedAt': 't', 'closedReason': 'declined'}))!.isHeld, isFalse);
      expect(AskMeta.read(card({'closedAt': 't', 'closedReason': 'declined'}))!.takesLateAnswer, isFalse);
      expect(AskMeta.read(card({'closedReason': 'held'}))!.isHeld, isFalse);
      final answered = AskMeta.read(card({'closedAt': 't', 'closedReason': 'held', 'answeredWith': 'a'}))!;
      expect(answered.isHeld, isFalse);
      expect(answered.takesLateAnswer, isFalse);
    });

    test('보류할 수 있는 카드 — 사람 아무나 앞 보통 선택 카드뿐(서버 may_hold 와 같다)', () {
      expect(askHoldable(card({})), isTrue);
      for (final k in ['permissionRequest', 'permissionMirror', 'mergeDenial', 'chainBackstop', 'loopStall']) {
        expect(askHoldable(card({}, {k: <String, Object?>{}})), isFalse, reason: k);
      }
      expect(askHoldable(card({'to': {'kind': 'account', 'accountId': 'acc-1'}})), isFalse);
      expect(askHoldable(_meta({'options': _twoOptions})), isFalse);
    });
  });

  test('본문에 물음이 있으면 prompt 가 없다 — 같은 말을 두 번 그리지 않는다', () {
    final m = AskMeta.read(_meta({'options': _twoOptions, 'to': {'kind': 'human'}}));
    expect(m!.prompt, isNull);
  });

  test('선택지 경계는 값으로 둔다', () {
    expect(askMinOptions, 2);
    expect(askMaxOptions, 5);
  });

  group('권한 요청 만료(스레드 65f3b26e)', () {
    Map<String, Object?> card(Map<String, Object?> ask, Map<String, Object?>? pr) =>
        {..._meta({'options': _twoOptions, 'to': {'kind': 'human'}, ...ask}), 'permissionRequest': ?pr};
    String at(Duration d) => DateTime.now().add(d).toUtc().toIso8601String();

    test('서버가 만료로 닫은 카드는 만료이고 열려 있지 않다', () {
      final a = AskMeta.read(card({'closedAt': 't', 'closedReason': 'expired'}, {'status': 'expired', 'expiresAt': at(const Duration(minutes: -1))}))!;
      expect(a.isExpired, isTrue);
      expect(a.isOpen, isFalse);
    });

    // s216 N14g: 기기 시계로 만료를 계산하지 않는다 — 서버가 닫을 때까지 열려 있다.
    test('시한이 지나도 서버가 닫기 전이면 열려 있다', () {
      final a = AskMeta.read(card({}, {'status': 'pending', 'expiresAt': at(const Duration(minutes: -1))}))!;
      expect(a.isExpired, isFalse);
      expect(a.isOpen, isTrue);
    });

    test('권한 요청 사본이 서버에서 만료면 선택 카드 사본이 열려 있어도 만료다', () {
      final a = AskMeta.read(card({}, {'status': 'expired', 'expiresAt': at(const Duration(minutes: 1))}))!;
      expect(a.isExpired, isTrue);
      expect(a.isOpen, isFalse);
    });

    // s217 N14h: 대체됨은 만료가 아니다.
    test('권한 요청 사본이 대체됨이면 대체됨이고 만료가 아니다', () {
      final a = AskMeta.read(card({}, {'status': 'superseded', 'expiresAt': at(const Duration(minutes: -1))}))!;
      expect(a.isSuperseded, isTrue);
      expect(a.isExpired, isFalse);
      expect(a.isOpen, isFalse);
    });

    test('시한 안이거나 권한 카드가 아니면 그대로 열려 있다', () {
      expect(AskMeta.read(card({}, {'status': 'pending', 'expiresAt': at(const Duration(minutes: 1))}))!.isOpen, isTrue);
      expect(AskMeta.read(card({}, null))!.isOpen, isTrue);
      expect(AskMeta.read(card({}, null))!.isExpired, isFalse);
    });
  });

  group('묶음 카드(선택 카드 P1)', () {
    Map<String, Object?> bundle(List<Map<String, Object?>> items) => {'kind': 'askBundle', 'askBundle': {'items': items}};
    final item = {'rootId': 'r1', 'askerId': 'ag', 'channelId': 'c', 'threadRootId': null, 'prompt': '어느 쪽?', 'options': _twoOptions};

    test('모르는 모양은 null', () {
      expect(AskBundleMeta.read({'kind': 'ask'}), isNull);
      expect(AskBundleMeta.read({'kind': 'askBundle'}), isNull);
      expect(AskBundleMeta.read(bundle([{'prompt': 'rootId 가 없다', 'options': <Object?>[]}])), isNull);
    });

    test('줄을 읽는다 — link 와 추천', () {
      final b = AskBundleMeta.read(bundle([
        item,
        {...item, 'rootId': 'r2', 'link': true, 'options': [{'id': 'a', 'label': 'A', 'recommended': true}, {'id': 'b', 'label': 'B'}]},
      ]))!;
      expect(b.items.map((i) => i.rootId), ['r1', 'r2']);
      expect(b.items[1].link, isTrue);
      expect(bundleRecommended(b.items[1].options), 'a');
      expect(bundleRecommended(b.items[0].options), isNull);
    });

    test('추천이 둘이면 고르지 않는다', () {
      final opts = AskOption.readList([
        {'id': 'a', 'label': 'A', 'recommended': true},
        {'id': 'b', 'label': 'B', 'recommended': true},
      ]);
      expect(bundleRecommended(opts), isNull);
    });

    final b = AskBundleMeta.read(bundle([item]))!.items.single;
    final link = AskBundleMeta.read(bundle([{...item, 'link': true}]))!.items.single;
    Map<String, Object?> root(Map<String, Object?> extra) => _meta({'options': _twoOptions, 'to': {'kind': 'human'}, ...extra});

    test('줄 상태는 원본에서 — 읽는 중·못 봄·열림·고름', () {
      expect(bundleRowState(b, null), isA<BundleRowLoading>());
      expect(bundleRowState(b, null, unavailable: true), isA<BundleRowUnavailable>());
      expect(bundleRowState(b, root({})), isA<BundleRowOpen>());
      final a = bundleRowState(b, root({'answeredWith': 'b', 'answeredBy': 'h'})) as BundleRowAnswered;
      expect(a.label, '저걸로');
      expect(a.by, 'h');
    });

    test('글로 답한 줄은 요지와 요약한 계정을 함께 싣는다(security n1)', () {
      final r = bundleRowState(b, root({
        'closedAt': 't', 'closedBy': 'h', 'closedReason': 'replied', 'replyNote': '저걸로 가자', 'replyNoteBy': 'pm',
      })) as BundleRowReplied;
      expect(r.by, 'h');
      expect(r.note, '저걸로 가자');
      expect(r.noteBy, 'pm');
    });

    test('새 질문·답 없이 닫힘', () {
      expect(bundleRowState(b, root({'closedAt': 't', 'closedReason': 'superseded'})), isA<BundleRowSuperseded>());
      expect(bundleRowState(b, root({'closedAt': 't'})), isA<BundleRowDeclined>());
      expect(bundleRowState(b, root({'closedAt': 't', 'closedReason': 'declined'})), isA<BundleRowDeclined>());
    });

    test('보류한 줄은 따로 선다 — 선택지를 들고 있고, 답이 서면 고른 줄이다', () {
      final h = bundleRowState(b, root({'closedAt': '2026-12-05T09:07:00Z', 'closedBy': 'h', 'closedReason': 'held'})) as BundleRowHeld;
      expect(h.ask.closedAt, '2026-12-05T09:07:00Z');
      expect(h.ask.options.length, 2);
      expect(bundleRowState(b, root({'closedAt': 't', 'closedReason': 'held', 'answeredWith': 'a'})), isA<BundleRowAnswered>());
    });

    // 스레드 65f3b26e(designer s1): 만료로 닫힌 권한 줄을 「답 없이 닫힘」으로 말하지 않는다.
    test('권한 요청 만료·대체는 서버 칸으로만 — 시한만 지난 줄은 아직 링크(s216·s217)', () {
      expect(bundleRowState(link, root({'closedAt': 't', 'closedReason': 'expired'})), isA<BundleRowExpired>());
      final past = DateTime.now().subtract(const Duration(minutes: 1)).toUtc().toIso8601String();
      final lapsed = {...root({}), 'permissionRequest': {'status': 'pending', 'expiresAt': past}};
      expect(bundleRowState(link, lapsed), isA<BundleRowLink>());
      final expired = {...root({}), 'permissionRequest': {'status': 'expired', 'expiresAt': past}};
      expect(bundleRowState(link, expired), isA<BundleRowExpired>());
      final superseded = {...root({}), 'permissionRequest': {'status': 'superseded', 'expiresAt': past}};
      expect(bundleRowState(link, superseded), isA<BundleRowSuperseded>());
    });

    test('링크 줄은 열린 동안·못 볼 때 링크, 정해지면 결과', () {
      expect(bundleRowState(link, null, unavailable: true), isA<BundleRowLink>());
      expect(bundleRowState(link, root({})), isA<BundleRowLink>());
      expect(bundleRowState(link, root({'answeredWith': 'a'})), isA<BundleRowAnswered>());
    });

    test('일괄 결과 — 빠진 줄', () {
      expect(BundleAcceptResult.fromJson({'rootId': 'r', 'outcome': 'skipped_irreversible'})!.skipped, isTrue);
      expect(BundleAcceptResult.fromJson({'rootId': 'r', 'outcome': 'answered'})!.skipped, isFalse);
      expect(BundleAcceptResult.fromJson({'outcome': 'answered'}), isNull);
    });
  });
}
