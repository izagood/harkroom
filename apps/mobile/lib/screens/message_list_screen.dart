import 'dart:math';

import 'package:flutter/material.dart';

import '../a2ui/card_ui_view.dart';
import '../api/agent_meta.dart';
import '../api/ask.dart';
import '../api/models.dart';
import '../api/owner_ask.dart';
import '../api/setting_ask.dart';
import '../i18n/i18n.dart';
import '../i18n/system_text.dart';
import '../mention/sticky.dart';
import '../state/app_scope.dart';
import '../state/app_state.dart';
import '../ui/parts.dart';
import '../ui/states.dart';
import '../ui/status_bar_scroll.dart';
import '../ui/tokens.dart';
import 'channel_manage.dart';
import 'agent_model.dart';
import 'agent_rows.dart';
import 'ask_bundle_card.dart';
import 'ask_card.dart';
import 'owner_ask_card.dart';
import 'setting_ask_card.dart';
import 'composer_attachments.dart';
import 'feed_pin.dart';
import 'mention_button.dart';
import 'message_feed.dart';
import 'message_tile.dart';
import 'search_screen.dart';
import 'thread_screen.dart';
import 'channel_elsewhere.dart';
import 'attachments.dart';

/// 한 채널의 말들 + 작성칸. P0 의 마지막 화면이다.
///
/// **스레드는 아직 열지 않는다**(P1). 지금은 채널의 흐름을 한 줄로 보여 주고, 답글이
/// 달린 루트에는 그 사실만 표시한다 — 없는 화면으로 들어가는 문을 그리지 않는다.
class MessageListScreen extends StatefulWidget {
  const MessageListScreen({super.key, required this.channelId});

  final String channelId;

  @override
  State<MessageListScreen> createState() => _MessageListScreenState();
}

class _MessageListScreenState extends State<MessageListScreen> {
  final _composer = TextEditingController();
  /// @ 버튼이 칸에 포커스를 주려고 쥔다.
  final _composerFocus = FocusNode();
  final _scroll = ScrollController();
  bool _sending = false;
  /// 작성칸 모델 칩으로 고른 값(서버 079). 보내면 비운다(결정 12).
  Map<String, ModelPick> _picks = const {};

  /// 「↓ 최신 메시지」 알약과 보던 줄 고정이 보는 자리 — 스레드 화면과 같은 코드다.
  late final _pin = FeedPin(_scroll, rebuild: setState);

  @override
  void initState() {
    super.initState();
    _scroll.addListener(_maybeLoadOlder);
    // 쓰던 글(D8)을 되살리고, 칠 때마다 적어 둔다. 커뮤니티 key 는 **지금** 쥔다 — 옮긴 뒤 이 화면이
    // 닫혀도 글은 이 커뮤니티 자리에 남는다.
    final app = AppScope.read(context);
    _community = app.activeKey;
    _composer.text = app.draftFor(widget.channelId);
    _composer.addListener(_keepDraft);
  }

  String? _community;

  void _keepDraft() {
    final c = _community;
    if (c != null) AppScope.read(context).saveDraft(c, widget.channelId, _composer.text);
  }

  /// 목록 **맨 위**(reverse 라 끝)에 가까워지면 이전 페이지를 받는다. 데스크탑 `ChannelPane` 의
  /// `maybeLoadOlder` 와 같은 일이다 — 없으면 첫 페이지 밖의 말은 영영 볼 수 없다.
  void _maybeLoadOlder() {
    if (!_scroll.hasClients) return;
    if (!shouldPrefetchOlder(_scroll.position)) return;
    // 듣는 자리는 빌드 밖이라 `context.app`(구독)을 부르지 않는다.
    AppScope.read(context).loadOlder(widget.channelId);
  }

  @override
  void dispose() {
    _scroll.removeListener(_maybeLoadOlder);
    _pin.dispose();
    _composer.removeListener(_keepDraft);
    _composer.dispose();
    _composerFocus.dispose();
    _scroll.dispose();
    super.dispose();
  }

  /// 이 화면에서 펼친 지난 줄 묶음(첫 행 id). 화면을 떠나면 다시 접힌다.
  final Set<String> _openPastRuns = {};

