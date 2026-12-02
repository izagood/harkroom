import 'package:flutter/material.dart';
import 'package:flutter/rendering.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:harkroom/a2ui/a2ui_view.dart';
import 'package:harkroom/i18n/i18n.dart';
import 'package:harkroom/theme.dart';

/// 표 머리 줄 손질(12-02 designer iOS nit) — ① 머리 칸은 세로 가운데 ② 값이 모두 숫자인 열은 머리도 오른쪽.
Widget _host(Widget child, {double width = 250}) => MaterialApp(
      theme: harkroomTheme(Brightness.light),
      home: I18n(
        strings: stringsFor('en'),
        child: Scaffold(body: Align(alignment: Alignment.topLeft, child: SizedBox(width: width, child: child))),
      ),
    );

const _c = {
  'id': 'tb',
  'component': 'Table',
  'columns': ['PR', 'a long header that has to wrap onto more than one line', 'CI'],
  'rows': [
    ['#1', 'text', 1234567],
    ['#2', 'more text', 7],
  ],
};

void main() {
  testWidgets('머리 칸은 세로 가운데 — 긴 머리가 줄바꿈돼 줄이 높아져도 짧은 머리가 위로 붙지 않는다', (tester) async {
    await tester.binding.setSurfaceSize(const Size(375, 800));
    addTearDown(() => tester.binding.setSurfaceSize(null));
    await tester.pumpWidget(_host(const A2uiTable(c: _c)));
    expect(tester.takeException(), isNull);
    final short = tester.getRect(find.byKey(const Key('a2ui-th-tb-0')));
    final tall = tester.getRect(find.byKey(const Key('a2ui-th-tb-1')));
    expect(tall.height, greaterThan(short.height * 1.5)); // 시험 전제: 긴 머리가 실제로 줄바꿈됐다
    expect((short.center.dy - tall.center.dy).abs(), lessThan(1.0));
    expect((tester.getRect(find.byKey(const Key('a2ui-th-tb-2'))).center.dy - tall.center.dy).abs(), lessThan(1.0));
  });

  testWidgets('값이 모두 숫자인 열은 머리도 오른쪽, 글 열 머리는 왼쪽', (tester) async {
    await tester.pumpWidget(_host(const A2uiTable(c: _c), width: 600));
    expect(tester.takeException(), isNull);
    // 글자가 실제로 그려진 가로 범위(상자 폭이 아니라) — 상자가 칸을 꽉 채워도 글자는 왼쪽에 있을 수 있다.
    (double, double) glyphs(String key) {
      final f = find.byKey(Key(key));
      final rp = tester.renderObject<RenderParagraph>(f);
      final left = tester.getRect(f).left;
      final n = rp.text.toPlainText().length;
      return (
        left + rp.getOffsetForCaret(const TextPosition(offset: 0), Rect.zero).dx,
        left + rp.getOffsetForCaret(TextPosition(offset: n), Rect.zero).dx,
      );
    }
    final (_, numHeadRight) = glyphs('a2ui-th-tb-2');
    final (_, numCellRight) = glyphs('a2ui-td-tb-0-2');
    expect((numHeadRight - numCellRight).abs(), lessThan(1.0)); // 「CI」 끝이 긴 숫자 끝과 같은 오른쪽 선
    final (txtHeadLeft, _) = glyphs('a2ui-th-tb-0');
    final (txtCellLeft, _) = glyphs('a2ui-td-tb-0-0');
    expect((txtHeadLeft - txtCellLeft).abs(), lessThan(1.0));
  });

  testWidgets('숫자와 글이 섞인 열은 머리를 왼쪽에 둔다', (tester) async {
    const mixed = {
      'id': 'mx',
      'component': 'Table',
      'columns': ['name', 'nnnnnnnnnnnn'],
      'rows': [
        ['a', 1],
        ['b', 'n/a'],
      ],
    };
    await tester.pumpWidget(_host(const A2uiTable(c: mixed), width: 600));
    final f = find.byKey(const Key('a2ui-th-mx-1'));
    final rp = tester.renderObject<RenderParagraph>(f);
    final cell = tester.getRect(find.byKey(const Key('a2ui-td-mx-1-1')));
    final headLeft = tester.getRect(f).left + rp.getOffsetForCaret(const TextPosition(offset: 0), Rect.zero).dx;
    expect(headLeft, lessThanOrEqualTo(cell.left + 1));
  });

  testWidgets('넘친 표에서도 숫자 열 머리는 최소 폭까지 한 줄 — 숫자 폭에 맞춰 접히지 않는다(designer iOS n2)', (tester) async {
    const wide = {
      'id': 'ov',
      'component': 'Table',
      'columns': ['name', 'description of the change', 'n (K)', 'owner', 'notes about it'],
      'rows': [
        ['alpha', 'a long description that wants a lot of room in the card', 7, 'someone', 'more words here too'],
        ['beta', 'another long description that wants room', 12, 'other', 'and more words'],
      ],
    };
    await tester.binding.setSurfaceSize(const Size(375, 800));
    addTearDown(() => tester.binding.setSurfaceSize(null));
    await tester.pumpWidget(_host(const A2uiTable(c: wide), width: 343));
    await tester.pump();
    expect(tester.takeException(), isNull);
    // 시험 전제: 표가 카드 폭을 넘쳐 가장 좁은 폭으로 놓였다(가로로 민다).
    expect(find.byKey(const Key('a2ui-table-overflow-ov')), findsOneWidget);
    final one = tester.getRect(find.byKey(const Key('a2ui-th-ov-0'))).height;
    final numHead = tester.getRect(find.byKey(const Key('a2ui-th-ov-2'))).height;
    expect(numHead, lessThan(one * 1.5)); // 「n (K)」 가 한 줄(시험 글꼴은 글자마다 폭이 같아 짧은 머리로 본다)
  });
  // 숫자 열 머리 폭(12-02 designer n1) — 넘친 표의 숫자 열 최소 폭은 머리 한 줄 폭을 96~140 으로 자른 값.
  // 시험 글꼴은 글자마다 폭이 같아(한글 「응답 시간(밀리초)」 는 10글자 × 글꼴 크기라 실기기보다 넓다) 같은 폭대의 라틴 머리로 잰다.
  Map<String, Object> overflowing(String id, String numHead) => {
        'id': id,
        'component': 'Table',
        'columns': ['name', 'description of the change', numHead, 'owner', 'notes about it'],
        'rows': [
          ['alpha', 'a long description that wants a lot of room in the card', 7, 'someone', 'more words here too'],
          ['beta', 'another long description that wants room', 12, 'other', 'and more words'],
        ],
      };
  // 머리 글자를 한 줄로 놓을 때의 칸 폭(좌우 여백 8+8 포함).
  double oneLine(WidgetTester tester, String key) =>
      tester.renderObject<RenderParagraph>(find.byKey(Key(key))).getMaxIntrinsicWidth(double.infinity) + 16;

  testWidgets('넘친 표에서 숫자 열 머리 한 줄 폭이 96~140 이면 한 줄로 선다(「응답 시간(밀리초)」 꼴)', (tester) async {
    await tester.binding.setSurfaceSize(const Size(375, 800));
    addTearDown(() => tester.binding.setSurfaceSize(null));
    await tester.pumpWidget(_host(A2uiTable(c: overflowing('rt', 'resp (ms)')), width: 343));
    await tester.pump();
    expect(tester.takeException(), isNull);
    expect(find.byKey(const Key('a2ui-table-overflow-rt')), findsOneWidget); // 전제: 가장 좁은 폭으로 놓였다
    final w = oneLine(tester, 'a2ui-th-rt-2');
    expect(w, inExclusiveRange(96, 140)); // 전제: 글 열 최소(96)로는 접히던 폭대
    final one = tester.getRect(find.byKey(const Key('a2ui-th-rt-0'))).height;
    expect(tester.getRect(find.byKey(const Key('a2ui-th-rt-2'))).height, lessThan(one * 1.5));
  });

  testWidgets('넘친 표에서 숫자 열 머리 한 줄 폭이 140 을 넘으면 140 안에서 접힌다', (tester) async {
    await tester.binding.setSurfaceSize(const Size(375, 800));
    addTearDown(() => tester.binding.setSurfaceSize(null));
    await tester.pumpWidget(_host(A2uiTable(c: overflowing('lg', 'response time in ms')), width: 343));
    await tester.pump();
    expect(tester.takeException(), isNull);
    expect(find.byKey(const Key('a2ui-table-overflow-lg')), findsOneWidget);
    expect(oneLine(tester, 'a2ui-th-lg-2'), greaterThan(140)); // 전제
    final head = tester.getRect(find.byKey(const Key('a2ui-th-lg-2')));
    final one = tester.getRect(find.byKey(const Key('a2ui-th-lg-0'))).height;
    expect(head.height, greaterThan(one * 1.5)); // 접혔다
    expect(head.width + 16, lessThanOrEqualTo(140.5)); // 열이 140 을 넘어 넓어지지 않았다
  });
}
