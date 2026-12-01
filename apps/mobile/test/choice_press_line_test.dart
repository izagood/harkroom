import 'package:flutter_test/flutter_test.dart';
import 'package:harkroom/api/models.dart';
import 'package:harkroom/screens/message_feed.dart';
import 'package:harkroom/screens/system_line.dart';

/// 선택지 A안 #6 — 에이전트 그림 누름 줄. 카드가 같은 목록에 보이면 내가 누른 줄은 감추고(카드 안 ✓ 가 대신한다),
/// 카드가 목록 밖이거나 남이 누른 줄은 남긴다. 남은 줄의 아이콘은 ✓ 다.

MessageRow _row(String id, String author, {String kind = 'user', String? pressed}) => MessageRow.fromJson({
      'id': id,
      'seq': 1,
      'channelId': 'c1',
      'threadRootId': 'root',
      'authorId': author,
      'body': pressed == null ? 'hi' : '「Go」',
      'kind': kind,
      'meta': pressed == null
          ? <String, Object?>{}
          : {
              'uiAction': {'messageId': pressed, 'componentId': 'b', 'label': 'Go', 'uiRev': 0},
              'i18n': {'key': 'uiAction.pressed', 'args': {'label': 'Go'}},
            },
      'createdAt': '2026-12-01T09:00:00Z',
    });

void main() {
  final card = _row('card', 'bot');
  final mine = _row('l1', 'me', kind: 'system', pressed: 'card');
  final theirs = _row('l2', 'other', kind: 'system', pressed: 'card');
  final offscreen = _row('l3', 'me', kind: 'system', pressed: 'far-card');

  test('카드가 보이면 내가 누른 줄만 감춘다', () {
    final rows = [card, mine, theirs, offscreen];
    final out = hideMyPressLinesUnderCards(rows, visibleIds: {for (final m in rows) m.id}, meId: 'me');
    expect(out.map((m) => m.id), ['card', 'l2', 'l3']);
  });

  test('나를 모르면 아무것도 감추지 않는다', () {
    final rows = [card, mine];
    expect(hideMyPressLinesUnderCards(rows, visibleIds: {'card', 'l1'}, meId: null), same(rows));
  });

  test('누름 줄의 아이콘은 ✓, 다른 기록 줄은 그대로', () {
    expect(systemRecordIcon(mine), '✓');
    expect(systemRecordIcon(_row('x', 'me', kind: 'system')), '•');
  });
}
