import 'package:flutter_test/flutter_test.dart';
import 'package:harkroom/ui/plain_text.dart';

// 데스크톱 lib/plainText.ts 와 같은 규칙이다.
void main() {
  test('보이는 글자가 하나도 없는 이름은 빈 이름이다', () {
    for (final blank in ['\u200c', '\u200d\u200d', '\u00ad', '\u3164', '\u2800\u00a0', '\u034f\ufe0f', '\u202e\u200b', ' ']) {
      expect(visibleLines(blank), '', reason: blank.codeUnits.toString());
    }
  });

  test('이모지를 잇는 문자는 지우지 않고, 보이지 않는 줄만 뺀다', () {
    expect(visibleLines('👩\u200d💻 점검'), '👩\u200d💻 점검');
    expect(visibleLines('\u3164\n배포\u202e 점검'), '배포 점검');
  });
}