  Widget _feedRow(BuildContext context, FeedItem item) => item is FeedPastRun
      ? buildPastRun(
          context,
          item,
          open: _openPastRuns.contains(item.key),
          onToggle: () => setState(() {
            if (!_openPastRuns.remove(item.key)) _openPastRuns.add(item.key);
          }),
        )
      : buildFeedItem(
        context,
        item,
        // 채널에 올라온 답글(alsoInChannel)은 그 원글의 스레드로 간다.
        onOpenThread: (m) => Navigator.of(context).push(
          MaterialPageRoute<void>(
            builder: (_) => ThreadScreen(
              channelId: widget.channelId,
              rootId: m.threadRootId ?? m.id,
            ),
          ),
        ),
        onReplyInThread: (m) => Navigator.of(context).push(
          MaterialPageRoute<void>(
            builder: (_) => ThreadScreen(
              channelId: widget.channelId,
              rootId: m.id,
              focusComposer: true,
            ),
          ),
        ),
      );

  Future<void> _send() async {
    final text = _composer.text.trim();
    if (text.isEmpty || _sending) return;
    final app = context.app;
    // 첨부가 올라가는 중이면 **비우지 않고 멈춘다**(버튼도 잠겨 있다) — 전에는 비운 뒤에
    // 보내기가 조용히 멈춰 친 글이 사라졌다.
    if (app.isUploading(widget.channelId)) return;
    setState(() => _sending = true);
    // **먼저 비운다.** 보내는 동안 글자가 남아 있으면 사람은 안 갔다고 생각하고 다시
    // 누른다. 못 보낸 말은 작성칸이 아니라 목록 안에 "보내지 못했다"로 남는다.
    _composer.clear();
    _pin.revealOwnSend();
    final picks = _picks;
    setState(() => _picks = const {});
    // **자동·고정 멘션은 보내는 순간 본문에 들어간다**(데스크탑 `Composer.tsx` 의 `send` 와 같다).
    // 서버는 본문의 멘션만 읽으므로, 붙이지 않으면 한 번 부른 에이전트가 다음 줄에 깨지 않는다.
    // 모델 지정도 붙인 본문으로 센다 — 친 글로 세면 고정으로 부른 상대의 지정이 빠진다.
    final body = withStickyMentions(text, app.composerPrefix(widget.channelId, widget.channelId));
    try {
      final went = await app.send(
        widget.channelId,
        body,
        agentModels: picksForBody(picks, body, app.accounts.values),
      );
      // 이번에 부른 상대는 다음 줄부터 고정이다. 고정에 더하는 것은 **사람이 친 글**에서 —
      // 접두는 이미 고정된 것이다.
      if (went) {
        app.keepStickyMentions(widget.channelId, text);
        // 이번만 뺀 자동 멘션은 이 글로 끝이다 — 다음 글에는 다시 붙는다.
        app.clearAutoSkips(widget.channelId);
      }
      // 못 보냈으면(첨부가 올라가는 중) 친 글과 고른 모델을 작성칸에 되돌린다.
      if (!went && mounted) {
        if (_composer.text.isEmpty) _composer.text = text;
        setState(() => _picks = picks);
      }
    } finally {
      if (mounted) setState(() => _sending = false);
    }
  }

