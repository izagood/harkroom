import 'dart:io';

import 'package:flutter_test/flutter_test.dart';
import 'package:harkroom/api/agent_meta.dart';
import 'package:harkroom/api/models.dart';
import 'package:harkroom/i18n/i18n.dart';
import 'package:harkroom/i18n/system_text.dart';
import 'package:harkroom/screens/system_line.dart';
import 'package:harkroom/mention/render.dart';

/// 서버 시스템 줄의 번역 표지를 앱 언어로(i18n P5 ③, security C2·C3·C4).
void main() {
  const id = '0f3c1b2a-1111-4222-8333-944455556666';
  final accounts = {
    id: const AccountView(id: id, handle: 'mira', displayName: 'Mira', isAgent: false, isDisabled: false, avatarAttachmentId: null),
  };
  final en = stringsFor('en');
  final ko = stringsFor('ko');

  MessageRow row(Object? i18n, {MessageKind kind = MessageKind.system, Map<String, Object?> extra = const {}}) => MessageRow(
        id: 'm1', seq: 1, channelId: 'c1', threadRootId: null, authorId: id,
        body: '{account}님이 채널에 추가되었습니다.', kind: kind, meta: {'accountId': id, 'i18n': i18n, ...extra},
        createdAt: DateTime.utc(2026, 10, 10), editedAt: null, reactions: const [], attachments: const [], replyCount: null,
      );

  test('키 표가 shared 의 SYSTEM_I18N_ARGS 와 같다 — 사본이 낡지 않는다', () {
    final src = File('../../packages/shared/src/systemI18n.ts').readAsStringSync();
    final table = <String, List<String>>{};
    for (final m in RegExp(r"'(system\.[\w.]+)': \[([^\]]*)\]").allMatches(src)) {
      table[m.group(1)!] = RegExp(r"'(\w+)'").allMatches(m.group(2)!).map((x) => x.group(1)!).toList();
    }
    expect(table.length, greaterThan(0));
    expect(systemI18nArgs, table);
  });

  test('en·ko 틀이 모든 키에 있고 자리표시자가 그 키의 인자와 정확히 같다', () {
    for (final entry in systemI18nArgs.entries) {
      for (final t in [en, ko]) {
        final tpl = t.systemTemplates[entry.key];
        expect(tpl, isNotNull, reason: entry.key);
        final names = RegExp(r'\{(\w+)\}').allMatches(tpl!).map((m) => m.group(1)!).toSet();
        expect(names, {...entry.value, ...?systemMetaArgs[entry.key]}, reason: '${entry.key} $tpl');
      }
    }
  });

  test('id 는 지금 이름, 고른 언어의 문장', () {
    final m = row({'key': 'system.member.added', 'args': {'accountId': id}});
    expect(systemText(m, accounts, en), 'mira was added to the channel.');
    expect(systemText(m, accounts, ko), 'mira님이 채널에 추가됐다.');
    expect(displayBody(m, accounts, unknownMention: '@?', unknownAccount: '?', t: ko), 'mira님이 채널에 추가됐다.');
  });

  test('스레드 모델 줄 — 모델을 비웠을 때의 값도 앱 언어로', () {
    MessageRow line(String value, Object? model) {
      final m = row({'key': 'system.threadModel.set', 'args': {'accountId': id, 'agentId': id, 'value': value}});
      if (model != null) m.meta['threadAgentModel'] = model;
      return m;
    }

    final harness = line('codex · AI 도구 기본 모델 · high', {'model': null, 'effort': 'high', 'harness': 'codex'});
    expect(systemText(harness, accounts, en), contains("to codex · the AI tool's default model · high."));
    expect(systemText(harness, accounts, ko), contains('codex · AI 도구 기본 모델 · high 로'));
    expect(systemText(line('설정 모델', {'model': null, 'effort': null}), accounts, en), contains('to the model in settings.'));
    expect(systemText(line('opus', {'model': 'opus', 'effort': null}), accounts, en), contains('to opus.'));
    expect(systemText(line('설정 모델', null), accounts, en), contains('to 설정 모델.'));
  });

  test('실행 자격 넘김 줄 — 한도에 닿은 줄과 이 턴이 돈 줄(R2b)', () {
    final args = {'agentId': id, 'from': 'work sub', 'to': 'team key'};
    final quota = row({'key': 'system.credFailover.quota', 'args': args});
    final cap = row({'key': 'system.credFailover.keyCap', 'args': args});
    expect(systemText(quota, accounts, ko), 'mira: 「work sub」 사용 한도 도달 → 이 턴은 「team key」(으)로 실행');
    expect(systemText(cap, accounts, ko), 'mira: 「work sub」 키 예산 상한 도달 → 이 턴은 「team key」(으)로 실행');
    expect(systemText(quota, accounts, en), 'mira: “work sub” hit its usage limit → this turn runs on “team key”');
    expect(systemText(cap, accounts, en), 'mira: “work sub” hit its key budget cap → this turn runs on “team key”');
  });

  test('공통 지시문 주인 알림 — 누가 바꿨는지와 멈춘 비밀 허락 수, 기록 줄', () {
    final saved = row({'key': 'system.sharedInstructions.saved', 'args': {'actorId': id, 'revision': 4, 'agents': 2, 'suspended': 3}});
    final off = row({'key': 'system.sharedInstructions.receiveOff', 'args': {'actorId': id, 'agents': 1, 'suspended': 0}});
    expect(systemText(saved, accounts, ko), 'mira 가 공통 지시문을 바꿨다(4판) · 실리는 글이 달라진 내 에이전트 2명 · 멈춘 비밀 허락 3개 · 데스크톱 앱의 설정 › 에이전트 › 공통 지시문에서 글을 읽고 받기를 끌 수 있다');
    expect(systemText(saved, accounts, en), 'mira changed the shared instructions (revision 4) · your agents whose text changed: 2 · secret grants suspended: 3 · read the text or stop receiving it in the desktop app: Settings › Agents › Shared instructions');
    expect(systemText(off, accounts, ko), 'mira 가 내 에이전트 1명의 공통 지시문 받기를 껐다 · 멈춘 비밀 허락 0개 · 받기는 데스크톱 앱의 설정 › 에이전트 › 공통 지시문에서 다시 켤 수 있다');
    expect(systemText(off, accounts, en), 'mira turned off shared instructions for your agents (1) · secret grants suspended: 0 · you can turn shared instructions back on in the desktop app: Settings › Agents › Shared instructions');
    for (final m in [saved, off]) {
      expect(systemLineShape(m), SystemLineShape.record);
      expect(systemRecordIcon(m), '📌');
    }
  });

  test('일이 섞이기 시작한 기기의 줄 — 기록 줄 ⓘ, 할 일이 있는 「최소 버전」 줄은 그대로 응답 줄', () {
    final m = row({'key': 'system.operator.sandboxMixed', 'args': {'operatorName': 'mac'}});
    expect(systemLineShape(m), SystemLineShape.record);
    expect(systemRecordIcon(m), 'ⓘ');
    expect(systemText(m, accounts, ko), startsWith('기기 「mac」에 샌드박스 없이'));
    expect(systemText(m, accounts, en), startsWith('Some work on “mac” now'));
    final old = row({'key': 'system.operator.outdatedUnknown', 'args': {'operatorName': 'mac', 'min': '1'}});
    expect(systemLineShape(old), SystemLineShape.response);
  });

  test('새 기기에서 돌 수 있게 된 줄 — 기록 줄, 아이콘은 문장에 없다', () {
    final lines = {
      'added': <String, Object>{},
      'addedSecrets': {'secrets': 'k1'},
      'addedOthers': {'others': '2'},
      'addedSecretsOthers': {'secrets': 'k1', 'others': '2'},
    };
    for (final MapEntry(:key, value: more) in lines.entries) {
      final m = row({'key': 'system.runDevice.$key', 'args': {'agentId': id, 'operatorName': 'mac', ...more}});
      expect(systemLineShape(m), SystemLineShape.record);
      expect(systemRecordIcon(m), '🖥️');
      expect(systemText(m, accounts, ko), allOf(startsWith('이제 mira'), contains('데스크톱 앱 에이전트 설정의 「쓰는 차례」')));
      expect(systemText(m, accounts, en), allOf(startsWith('mira can now'), contains("the agent's settings in the desktop app")));
    }
  });

  test('새 기기 알림은 돌게 만든 연결을 앱 언어로 적고, 비밀 이름이 길면 수만 적는다', () {
    MessageRow line(String key, Map<String, Object> more, [Object? connections]) => row(
      {'key': 'system.runDevice.$key', 'args': {'agentId': id, 'operatorName': 'mac', ...more}},
      extra: {'runDevice': {'connections': connections}},
    );
    final both = [{'kind': 'pool', 'name': 'work'}, {'kind': 'local', 'name': null}];
    expect(systemText(line('added', {}, both), accounts, ko), contains('「mac」에서도 돌 수 있다 · 돌게 만든 연결: 구독 「work」, 기기 로그인 · 그 기기에서'));
    expect(systemText(line('added', {}, both), accounts, en), contains('“mac” · Connections that run it there: Subscription “work”, Device login · No secrets'));
    final twins = [{'kind': 'pool', 'name': 'default', 'tool': 'Claude'}, {'kind': 'pool', 'name': 'default', 'tool': 'ChatGPT'}, {'kind': 'local', 'name': null, 'tool': 'Claude'}];
    expect(systemText(line('added', {}, twins), accounts, ko), contains('연결: 구독 「default」 (Claude), 구독 「default」 (ChatGPT), 기기 로그인 (Claude) ·'));
    for (final bad in [null, <Object>[], [{'kind': 'other', 'name': 'x'}], [{'kind': 'pool', 'name': 7}], [null]]) {
      expect(systemText(line('added', {}, bad), accounts, ko), contains('「mac」에서도 돌 수 있다 · 그 기기에서'));
    }
    expect(systemText(line('addedManySecrets', {'count': '60'}), accounts, en), contains('Secrets that open there: 60 of yours ·'));
    expect(systemText(line('addedManySecretsOthers', {'count': '60', 'others': '2'}), accounts, ko), contains('비밀: 내 것 60개, 다른 사람이 허락한 것 2개 ·'));
  });

  test('계정을 비운 1회 승인 줄은 「실행 기기가 고름」(designer n3)', () {
    final m = row({'key': 'system.merge.approvalUsedOperatorPick', 'args': {'repo': 'o/r', 'number': 7, 'head': 'abc123456'}});
    expect(systemText(m, accounts, ko), '🔓 o/r#7 1회 승인으로 머지 시도 · head abc123456 · gh (실행 기기가 고름)');
    expect(systemText(m, accounts, en), "🔓 o/r#7 merge attempted with a one-time approval · head abc123456 · gh (the device's pick)");
  });

  test('글 답 안내 줄 — ko 는 「선택 카드」, 시키는 끝맺음 없음, 되돌릴 수 없는 카드는 이름·링크(P5 후속)', () {
    String line(Strings t, String key) => systemText(row({'key': key, 'args': {}}), accounts, t)!;
    for (final key in systemI18nArgs.keys.where((k) => k.startsWith('system.chatApproval.'))) {
      final k = line(ko, key);
      expect(k.contains('선택지 카드'), isFalse, reason: key);
      expect(RegExp(r'써라|하라').hasMatch(k), isFalse, reason: key);
      expect(k.startsWith('⚠️ '), isTrue, reason: key);
    }
    final irr = line(ko, 'system.chatApproval.askIrreversible');
    expect(irr.startsWith('⚠️ 답 안 됨: '), isTrue);
    expect(irr, contains('선택지 이름 그대로'));
    expect(irr, contains('링크'));
    expect(irr.endsWith('다시 쓴다.'), isTrue);
    expect(line(en, 'system.chatApproval.askIrreversible'), allOf(contains('exact option name'), contains('card link')));
  });

  test('모르는 id 는 「알 수 없음」(designer 규칙 1)', () {
    final m = row({'key': 'system.member.left', 'args': {'accountId': 'zzz'}});
    expect(systemText(m, accounts, ko), contains('알 수 없음'));
  });

  test('시스템 줄이 아니면 그리지 않는다(C2)', () {
    expect(systemText(row({'key': 'system.member.added', 'args': {'accountId': id}}, kind: MessageKind.user), accounts, en), isNull);
  });

  test('목록 밖 키·틀린 인자·긴 값·원시값 아닌 값은 그리지 않는다 — 본문으로(C3)', () {
    for (final bad in <Object?>[
      {'key': '__proto__', 'args': {}},
      {'key': 'system.member.added', 'args': {}},
      {'key': 'system.member.added', 'args': {'accountId': id, 'x': 1}},
      {'key': 'system.skill.proposed', 'args': {'slug': 'x' * 201}},
      {'key': 'system.skill.proposed', 'args': {'slug': <String>[]}},
      'x', null,
    ]) {
      expect(systemText(row(bad), accounts, en), isNull, reason: '$bad');
    }
    expect(displayBody(row(null), accounts, unknownMention: '@?', unknownAccount: '?', t: en), 'mira님이 채널에 추가되었습니다.');
  });

  test('제어·방향 바꿈 문자를 지운다(C4)', () {
    final out = systemText(row({'key': 'system.skill.proposed', 'args': {'slug': 'a\u202Eb\u2028c\u0085d\uFEFFe'}}), accounts, en)!;
    expect(out, isNot(matches(RegExp('[\u202E\u2028\u0085\uFEFF]'))));
  });

  test('값 안의 {자리표시자} 는 다시 풀리지 않는다 — 한 번에 바꾼다(security F1)', () {
    final m = row({'key': 'system.apiCall.doneGranted', 'args': {
      'connector': 'lab', 'method': 'GET', 'path': '/x/{granterId}', 'status': 200, 'granterId': id,
    }});
    final out = systemText(m, accounts, en)!;
    expect(out, contains('/x/{granterId}'));
    expect(out, endsWith('permission: mira (wrapper report)'));
  });

  test('막힘 사유 code 는 사전에 있는 것만 옮기고 모르면 글자 그대로(designer n5)', () {
    Map<String, Object?> tag(String code) =>
        {'key': 'system.apiBlocked', 'args': {'agentId': id, 'connector': 'lab', 'request': 'GET /x', 'code': code}};
    expect(systemText(row(tag('not_granted')), accounts, ko), endsWith('권한 없음'));
    expect(systemText(row(tag('not_granted')), accounts, en), endsWith('no permission'));
    expect(systemText(row(tag('weird_code')), accounts, ko), endsWith('weird_code'));
  });

  test('막힘 사유 사전이 en·ko 에 같은 code 로 있다', () {
    expect(ko.blockedWhy.keys.toSet(), en.blockedWhy.keys.toSet());
  });

  group('planStallText — 「멈춤?」 깨움 줄', () {
    final now = DateTime(2026, 11, 26, 17, 2);
    final since1 = DateTime(2026, 11, 26, 11, 2).toUtc().toIso8601String();
    final since2 = DateTime(2026, 11, 24, 16, 40).toUtc().toIso8601String();
    MessageRow stall(Map<String, Object?> over, {MessageKind kind = MessageKind.system}) => MessageRow(
          id: 'm1', seq: 1, channelId: 'c1', threadRootId: 'r1', authorId: id,
          body: '멈춤?: 본문', kind: kind,
          meta: {
            'planStall': {
              'stepIds': ['s34', 's69'], 'afterSec': 21600, 'managerId': id, 'more': 0,
              'steps': [
                {'id': 's34', 'title': 'J2 call args', 'assigneeId': id, 'since': since1},
                {'id': 's69', 'title': 'I2c work state', 'assigneeId': null, 'since': since2},
              ],
              ...over,
            },
          },
          createdAt: DateTime.utc(2026, 11, 26), editedAt: null, reactions: const [], attachments: const [], replyCount: null,
        );

    test('ko·en 으로 사유·단계(담당, 언제부터)·할 일 — 날짜가 다르면 날짜도', () {
      expect(planStallText(stall({}), accounts, ko, now: now)!.split('\n'), [
        '@mira 멈춤?: 6시간 넘게 신호(위임·턴·카드·예약·PR 감시)가 없는 ▶ 단계다.',
        '- s34 J2 call args (담당 mira, 11:02부터)',
        '- s69 I2c work state (담당 모름, 11-24 16:40부터)',
        ko.planStallWakeTail,
      ]);
      expect(planStallText(stall({}), accounts, en, now: now)!.split('\n'), [
        '@mira Stalled?: these ▶ steps have had no signal (delegation, turn, card, wake, PR watch) for over 6 hours.',
        '- s34 J2 call args (assignee mira, since 11:02)',
        '- s69 I2c work state (assignee unknown, since 11-24 16:40)',
        en.planStallWakeTail,
      ]);
    });

    test('넘친 수·모르는 계정·제목의 방향 바꿈 문자', () {
      final out = planStallText(stall({
        'more': 3, 'managerId': 'zzz',
        'steps': [{'id': 's1', 'title': 'a\u202eb', 'assigneeId': 'nope', 'since': since1}],
      }), accounts, en, now: now)!.split('\n');
      expect(out[0], startsWith('@${en.systemAccountUnknown} '));
      expect(out[1], '- s1 a b (assignee ${en.systemAccountUnknown}, since 11:02)');
      expect(out[2], '… and 3 more');
    });

    test('긴 제목은 앱 줄에서 60글자 안으로 줄이고 「…」를 붙인다 — 서로게이트 쌍을 가르지 않는다', () {
      final long = '가' * 58 + '😀😀😀';
      final out = planStallText(stall({
        'steps': [{'id': 's1', 'title': long, 'assigneeId': null, 'since': since1}],
      }), accounts, en, now: now)!.split('\n');
      expect(out[1], startsWith('- s1 ${'가' * 58}😀…'));
      expect(planStallTitleShort('가' * 60), '가' * 60);
      expect(planStallTitleShort('${'가' * 58} 나다'), '${'가' * 58}…');
    });

    test('시스템 줄이 아니거나 단계 목록이 없거나(옛 줄) 모양이 틀리면 null — 본문으로', () {
      expect(planStallText(stall({}, kind: MessageKind.user), accounts, en, now: now), isNull);
      expect(planStallText(stall({'steps': null}), accounts, en, now: now), isNull);
      expect(planStallText(stall({'steps': []}), accounts, en, now: now), isNull);
      expect(planStallText(stall({'more': -1}), accounts, en, now: now), isNull);
      expect(planStallText(stall({'afterSec': 'x'}), accounts, en, now: now), isNull);
      expect(planStallText(stall({'managerId': 7}), accounts, en, now: now), isNull);
      final ok = {'id': 's1', 'title': 't', 'assigneeId': null, 'since': since1};
      String? one(Object? step) => planStallText(stall({'steps': [step]}), accounts, en, now: now);
      expect(one(ok), isNotNull);
      expect(one({...ok, 'id': 'x1'}), isNull);
      expect(one({...ok, 'title': 'x' * 481}), isNull);
      expect(one({...ok, 'assigneeId': 3}), isNull);
      expect(one({...ok, 'since': 'nope'}), isNull);
      expect(planStallText(stall({'steps': List.filled(9, ok)}), accounts, en, now: now), isNull);
    });

    test('displayBody 가 같은 문장을 쓰고, 표지를 못 읽으면 본문이다', () {
      String shown(MessageRow m) => displayBody(m, accounts, unknownMention: '?', unknownAccount: '?', t: en);
      expect(shown(stall({})), contains('Stalled?: these ▶ steps'));
      expect(shown(stall({'steps': null})), '멈춤?: 본문');
    });
  });

  group('loopStallText — 목적 확인 멈춤 카드(s211)', () {
    MessageRow card(Object? tag) => MessageRow(
          id: 'm1', seq: 1, channelId: 'c1', threadRootId: 'r1', authorId: id,
          body: '⏸ 진전 없는 회차가 3번 이어져 서버가 다시 부르기를 멈췄다 — 목적: harkroom://message/9b99d57d-a99c-4653-b2a9-e202aceb9ae9 '
              '「긴 제목」 · [계속]을 고르면 다시 부르고, [목적 닫기]를 고르면 이 목적을 닫는다',
          kind: MessageKind.user,
          meta: {'kind': 'ask', 'loopStall': tag},
          createdAt: DateTime.utc(2026, 12, 1), editedAt: null, reactions: const [], attachments: const [], replyCount: null,
        );

    test('ko·en — 서버 주소·지시문 대신 담당·횟수·회차', () {
      final tag = {'workId': 'w1', 'round': 5, 'idle': 3};
      expect(loopStallText(card(tag), accounts, ko), '⏸ 목적 확인 멈춤\nmira 이 목적을 3번 확인했지만 바뀐 것이 없어 다시 부르기를 멈췄습니다(회차 5/20).');
      expect(loopStallText(card(tag), accounts, en),
          '⏸ Objective checks paused\nmira checked the objective 3 times with no change, so automatic re-checks are paused (round 5/20).');
      expect(displayBody(card(tag), accounts, unknownMention: '?', unknownAccount: '?', t: ko), isNot(contains('harkroom://')));
    });

    test('회차 상한 카드(cap)는 상한 문장으로 — 「바뀐 것 없음」이 아니다', () {
      final tag = {'workId': 'w1', 'round': 20, 'idle': 1, 'cap': true};
      expect(loopStallText(card(tag), accounts, ko), '⏸ 회차 상한 — 다시 부르기 멈춤\n사람의 새 글 없이 mira 담당을 20번 다시 불러 회차 상한에 닿았습니다. 진전이 있어도 여기서 멈춥니다.');
      expect(loopStallText(card(tag), accounts, en), startsWith('⏸ Round limit reached'));
      expect(LoopStall.read({'loopStall': {'workId': 'w1', 'round': 20, 'idle': 1, 'cap': 'yes'}})!.cap, isFalse);
    });

    test('표지 모양이 틀리면 null — 본문으로 물러난다', () {
      expect(loopStallText(card(null), accounts, ko), isNull);
      expect(loopStallText(card({'workId': 'w1', 'round': 0, 'idle': 3}), accounts, ko), isNull);
      expect(loopStallText(card({'workId': 7, 'round': 1, 'idle': 3}), accounts, ko), isNull);
      expect(loopStallText(card({'workId': 'w1', 'round': 1, 'idle': '3'}), accounts, ko), isNull);
    });
  });
}
