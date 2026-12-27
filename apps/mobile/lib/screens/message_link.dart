import 'dart:async';

import 'package:flutter/material.dart';

import '../api/api_error.dart';
import '../api/models.dart';
import '../i18n/i18n.dart';
import '../state/app_scope.dart';
import '../ui/states.dart';
import 'thread_screen.dart';
import 'tab_nav.dart';

/// 본문의 `harkroom://message/<id>` 를 눌렀을 때 **앱 안에서** 그 메시지로 간다.
///
/// 가는 곳은 늘 **스레드 화면**이다 — 답글이면 그 스레드, 최상위 글이면 그 글을 루트로 한 스레드.
/// 데스크톱은 최상위 글이면 채널 타임라인을 그 자리로 굴려 강조하지만, 모바일 채널 화면은 아직
/// 특정 자리로 가는 길(around 창)이 없다 — 채널만 열면 옛 글은 화면 밖에 있고 사람은 링크가
/// 안 된 줄 안다.
///
/// **그 줄로 굴려 강조한다**(2026-10-06). 전에는 화면만 열었다 — 스레드 화면은 최신 답글에서 시작하므로
/// 긴 스레드에서는 루트도 옛 답글도 화면 밖이었고, 옛 답글은 최신 페이지에 실리지도 않았다. 찾기 결과와
/// 같은 길([openMessageRow])로 간다: 강조할 줄과 그 seq 를 넘겨 스레드를 그 자리의 창으로 받는다.
///
/// 실패는 **반드시 보인다**(데스크톱 `openMessage` 와 같은 세 갈래·같은 말). 조용히 삼키면 사람은
/// 링크가 죽었다고 본다. 이 링크에는 커뮤니티가 적혀 있지 않다(shared `parseMessagePermalink` 주석) —
/// 다른 커뮤니티의 링크는 지금 서버에 없으므로 404 로 "없다"가 된다. 데스크톱과 같다.
Future<void> openMessageLink(BuildContext context, String messageId) async {
  // [다시 시도] 는 토스트가 남은 사이 화면이 닫힌 뒤에도 눌릴 수 있다.
  if (!context.mounted) return;
  final app = AppScope.read(context);
  final t = context.t;
  final navigator = Navigator.of(context);
  final row = await () async {
    try {
      return await app.locateMessage(messageId);
    } on ApiError catch (e) {
      if (context.mounted) {
        showFailureToast(
          context,
          e.status == 404
              ? t.messageLinkGone
              : e.status == 403
                  ? t.messageLinkForbidden
                  : t.messageLinkFailed,
          retry: e.status == 404 || e.status == 403 ? null : () => openMessageLink(context, messageId),
        );
      }
    } on Object {
      // 닿지 못했다 — 기다리면 나을 수 있으니 [다시 시도] 를 단다.
      if (context.mounted) {
        showFailureToast(context, t.messageLinkFailed, retry: () => openMessageLink(context, messageId));
      }
    }
    return null;
  }();
  if (row == null || !context.mounted) return;
  await _openRow(context, navigator, row, highlight: true);
}

/// 그 스레드를 **처음부터** 연다(강조 없이) — 링크 미리보기 시트의 「스레드 열기」.
Future<void> openMessageThread(BuildContext context, String channelId, String rootId) async {
  if (!context.mounted) return;
  final app = AppScope.read(context);
  final navigator = Navigator.of(context);
  await app.openChannel(channelId);
  if (!context.mounted) return;
  unawaited(openChannelScreen(context, channelId, navigator: navigator, (_) => ThreadScreen(channelId: channelId, rootId: rootId)));
}

/// 이미 손에 든 메시지로 간다(찾기 결과). [openMessageLink] 와 **같은 곳**으로 가되 메시지를
/// 다시 묻지 않는다 — 찾기 결과가 그 행을 통째로 실어 왔다. 최상위 글이면 [AppState.threadRoots]
/// 에 넣어 둔다: 채널에 아직 안 실린 옛 글이어도 스레드 화면이 루트를 바로 그린다
/// (`locateMessage` 가 링크 길에서 하는 것과 같다).
Future<void> openMessageRow(BuildContext context, MessageRow row) async {
  if (!context.mounted) return;
  final app = AppScope.read(context);
  if (row.threadRootId == null) app.threadRoots.putIfAbsent(row.id, () => row);
  await _openRow(context, Navigator.of(context), row, highlight: true);
}

Future<void> _openRow(BuildContext context, NavigatorState navigator, MessageRow row, {bool highlight = false}) async {
  final app = AppScope.read(context);
  await app.openChannel(row.channelId);
  if (!context.mounted) return;
  // 탭 안(스레드의 링크)이면 그 탭에, 찾기 화면이면 찾기를 걷고 그 채널의 탭에 민다.
  //
  // **미는 것까지만 기다린다**(스레드 ae5505cc). push 의 Future 는 그 화면이 닫힐 때 끝나는데, 본문 링크는
  // 이 Future 가 끝날 때까지 「이동 중」을 그린다 — 기다리면 다른 탭에 민 경우 돌아온 탭의 링크가 계속
  // 눌린 채로 남는다. 닫힌 뒤에 할 일은 부르는 쪽 누구에게도 없다.
  unawaited(openChannelScreen(context, row.channelId, navigator: navigator, (_) => ThreadScreen(
      channelId: row.channelId,
      rootId: row.threadRootId ?? row.id,
      highlightId: highlight ? row.id : null,
      highlightSeq: highlight ? row.seq : null,
    ),
  ));
}