  @override
  Widget build(BuildContext context) {
    final t = context.t;
    final app = context.app;
    final all = app.messages[widget.channelId] ?? const <MessageRow>[];
    // `progress`·`wake` 는 말풍선이 아니다(서버가 `kind` 로 이미 갈라 준다). P0 에서는
    // 그것들을 **그리지 않는다** — 상태 줄·대기 줄은 P2 의 일이고, 그 전까지 말풍선으로
    // 흘리면 채널이 진행 로그로 덮인다.
    // **이제 전부 그린다.** P1 까지는 `progress`·`wake` 를 버렸는데, 그러면 오래 도는
    // 스레드가 조용해 보였다 — 진행은 한 줄로 접히고 대기는 대기 줄이 된다.
    final feedRows = all.where((m) => m.inChannelFeed).toList(growable: false);
    final feed = foldPastRuns(buildFeed(feedRows), DateTime.now().toUtc());
    final failed = app.failedSends[widget.channelId] ?? const <FailedSend>[];
    final load = app.channelLoad[widget.channelId];
    // 빌드 중에 적어도 되는 값이다(그리기에만 쓴다).
    if (load == LoadState.loaded) _pin.markSeen(feedRows.map((m) => m.seq));
    final jumpNew = countNewSince(feedRows, _pin.seenSeq, app.me?.id);
    // 본 뒤에 온 줄은 기준 아래로 — 보던 줄이 밀리지 않는다([FeedPin]). 그때는 못 보낸 말도 아래 끝으로 간다.
    final firstNew = _pin.firstNew(feed);
    final olderFeed = feed.sublist(0, firstNew);
    final newFeed = feed.sublist(firstNew);
    final olderFailed = newFeed.isEmpty ? failed : const <FailedSend>[];
    // 맨 아래가 보이면 숨긴다. 한 화면 안이어도 새 말이 오면 띄운다 — 맨 아래는 안 보이는 자리다.
    final showJump = load == LoadState.loaded && !_pin.atBottom && (_pin.far || jumpNew > 0);
    final top = feedTopOf(app, widget.channelId);
    // `firstOrNull` 은 `package:collection` 것이다. 의존성 하나를 이것 때문에 들이지
    // 않는다 — 채널이 목록에서 사라지는 경우(다른 기기에서 나갔다)가 있으므로 null 은
    // 정상이고, 그때 제목은 빈 줄로 둔다.
    ChannelRow? channel;
    for (final c in app.channels) {
      if (c.id == widget.channelId) {
        channel = c;
        break;
      }
    }

    final label = channelLabel(channel);
    return ChannelElsewhere(channelId: widget.channelId, child: StatusBarScroll(controller: _scroll, child: GallerySource(
      // 크게 보기에서 넘겨 볼 그림의 범위(그림 넘겨 보기 사양 1·5).
      messages: () => (app.messages[widget.channelId] ?? const <MessageRow>[]).where((m) => m.inChannelFeed).toList(),
      child: Scaffold(
      // 반투명 머리(D3) — 피드가 그 밑으로 흐른다.
      extendBodyBehindAppBar: true,
      // 개정판 3.3: 왼쪽 정렬 "# task" + 부제(주제). 주제가 없으면 한 줄.
      appBar: GlassAppBar(bar: AppBar(
        // 채널이면 제목 옆 ⌄ — 누르면 채널 정보(designer c2). DM 은 ⌄ 도 탭도 없다.
        title: channel != null && !channel.isDm
            ? ChannelTitleButton(channel: channel)
            : ScreenTitle(title: label, subtitle: channel?.topic),
        // 머리 돋보기 → **이 채널** 범위로 연다(데스크톱 채널 머리 버튼과 같은 물음).
        actions: [
          SearchButton(key: const Key('channel-search'), scope: SearchScope.channel, channelId: widget.channelId),
          const SizedBox(width: 4),
        ],
      )),
      // 토스트를 작성칸 위로 올린다(states.dart ComposerScope).
      // 위는 [GlassBody] 가 맡는다 — SafeArea 가 위를 먹으면 피드가 머리 밑으로 흐르지 못한다.
      body: ComposerScope(child: SafeArea(
        top: false,
        child: Column(
          children: [
            Expanded(
              child: Stack(
              fit: StackFit.expand,
              children: [
              GlassBody(
                header: const ConnectionBand(),
                builder: (context, inset) => FeedKeyboardDismiss(child: switch (load) {
                // 아직 판정 전(열자마자)도 읽는 중으로 본다 — 그 한 프레임에 "비어 있다"가
                // 스쳐 지나가면 사람은 빈 채널로 읽는다.
                null || LoadState.loading => Padding(padding: EdgeInsets.only(top: inset), child: const LoadingSkeleton()),
                LoadState.failed => FailedState(
                    title: t.messagesLoadFailed,
                    cause: app.failures[widget.channelId] ?? LoadFailure.network,
                    onRetry: () => app.openChannel(widget.channelId),
                  ),
                LoadState.loaded => feed.isEmpty && failed.isEmpty
                  ? Padding(padding: EdgeInsets.only(top: inset), child: EmptyState(title: t.messagesEmpty, hint: t.messagesEmptyHint))
                  // **아래에서부터 쌓는다**(`reverse`). 위에서부터면 채널을 열었을 때 불러온
                  // 첫 페이지 중 **가장 오래된 것**이 보이고, 새 말은 화면 밖 아래로 붙는다 —
                  // 채팅에서 사람이 보려는 것은 늘 맨 아래다. 짧은 시험 목록에서는 한 화면에
                  // 다 들어가서 드러나지 않았다.
                  : NotificationListener<Notification>(
                      onNotification: _pin.onNotification,
                      child: feedScrollView(
                      key: const Key('channel-feed'),
                      controller: _scroll,
                      // 위 여백 = 머리 + 띠 — 맨 위(가장 옛 줄)까지 굴려도 머리에 가리지 않는다.
                      padding: EdgeInsets.only(top: 8 + inset, bottom: 8),
                      // 못 보낸 말이 **맨 아래**(reverse 라 앞쪽)에 선다 — 보낸 자리다. 맨 위(끝)에는
                      // 회전자·"다시 시도"·채널 시작 중 하나를 둔다([FeedTop]).
                      dividerLabel: t.channelNewDivider,
                      older: SliverList.builder(
                        itemCount: olderFeed.length + olderFailed.length + (top == null ? 0 : 1),
                        // 키로 줄을 다시 찾는다 — 새 글이 붙어 번호가 밀려도 같은 줄의 상태가 산다.
                        findChildIndexCallback: feedIndexByKey(
                          olderFeed,
                          (j) => olderFailed.length + (olderFeed.length - 1 - j),
                        ),
                        itemBuilder: (context, i) => i == olderFeed.length + olderFailed.length
                            ? FeedTopRow(
                                top: top!,
                                channelName: channel?.name ?? '',
                                onRetry: () => app.retryOlder(widget.channelId),
                              )
                            : i < olderFailed.length
                                ? FailedSendRow(item: olderFailed[olderFailed.length - 1 - i])
                                : _feedRow(context, olderFeed[olderFeed.length - 1 - (i - olderFailed.length)]),
                      ),
                      below: newFeed.isEmpty
                          ? null
                          : SliverList.builder(
                              itemCount: newFeed.length + failed.length,
                              findChildIndexCallback: feedIndexByKey(newFeed, (j) => j),
                              itemBuilder: (context, i) => i < newFeed.length
                                  ? _feedRow(context, newFeed[i])
                                  : FailedSendRow(item: failed[i - newFeed.length]),
                            ),
                    )),
              })),
              // 작성칸 위 오른쪽에 뜬다 — 목록 위에만 겹치고 작성칸은 가리지 않는다(스레드와 같은 자리).
              if (showJump)
                Positioned(
                  right: 16,
                  bottom: 12,
                  child: FeedJumpPill(channel: true, newCount: jumpNew, onTap: () => jumpFeedToBottom(_scroll)),
                ),
              ],
              ),
            ),
            MentionModelBar(
              controller: _composer,
              picks: _picks,
              channelId: widget.channelId,
              composerKey: widget.channelId,
              onPicksChanged: (next) => setState(() => _picks = next),
            ),
            ComposerAttachments(composerKey: widget.channelId),
            // 떠 있는 알약(D5). 구분선 대신 그림자가 피드와 가른다.
            ComposerPill(
              child: Row(
                crossAxisAlignment: CrossAxisAlignment.end,
                children: [
                  AttachButton(composerKey: widget.channelId),
                  MentionButton(
                    controller: _composer,
                    focusNode: _composerFocus,
                    onInserted: () => setState(() {}),
                  ),
                  Expanded(
                    // 줄이 늘면 키보드 위 남은 높이의 40% 까지 위로 자란다([composerField]).
                    child: composerField(
                      key: const Key('composer'),
                      context: context,
                      controller: _composer,
                      focusNode: _composerFocus,
                      // 글자가 바뀔 때마다 후보를 다시 세운다. 커서만 움직여도 바뀌므로
                      // `onChanged` 로는 모자라지만, 그 경우는 다음 입력에 따라잡힌다.
                      onChanged: (_) => setState(() {}),
                      decoration: composerDecoration(
                        context,
                        t.composerHint.replaceAll('{name}', label),
                      ),
                    ),
                  ),
                  SendButton(
                    key: const Key('composer-send'),
                    composerKey: widget.channelId,
                    busy: _sending,
                    empty: SendButton.nothingToSend(_composer.text),
                    onPressed: _send,
                  ),
                ],
              ),
            ),
          ],
        ),
      )),
    ))));
  }
}

