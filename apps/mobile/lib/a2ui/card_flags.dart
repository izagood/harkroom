/// R5 카드 통합 B(Q3 모바일)의 기능 깃발. **기본은 꺼짐** — 꺼져 있으면 화면은 이 PR 전과 같다(옛 카드·옛 그림).
///
/// 빌드 때 `--dart-define=HARKROOM_CARD_UI_B=true` 로 켠다. 시험은 [CardUiFlags.cardUiB] 를 직접 바꾸고 되돌린다.
library;

import 'package:flutter/foundation.dart';

abstract final class CardUiFlags {
  static const bool defaultCardUiB = bool.fromEnvironment('HARKROOM_CARD_UI_B');

  /// 켜지면: 서버 카드(`cardUi`)를 B 틀로 그리고, 에이전트 그림의 버튼을 ui-action 으로 보낸다.
  static final ValueNotifier<bool> cardUiB = ValueNotifier<bool>(defaultCardUiB);
}
