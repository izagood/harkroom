/// R5 카드 통합 B의 기능 깃발. **Q4부터 기본은 켜짐** — 서버 `cardUi` 가 없거나 틀리면 그래도 옛 카드다(B6).
///
/// 빌드 때 `--dart-define=HARKROOM_CARD_UI_B=false` 로 끈다(옛 카드·옛 그림). 시험은 [CardUiFlags.cardUiB] 를 직접 바꾸고 되돌린다.
library;

import 'package:flutter/foundation.dart';

abstract final class CardUiFlags {
  static const bool defaultCardUiB = bool.fromEnvironment('HARKROOM_CARD_UI_B', defaultValue: true);

  /// 켜지면: 서버 카드(`cardUi`)를 B 틀로 그리고, 에이전트 그림의 버튼을 ui-action 으로 보낸다.
  static final ValueNotifier<bool> cardUiB = ValueNotifier<bool>(defaultCardUiB);
}