/// 줄 하나를 그린다. **채널 화면과 스레드 화면이 같은 함수를 쓴다** — 갈라지면 같은
/// 메시지가 두 화면에서 다르게 보인다.
Widget buildFeedItem(
  BuildContext context,
  FeedItem item, {
  void Function(MessageRow)? onOpenThread,
  void Function(MessageRow)? onReplyInThread,
  Widget Function(Widget row)? mark,
}) {
  if (item is FeedProgressRun) return ProgressRow(key: feedItemKey(item), item: item);
  final feed = item as FeedMessage;
  final m = feed.message;

  final wake = WakeMeta.read(m.meta);
  // 깨움은 사람의 말이 아니다 — 줄이 아니라 대기 줄로 둔다.
  Widget row;
  if (wake != null) {
    row = WakeRow(message: m, wake: wake);
  } else if (m.isServerLine) {
    row = ServerLineRow(message: m);
  } else {
    // 판정 순서가 있다: `meta` 가 아는 모양이면 카드를 **덧붙이고**, 아니면 본문만.
    // 카드는 줄을 대신하지 않는다 — 대신하면 무엇을 묻는지와 누가 묻는지가 사라졌다.
    final ask = AskMeta.read(m.meta);
    final bundle = ask == null ? AskBundleMeta.read(m.meta) : null;
    final report = ask == null && bundle == null ? ReportMeta.read(m.meta) : null;
    final failure = ask == null && bundle == null && report == null ? FailureMeta.read(m.meta) : null;
    // R5 카드 통합 B: 서버 카드 그림이 그 층 검사를 지나면 B 틀, 아니면 아래 옛 카드(B6).
    final ownerAsk = OwnerAsk.read(m.meta);
    final settingAsk = SettingAsk.read(m.meta);
    final Widget? card = ownerAsk != null
        ? OwnerAskCard(message: m, ask: ownerAsk)
        : settingAsk != null
        ? SettingAskCard(message: m, ask: settingAsk)
        : serverCardEntry(m) ??
        (ask != null
        ? AskCard(message: m, ask: ask)
        : bundle != null
            ? AskBundleCard(message: m, bundle: bundle)
            : report != null
            ? ReportCard(message: m, report: report)
            : failure != null && turnPickStopText(m, context.app.accounts, context.t) == null
                ? FailureCard(message: m, failure: failure)
                : null);
    row = MessageTile(
      message: m,
      continued: feed.continued,
      card: card,
      onOpenThread: onOpenThread == null ? null : () => onOpenThread(m),
      // 「스레드에서 답글」은 **최상위 글**에만 — 답글(채널에 올라온 것 포함)은 이미 어느 스레드의 말이다.
      onReplyInThread: onReplyInThread == null || m.threadRootId != null ? null : () => onReplyInThread(m),
    );
  }
  // 찾은 줄 강조(`mark`)는 **줄에만** 씌운다 — 날짜 구분선까지 감싸면 구분선이 함께 번쩍여
  // 무엇을 찾았는지가 흐려진다(designer 찾기 F2 n1).
  if (mark != null) row = mark(row);
  // 줄의 겉에 메시지 id 키를 단다([feedItemKey]) — 자리가 밀려도 같은 줄로 남아 카드 상태가 산다.
  return KeyedSubtree(
    key: feedItemKey(item),
    child: !feed.dayBreak
        ? row
        : Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [DayDivider(at: m.createdAt), row],
          ),
  );
}

