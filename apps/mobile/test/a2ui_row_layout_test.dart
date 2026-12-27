import 'dart:convert';
import 'dart:io';

import 'package:flutter_test/flutter_test.dart';
import 'package:harkroom/a2ui/a2ui_row_layout.dart';

/// Row 줄 나누기 — 데스크톱(TS `layoutA2uiRow`)과 같은 표(`cases.json` `rowLayout`)로 맞춘다.
void main() {
  final row = (jsonDecode(File('../../packages/shared/a2ui/cases.json').readAsStringSync()) as Map)['rowLayout'] as Map;

  test('간격·모바일 최소 폭이 표와 같다', () {
    expect(row['gap'], a2uiRowGap);
    final mobile = (row['minWidths'] as Map)['mobile'] as Map;
    expect({for (final e in mobile.entries) e.key: (e.value as num).toDouble()}, a2uiRowMinWidthsMobile);
  });

  final items = (row['items'] as List).cast<Map>();
  test('표가 비어 있지 않다', () => expect(items, isNotEmpty));
  for (final c in items) {
    test('rowLayout: ${c['name']}', () {
      final children = [
        for (final k in (c['children'] as List).cast<Map>())
          A2uiRowItem(
            min: (k['min'] as num).toDouble(),
            content: (k['content'] as num).toDouble(),
            weight: (k['weight'] as num?)?.toDouble(),
            full: k['full'] == true,
          ),
      ];
      final lines = layoutA2uiRow(children, (c['line'] as num).toDouble(),
          justify: (c['justify'] as String?) ?? 'start', gap: (row['gap'] as num).toDouble());
      expect([for (final l in lines) l.items], c['lines'], reason: 'lines');
      final widths = (c['widths'] as List).cast<List>();
      final xs = (c['xs'] as List).cast<List>();
      expect(lines.length, widths.length);
      for (var j = 0; j < lines.length; j++) {
        expect(lines[j].widths.length, widths[j].length);
        for (var k = 0; k < widths[j].length; k++) {
          expect(lines[j].widths[k], closeTo((widths[j][k] as num).toDouble(), 0.01), reason: 'width $j/$k');
          expect(lines[j].xs[k], closeTo((xs[j][k] as num).toDouble(), 0.01), reason: 'x $j/$k');
        }
      }
    });
  }
}
