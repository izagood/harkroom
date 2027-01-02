import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:harkroom/api/models.dart';
import 'package:harkroom/i18n/i18n.dart';
import 'package:harkroom/screens/agent_model.dart';
import 'package:harkroom/screens/message_tile.dart';
import 'package:harkroom/screens/system_line.dart';

import 'device_wait_fixture.dart';

void main() {
  group('기다리는 줄', () {
    testWidgets('주인에게는 기기와 단추가 선다 — 묻는 날짜는 적지 않는다', (tester) async {
      await pumpDevice(tester, wakeOf(waitRow()), (_, _) => lineRes([offDevice, onDevice, noLineDevice]));
      final text = shown(tester);
      expect(text, contains('⏳ 정해 둔 기기가 꺼져 있어 기다린다'));
      expect(text, contains('builder · 켜지면 바로 시작한다 · 2시간째'));
      expect(text, contains('desk-one ○ 꺼짐'));
      expect(text, contains('나에게만'));
      // 기다리는 기기가 아닌 것은 여기 적지 않는다.
      expect(text, isNot(contains('home-two')));
      expect(text, isNot(contains('다시')));
      expect(find.byKey(const Key('device-wait-move')), findsOneWidget);
      expect(find.byKey(const Key('device-wait-stop')), findsOneWidget);
    });

    testWidgets('남에게는 이름도 단추도 없다', (tester) async {
      await pumpDevice(tester, wakeOf(waitRow()), (_, _) => errRes(403, 'forbidden'));
      expect(shown(tester), contains('다른 기기로 옮기는 것은 책임자가 한다'));
      expect(find.byKey(const Key('device-owner-line')), findsNothing);
      expect(find.byKey(const Key('device-wait-move')), findsNothing);
      expect(find.byKey(const Key('device-wait-stop')), findsNothing);
    });

    for (final (status, code) in [(404, 'not_found'), (409, 'device_pick_off')]) {
      testWidgets('꺼진 서버·옛 서버($status)면 주인 칸이 없다', (tester) async {
        await pumpDevice(tester, wakeOf(waitRow()), (_, _) => errRes(status, code));
        expect(find.byKey(const Key('device-wait-not-owner')), findsNothing);
        expect(find.byKey(const Key('device-wait-unknown')), findsNothing);
        expect(find.byType(OutlinedButton), findsNothing);
      });
    }

    testWidgets('읽지 못하면 「확인하지 못함」이고 다시 읽을 수 있다', (tester) async {
      var ok = false;
      await pumpDevice(tester, wakeOf(waitRow()), (_, _) => ok ? lineRes([offDevice, onDevice]) : errRes(500, 'internal'));
      expect(shown(tester), contains('기기를 확인하지 못함'));
      ok = true;
      await tester.tap(find.text('다시 확인'));
      await settle(tester);
      expect(shown(tester), contains('desk-one'));
    });

    testWidgets('옮길 수 없으면 「다른 기기에서 하기」가 없고 멈추기는 남는다', (tester) async {
      await pumpDevice(tester, wakeOf(waitRow()), (_, _) => lineRes([offDevice, onDevice], canMove: false));
      expect(find.byKey(const Key('device-wait-move')), findsNothing);
      expect(find.byKey(const Key('device-wait-fixed')), findsOneWidget);
      expect(find.byKey(const Key('device-wait-stop')), findsOneWidget);
    });

    testWidgets('켜진 기기가 없으면 「이 기기에서만」이라고 하지 않는다', (tester) async {
      await pumpDevice(tester, wakeOf(waitRow()), (_, _) => lineRes([offDevice], canMove: false));
      expect(find.byKey(const Key('device-wait-move')), findsNothing);
      expect(find.byKey(const Key('device-wait-fixed')), findsNothing);
    });

    final at = now.subtract(const Duration(minutes: 3)).toIso8601String();
    for (final (name, mark, wake, want) in <(String, Map<String, Object?>, Map<String, Object?>, String)>[
      ('기기가 켜져 시작', {}, {'firedAt': at}, '✓ 기기가 켜져 시작했다'),
      ('옮겨 시작', {'moved': true}, {'firedAt': at}, '✓ 다른 기기에서 시작했다'),
      ('그만둠', {'ended': 'stopped'}, {'canceledAt': at}, '– 그만뒀다'),
      ('닫힘', {'ended': 'closed'}, {'canceledAt': at}, '– 시작하지 않고 닫혔다'),
      ('까닭 없이 접힘', {}, {'canceledAt': at}, '– 시작하지 않고 닫혔다'),
    ]) {
      testWidgets('끝난 줄은 한 줄이다 — $name', (tester) async {
        final calls = await pumpDevice(tester, wakeOf(waitRow(mark: mark, wake: wake)), (_, _) => lineRes([offDevice]));
        expect(shown(tester), contains(want));
        expect(find.byType(OutlinedButton), findsNothing);
        expect(calls, isEmpty);
      });
    }

    testWidgets('묻는 날이 지났으면 답할 때까지 시작하지 않는다고 적는다', (tester) async {
      await pumpDevice(tester, wakeOf(waitRow(askInDays: -1)), (_, _) => errRes(403, 'forbidden'));
      expect(shown(tester), contains('답할 때까지 시작하지 않는다'));
    });
  });

  group('다른 기기에서 하기', () {
    Future<List<String>> open(WidgetTester tester, Serve serve) async {
      final calls = await pumpDevice(tester, wakeOf(waitRow()), serve);
      await tester.tap(find.byKey(const Key('device-wait-move')));
      await settle(tester);
      return calls;
    }

    final devices = [offDevice, onDevice, noLineDevice];

    testWidgets('켜진 기기를 골라 시작한다 — 못 고르는 기기는 까닭과 함께 남는다', (tester) async {
      final calls = await open(tester, (m, _) => m == 'GET' ? lineRes(devices) : http204());
      expect(shown(tester), contains('✕ 이 기기에서 쓸 연결이 없다'));
      expect(shown(tester), contains('이번 일만 옮긴다. 설정은 그대로다'));
      await tester.tap(find.byKey(const Key('device-move-d3')));
      await tester.tap(find.byKey(const Key('device-move-d1')));
      await settle(tester);
      await tester.tap(find.byKey(const Key('device-move-start')));
      await settle(tester);
      expect(calls.last, 'POST /device-lines/line/start {"deviceId":"d2"}');
      expect(find.byKey(const Key('device-move-sheet')), findsNothing);
    });

    for (final (code, want) in [
      ('already_started', '이미 시작했다'),
      ('wait_over', '이미 닫힌 일이다'),
      ('device_fixed', '이 기기에서만 하도록 정해져 있어 옮길 수 없다'),
    ]) {
      testWidgets('그 사이 바뀌었으면 시트를 닫고 줄에 적는다 — $code', (tester) async {
        final calls = await open(tester, (m, _) => m == 'GET' ? lineRes(devices) : errRes(409, code));
        await tester.tap(find.byKey(const Key('device-move-start')));
        await settle(tester);
        expect(find.byKey(const Key('device-move-sheet')), findsNothing);
        expect(find.textContaining(want), findsOneWidget);
        expect(calls.where((c) => c.startsWith('POST')), hasLength(1));
      });
    }

    testWidgets('고른 기기가 꺼졌으면 시트에 남아 다시 고른다', (tester) async {
      await open(tester, (m, _) => m == 'GET' ? lineRes(devices) : errRes(409, 'device_off'));
      await tester.tap(find.byKey(const Key('device-move-start')));
      await settle(tester);
      expect(find.byKey(const Key('device-move-note')), findsOneWidget);
      expect(find.byKey(const Key('device-move-sheet')), findsOneWidget);
    });

    testWidgets('멈추기 — 이미 시작했으면 그렇게 적는다', (tester) async {
      final calls = await pumpDevice(tester, wakeOf(waitRow()), (m, _) => m == 'GET' ? lineRes(devices) : errRes(409, 'already_started'));
      await tester.tap(find.byKey(const Key('device-wait-stop')));
      await settle(tester);
      expect(calls.last, 'POST /device-lines/line/stop');
      expect(find.textContaining('이미 시작했다'), findsOneWidget);
    });
  });

  group('기기를 옮기는 예약', () {
    testWidgets('주인에게는 켜진 기기 이름', (tester) async {
      await pumpDevice(tester, wakeOf(moveRow()), (_, _) => lineRes([
            {...onDevice, 'picked': true, 'order': 1},
            offDevice,
          ]));
      expect(shown(tester), contains('이 턴이 끝나면 home-two에서 잇는다 — 화면을 이어서 확인한다'));
    });

    testWidgets('남에게는 「정해 둔 기기」', (tester) async {
      await pumpDevice(tester, wakeOf(moveRow()), (_, _) => errRes(403, 'forbidden'));
      expect(shown(tester), contains('이 턴이 끝나면 정해 둔 기기에서 잇는다'));
    });

    testWidgets('잇지 못한 일은 앱 언어로 적고 원래 사유를 쓴다', (tester) async {
      final m = moveRow(wake: {
        'reason': '맡은 일을 다음 턴에 잇지 못했다 — 권한을 다시 물을 수 있다 · check it',
        'notLinked': {'reason': 'check it'},
      });
      await pumpDevice(tester, wakeOf(m), (_, _) => errRes(403, 'forbidden'), locale: 'en');
      final text = shown(tester);
      expect(text, contains('Continues on the chosen device after this turn ends'));
      expect(text, contains('The link to the original task doesn’t carry over — you may be asked for permission again · check it'));
      expect(text, isNot(contains('맡은 일')));
    });

    testWidgets('표지가 없는 보통 예약은 그대로이고 기기를 묻지 않는다', (tester) async {
      final m = deviceRow('wake', {
        'kind': 'wake',
        'wake': {'wakeAt': now.add(const Duration(minutes: 30)).toIso8601String(), 'reason': 'CI 확인'},
      });
      final calls = await pumpDevice(tester, wakeOf(m), (_, _) => lineRes([offDevice]));
      expect(shown(tester), contains('— CI 확인'));
      expect(calls, isEmpty);
    });
  });

  group('「시작하지 않습니다」 줄', () {
    testWidgets('이름줄이 있는 응답 줄에 이름·까닭·누르는 링크가 선다', (tester) async {
      final m = endedRow('requester');
      expect(systemLineShape(m), SystemLineShape.response);
      await pumpDevice(tester, tileOf(m), (_, _) => errRes(404, 'x'));
      final text = shown(tester);
      expect(text, contains('builder이(가) 기다리던 일을 시작하지 않습니다 — 시킨 사람이 지금은 이 에이전트를 부를 수 없습니다'));
      expect(text, isNot(contains('harkroom://')));
      expect(find.byKey(const Key('device-ended-open')), findsOneWidget);
    });

    testWidgets('영어와 모르는 까닭', (tester) async {
      await pumpDevice(tester, tileOf(endedRow('new_code')), (_, _) => errRes(404, 'x'), locale: 'en', width: 600);
      expect(shown(tester), contains('builder won’t start the work it was waiting on — it can no longer start'));
    });
  });

  group('7일 뒤 물음', () {
    testWidgets('본문·물음·선택지를 앱 언어로 적고 주인에게 기기를 보인다', (tester) async {
      await pumpDevice(tester, tileOf(cardRow()), (_, _) => lineRes([offDevice, onDevice]), locale: 'en');
      final text = shown(tester);
      expect(text, contains('Some work has waited 7 days'));
      for (final s in ['What should happen next?', 'Keep waiting', 'Start on another device', 'desk-one ○ Off']) {
        expect(text, contains(s));
      }
      expect(text, isNot(contains('서버')));
    });

    testWidgets('주인이 아니면 기기 이름이 없다', (tester) async {
      await pumpDevice(tester, tileOf(cardRow()), (_, _) => errRes(403, 'forbidden'));
      expect(shown(tester), contains('고른 기기를 7일 기다렸지만'));
      expect(find.byKey(const Key('device-owner-line')), findsNothing);
    });
  });

  group('스레드의 기기', () {
    Future<List<String>> open(WidgetTester tester, Serve serve, {String locale = 'ko'}) async {
      final calls = await pumpDevice(tester, const ThreadModelBar(channelId: 'c1', rootId: 'r', agentIds: ['a1']), serve, locale: locale);
      await tester.tap(find.byKey(const Key('thread-models-collapsed')));
      await settle(tester);
      await tester.tap(find.byKey(const Key('thread-model-chip-builder')));
      await settle(tester);
      return calls;
    }

    Map<String, Object?> choice({Object? agent, Object? thread}) =>
        {'agentDevice': agent, 'threadDevice': thread, 'devices': [offDevice, onDevice, noLineDevice]};

    testWidgets('고르면 경고가 서고, 기기와 「여기서만」을 함께 보낸다', (tester) async {
      final calls = await open(tester, (m, _) => m == 'GET' ? jsonRes(choice()) : http204());
      expect(shown(tester), contains('정하지 않음 · 먼저 잡은 기기'));
      await tester.ensureVisible(find.byKey(const Key('thread-device-d2')));
      await tester.tap(find.byKey(const Key('thread-device-d2')));
      await settle(tester);
      expect(shown(tester), contains('꺼져 있으면 켜진 다른 기기에서 돈다'));
      await tester.ensureVisible(find.byKey(const Key('thread-device-only')));
      await tester.tap(find.byKey(const Key('thread-device-only')));
      await settle(tester);
      expect(shown(tester), contains('꺼져 있으면 기다린다'));
      expect(find.byKey(const Key('thread-device-warn')), findsOneWidget);
      await tester.tap(find.byKey(const Key('model-apply')));
      await settle(tester);
      expect(calls.last, 'PUT /exec/agents/a1/device {"deviceId":"d2","only":true,"threadRootId":"r"}');
      // 기기만 바꿨으면 모델 지정은 보내지 않고 시트를 닫는다.
      expect(calls.where((c) => c.startsWith('MODEL')), isEmpty);
      expect(find.byKey(const Key('model-sheet')), findsNothing);
    });

    testWidgets('기기와 모델을 함께 고치고 [적용]하면 둘 다 보낸다', (tester) async {
      final calls = await open(tester, (m, _) => m == 'GET' ? jsonRes(choice()) : http204());
      await tester.enterText(find.byKey(const Key('model-custom')), 'm-x');
      await tester.ensureVisible(find.byKey(const Key('thread-device-d2')));
      await tester.tap(find.byKey(const Key('thread-device-d2')));
      await settle(tester);
      await tester.tap(find.byKey(const Key('model-apply')));
      await settle(tester);
      final writes = calls.where((c) => !c.startsWith('GET')).toList();
      expect(writes.first, contains('/exec/agents/a1/device'));
      expect(writes.last, contains('m-x'));
      expect(writes, hasLength(2));
    });

    testWidgets('기기를 저장하지 못하면 시트를 닫지 않고 까닭을 적는다', (tester) async {
      final calls = await open(tester, (m, _) => m == 'GET' ? jsonRes(choice()) : errRes(500, 'internal'));
      await tester.ensureVisible(find.byKey(const Key('thread-device-d2')));
      await tester.tap(find.byKey(const Key('thread-device-d2')));
      await settle(tester);
      await tester.tap(find.byKey(const Key('model-apply')));
      await settle(tester);
      expect(find.byKey(const Key('model-sheet')), findsOneWidget);
      expect(shown(tester), contains('⚠ 보내지 못했다. 다시 시도한다'));
      expect(shown(tester), contains('모델만 되돌리기'));
      expect(calls.where((c) => !c.startsWith('GET')), hasLength(1));
    });

    testWidgets('되돌리면 deviceId 를 비우고 only 는 싣지 않는다', (tester) async {
      final calls = await open(tester, (m, _) => m == 'GET' ? jsonRes(choice(thread: {'deviceId': 'd2', 'only': true})) : http204());
      await tester.ensureVisible(find.byKey(const Key('thread-device-agent')));
      await tester.tap(find.byKey(const Key('thread-device-agent')));
      await settle(tester);
      await tester.tap(find.byKey(const Key('model-apply')));
      await settle(tester);
      expect(calls.last, 'PUT /exec/agents/a1/device {"deviceId":null,"threadRootId":"r"}');
    });

    testWidgets('에이전트가 「여기서만」이면 바꿀 수 없고 데스크톱에서 바꾼다고 말한다', (tester) async {
      await open(tester, (_, _) => jsonRes(choice(agent: {'deviceId': 'd2', 'only': true})));
      expect(shown(tester), contains('home-two · 여기서만'));
      expect(shown(tester), contains('데스크톱 앱의 에이전트 설정에서 바꾼다'));
      expect(find.byKey(const Key('thread-device-d2')), findsNothing);
    });

    for (final (status, code) in [(403, 'forbidden'), (404, 'not_found'), (409, 'device_pick_off')]) {
      testWidgets('주인이 아니거나 꺼진 서버($status)면 기기 칸이 없다', (tester) async {
        await open(tester, (_, _) => errRes(status, code));
        expect(find.byKey(const Key('model-sheet')), findsOneWidget);
        expect(find.byKey(const Key('thread-device')), findsNothing);
        expect(find.byKey(const Key('thread-device-unknown')), findsNothing);
      });
    }

    testWidgets('읽지 못하면 「정하지 않음」이 아니라 「확인하지 못함」이다', (tester) async {
      await open(tester, (_, _) => errRes(500, 'internal'), locale: 'ko');
      expect(shown(tester), contains('확인하지 못함'));
      expect(shown(tester), isNot(contains('정하지 않음')));
    });
  });

  test('스레드 상태와 예약 목록은 기기 기다림을 시각 없이 말한다', () {
    const s = ThreadStatusMark(status: 'waiting', emoji: '⏳', accountId: 'a1', reason: 'device_wait');
    expect(threadStatusSentence(s, stringsFor('ko'), (_) => 'builder'), '기다림 · builder · 기기가 켜지면 시작');
    expect(threadStatusSentence(s, stringsFor('en'), (_) => 'builder'), 'Waiting · builder · Starts when the device turns on');
    final w = AgentWake.fromJson(const {'id': 'w', 'agentAccountId': 'a1', 'wakeAt': '2026-01-01T00:00:00Z', 'deviceWait': true});
    expect(w.withThreadTitle(null).deviceWait, isTrue);
    expect(AgentWake.fromJson(const {'id': 'w'}).deviceWait, isFalse);
  });
}
