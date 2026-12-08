import 'package:flutter_test/flutter_test.dart';
import 'package:harkroom/api/models.dart';
import 'package:harkroom/i18n/en.dart';
import 'package:harkroom/i18n/ko.dart';
import 'package:harkroom/screens/work_log.dart';

/// CL-9 N7 — 채팅 창 거르기·작업 로그 묶기 판정(데스크톱 `lib/workLog.ts` 와 같은 규칙).
MessageRow _m(String id, int seq, {String? lane, Map<String, Object?>? work, int minute = 0, String author = 'a', Map<String, Object?>? meta}) => MessageRow.fromJson({
      'id': id,
      'seq': seq,
      'channelId': 'c1',
      'threadRootId': id == 'root' ? null : 'root',
      'authorId': author,
      'meta': ?meta,
      'body': id,
      'kind': 'user',
      'lane': ?lane,
      'work': ?work,
      'createdAt': DateTime.utc(2026, 12, 1, 0, minute).toIso8601String(),
    });

void main() {
  test('chatFeed — work 칸만 빼고, 칸 없는 글·원글은 남긴다', () {
    final rows = [_m('root', 1, lane: 'work'), _m('a', 2, lane: 'human'), _m('b', 3, lane: 'work'), _m('c', 4)];
    expect(chatFeed(rows, rootId: 'root').map((m) => m.id), ['root', 'a', 'c']);
  });

  test('workLogKey — 계획 단계 > 위임 > 작업 행 > 일 없음 · 빈 문자열은 모름', () {
    expect(workLogKey(_m('x', 1, work: {'id': 'w', 'delegationId': 'd', 'planStepId': 's1'})), (kind: WorkLogKind.step, id: 's1'));
    expect(workLogKey(_m('x', 1, work: {'id': 'w', 'delegationId': 'd', 'planStepId': null})), (kind: WorkLogKind.delegation, id: 'd'));
    expect(workLogKey(_m('x', 1, work: {'id': 'w', 'delegationId': ''})), (kind: WorkLogKind.work, id: 'w'));
    expect(workLogKey(_m('x', 1)), (kind: WorkLogKind.none, id: null));
  });

  test('groupWorkLog — 최근에 움직인 일이 위, 일 없음은 맨 끝, 묶음 안은 seq 순, 원글·채팅 글은 뺀다', () {
    final rows = [
      _m('n1', 2, lane: 'work', minute: 50),
      _m('s2', 6, lane: 'work', work: {'planStepId': 's1'}, minute: 6),
      _m('d1', 4, lane: 'work', work: {'delegationId': 'd'}, minute: 10),
      _m('s1', 3, lane: 'work', work: {'planStepId': 's1'}, minute: 3),
      _m('h', 5, lane: 'human'),
      _m('root', 1, lane: 'work'),
    ];
    final g = groupWorkLog(rows, rootId: 'root');
    expect(g.map((x) => x.keyString), ['delegation:d', 'step:s1', 'none']);
    expect(g[1].rows.map((m) => m.id), ['s1', 's2']);
  });

  test('workLogAssignee — 피드 assigneeId > 위임 글 받는 이 > 위임 아닌 첫 글 작성자', () {
    final del = {'kind': 'delegation', 'delegation': {'to': ['forge', 'qa']}};
    expect(workLogAssignee([_m('a', 1, author: 'tm', meta: del), _m('b', 2, author: 'w', work: {'assigneeId': 'acc1'})]),
        (accountId: 'acc1', handle: null));
    expect(workLogAssignee([_m('a', 1, author: 'tm', meta: del), _m('b', 2, author: 'w')]), (accountId: null, handle: 'forge, qa'));
    expect(workLogAssignee([_m('b', 2, author: 'w')]), (accountId: 'w', handle: null));
  });

  test('workLogGroupTitle — id 대신 사람이 읽는 이름(데스크톱 GroupTitle 과 같은 문구)', () {
    final ko = StringsKo();
    final en = StringsEn();
    const step = (kind: WorkLogKind.step, id: 's7');
    const del = (kind: WorkLogKind.delegation, id: 'd1a2b3c4-0000');
    const work = (kind: WorkLogKind.work, id: 'w9f8e7d6-0000');
    expect(workLogGroupTitle(ko, step, stepTitle: '모바일 작업 로그'), 's7 · 모바일 작업 로그');
    expect(workLogGroupTitle(ko, step), '계획 단계 s7');
    expect(workLogGroupTitle(ko, del, who: 'forge', firstLine: '검토 부탁해'), 'forge에게 위임 · 검토 부탁해');
    expect(workLogGroupTitle(ko, del), '위임');
    expect(workLogGroupTitle(en, work, who: 'forge'), "forge's work");
    expect(workLogGroupTitle(en, work, firstLine: 'hi'), 'Work · hi');
    expect(workLogGroupTitle(ko, (kind: WorkLogKind.none, id: null)), '어느 일인지 모르는 글');
    for (final title in [workLogGroupTitle(ko, del, who: 'x'), workLogGroupTitle(en, work, who: 'x')]) {
      expect(title, isNot(contains('d1a2b3c4')));
      expect(title, isNot(contains('w9f8e7d6')));
    }
  });

  test('workLogFirstLine — 빈 줄 건너뛰고 60자에서 자른다', () {
    expect(workLogFirstLine('\n  첫 줄 \n둘째'), '첫 줄');
    expect(workLogFirstLine('x' * 70), '${'x' * 60}…');
  });
}