/// 지난 예약·확인 묶음. 접혔으면 머리 줄 하나, 펼쳤으면 그 아래 왼쪽 선 안에 원래 줄들이 선다.
/// [mark] 는 찾은 줄 강조처럼 화면이 대기 줄에 덧씌우는 것이다.
Widget buildPastRun(
  BuildContext context,
  FeedPastRun run, {
  required bool open,
  required VoidCallback onToggle,
  Widget Function(String messageId, Widget row)? mark,
}) {
  Widget inner(FeedItem it) {
    if (it is FeedProgressRun) return ProgressRow(item: it, inRun: true);
    final m = (it as FeedMessage).message;
    final row = WakeRow(message: m, wake: WakeMeta.read(m.meta)!, inRun: true);
    return mark == null ? row : mark(m.id, row);
  }

  final first = run.items.first;
  return Column(
    key: feedItemKey(run),
    crossAxisAlignment: CrossAxisAlignment.stretch,
    children: [
      if (first is FeedMessage && first.dayBreak) DayDivider(at: first.message.createdAt),
      PastRunRow(run: run, open: open, onToggle: onToggle),
      if (open)
        Container(
          margin: const EdgeInsets.only(left: HarkroomSize.gutter),
          decoration: BoxDecoration(border: Border(left: BorderSide(color: context.tokens.border, width: 2))),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [for (final it in run.items) inner(it)],
          ),
        ),
    ],
  );
}

/// 채널 목록 맨 위에 서는 한 줄. 셋 중 하나이거나 없다.
enum FeedTop {
  /// 이전 페이지를 받는 중 — 작은 회전자.
  loading,

  /// 이전 페이지를 못 받았다 — "다시 시도". 스크롤로는 다시 부르지 않는다.
  failed,

  /// 더 오래된 말이 없다 — "여기가 #채널 의 처음이다". 없으면 끝에 닿았는지 아직 받는 중인지
  /// 갈리지 않는다(designer #996).
  start,
}

/// 과거를 **미리** 받기 시작하는 문턱 — 화면 몇 장 위에서부터인가. 데스크톱 `lib/stickyBottom.ts` 의
/// `OLDER_PREFETCH_SCREENS` 와 같다. 맨 위 400px 에서야 물으면 왕복(≈0.85s) 동안 사람은 이미 맨 위에 닿아 멈춘다.
const olderPrefetchScreens = 1.5;

/// 화면이 아주 작아도 문턱을 이보다 좁히지 않는다(데스크톱 `NEAR_TOP_PX`).
const nearTopPx = 240.0;

/// 과거를 미리 받을 만큼 위에 왔는가. 채널 목록은 `reverse` 라 맨 위가 `maxScrollExtent` 쪽이다.
bool shouldPrefetchOlder(ScrollMetrics pos) {
  final threshold = max(nearTopPx, pos.viewportDimension * olderPrefetchScreens);
  return pos.pixels >= pos.maxScrollExtent - threshold;
}

/// 지금 맨 위에 세울 줄. 아직 더 있지만 받는 중도 실패도 아니면 `null`(위로 밀면 받는다).
FeedTop? feedTopOf(AppState app, String channelId) {
  if (app.loadingOlder.contains(channelId)) return FeedTop.loading;
  if (app.olderFailed.contains(channelId)) return FeedTop.failed;
  if (app.channelHasMore[channelId] == false) return FeedTop.start;
  return null;
}

class FeedTopRow extends StatelessWidget {
  const FeedTopRow({super.key, required this.top, required this.channelName, required this.onRetry});

  final FeedTop top;
  final String channelName;
  final VoidCallback onRetry;

  /// 세 상태가 같이 쓰는 줄 높이(누르는 영역 44 와 같다).
  static const rowHeight = 44.0;

  @override
  Widget build(BuildContext context) {
    final k = context.tokens;
    final t = context.t;
    final muted = TextStyle(fontSize: 12, color: k.fgMuted);
    // **세 상태가 같은 높이 상자에 선다**(designer #1026 후속). 높이가 다르면 받는 중 → 못 받음 →
    // 처음 으로 바뀔 때 목록이 그만큼 움직였다(다시 시도 +14pt, 시작 줄 −4pt).
    final Widget child = switch (top) {
      FeedTop.loading => const SizedBox(
          width: 18,
          height: 18,
          child: CircularProgressIndicator(strokeWidth: 2),
        ),
      FeedTop.failed => Row(
          mainAxisAlignment: MainAxisAlignment.center,
          children: [
            Flexible(child: Text(t.olderLoadFailed, style: muted)),
            // 가운뎃점 양옆을 같게 — 버튼 안쪽 여백을 빼고 띄움은 여기서만 준다.
            const SizedBox(width: 6),
            Text('·', style: muted),
            const SizedBox(width: 6),
            TextButton(
              key: const Key('older-retry'),
              onPressed: onRetry,
              // 기본 최소 높이 48 이 줄을 키웠다. 누르는 높이는 바깥 44 상자가 맡는다.
              style: TextButton.styleFrom(
                padding: EdgeInsets.zero,
                minimumSize: const Size(0, rowHeight),
                tapTargetSize: MaterialTapTargetSize.shrinkWrap,
              ),
              child: Text(t.commonRetry),
            ),
          ],
        ),
      FeedTop.start => Text(
          t.channelStartLine.replaceFirst('{name}', channelName),
          textAlign: TextAlign.center,
          style: muted,
        ),
    };
    return SizedBox(
      key: Key(switch (top) {
        FeedTop.loading => 'loading-older',
        FeedTop.failed => 'older-failed',
        FeedTop.start => 'channel-start',
      }),
      height: rowHeight,
      child: Padding(
        padding: const EdgeInsets.symmetric(horizontal: HarkroomSize.gutter),
        child: Center(child: child),
      ),
    );
  }
}

/// 머리·자리표시에 쓰는 채널 이름. 채널은 "# task", DM 은 상대 이름 그대로.
/// 채널이 목록에서 사라졌으면(다른 기기에서 나갔다) 빈 줄.
String channelLabel(ChannelRow? channel) {
  if (channel == null) return '';
  if (channel.isDm) return channel.name;
  // 비공개는 홈 목록과 같은 🔒 — 머리·정보 화면·찾기가 같은 표시를 쓴다(designer #1675 #1).
  return channel.isPrivate ? '🔒 ${channel.name}' : '# ${channel.name}';
}
